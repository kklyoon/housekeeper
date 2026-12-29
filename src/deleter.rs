use crate::model::{DeleteItemResult, DeleteMethod, DeleteReport, RiskLevel, TargetIdentity};
use crate::rules::RuleEngine;
use serde::Serialize;
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

/// 삭제 거부 항목 및 사유
#[derive(Debug, Clone, Serialize)]
pub struct RejectedPath {
    pub path: PathBuf,
    pub reason: String,
}

/// 사전 검증 결과
#[derive(Debug, Clone)]
pub struct ValidationResult {
    pub approved: Vec<PathBuf>,
    pub approved_targets: Vec<TargetIdentity>,
    pub rejected: Vec<RejectedPath>,
}

impl ValidationResult {
    pub(crate) fn append_rejections(&mut self, report: &mut DeleteReport) {
        for item in self.rejected.drain(..) {
            report.failed += 1;
            report.items.push(DeleteItemResult {
                path: item.path,
                ok: false,
                message: Some(item.reason),
            });
        }
    }
}

/// 정규화된 경로의 (st_dev, st_ino) 식별 정보 기록 (심볼릭 링크 차단)
pub fn capture_identity(canonical: &Path) -> Result<TargetIdentity, String> {
    let meta = fs::symlink_metadata(canonical)
        .map_err(|err| format!("대상 메타데이터 조회 실패: {err}"))?;
    if meta.file_type().is_symlink() {
        return Err("심볼릭 링크는 삭제 대상으로 허용되지 않음".to_string());
    }
    Ok(TargetIdentity {
        path: canonical.to_path_buf(),
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

/// 삭제 직전 대상의 심볼릭 링크 교체 여부 및 (st_dev, st_ino) 동일성 재검증 (TOCTOU 완화)
pub fn verify_target_unchanged(expected: &TargetIdentity) -> Result<(), String> {
    let meta = fs::symlink_metadata(&expected.path)
        .map_err(|err| format!("삭제 직전 대상 확인 실패: {err}"))?;
    if meta.file_type().is_symlink() {
        return Err("삭제 직전 심볼릭 링크로 교체됨 (TOCTOU 차단)".to_string());
    }
    if meta.dev() != expected.dev || meta.ino() != expected.ino {
        return Err("삭제 계획 발급 이후 대상이 변경됨 (dev/ino 불일치)".to_string());
    }
    // 부모 디렉토리가 심볼릭 링크로 교체되었는지 확인
    let recanon = fs::canonicalize(&expected.path)
        .map_err(|err| format!("삭제 직전 경로 정규화 실패: {err}"))?;
    if recanon != expected.path {
        return Err("삭제 직전 상위 경로가 변경됨 (TOCTOU 차단)".to_string());
    }
    Ok(())
}

/// 지정 경로가 위치한 볼륨의 현재 여유 공간(바이트)을 statvfs로 조회
pub fn volume_available_bytes(path: &Path) -> Option<u64> {
    let target = if path.exists() {
        path
    } else {
        path.parent().unwrap_or_else(|| Path::new("/"))
    };
    let c_path = CString::new(target.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let ret = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if ret != 0 {
        return None;
    }
    // frsize(기본 블록 크기) * bavail(비특권 사용자 가용 블록 수)
    Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
}

/// 삭제 대상 경로 목록을 realpath 기준으로 정규화하고 안전 규칙 및 (st_dev, st_ino) 검증
pub fn validate_targets(
    paths: &[PathBuf],
    rules: &RuleEngine,
    allow_protected: bool,
    scan_root: Option<&Path>,
) -> ValidationResult {
    let canonical_root = scan_root.and_then(|r| fs::canonicalize(r).ok());
    let mut approved_targets = Vec::new();
    let mut rejected = Vec::new();

    for raw in paths {
        let result = (|| {
            let normalized: PathBuf = raw.components().collect();
            if fs::symlink_metadata(&normalized)
                .map_err(|err| format!("경로를 확인할 수 없음: {err}"))?
                .is_symlink()
            {
                return Err("심볼릭 링크는 삭제 대상으로 허용되지 않음".to_string());
            }
            let canonical = fs::canonicalize(&normalized)
                .map_err(|err| format!("경로를 확인할 수 없음: {err}"))?;
            let identity = capture_identity(&canonical)?;
            validate_delete_policy(&identity, rules, allow_protected, canonical_root.as_deref())?;
            Ok(identity)
        })();
        let identity = match result {
            Ok(identity) => identity,
            Err(reason) => {
                rejected.push(RejectedPath {
                    path: raw.clone(),
                    reason,
                });
                continue;
            }
        };

        // 7. 중복 제거
        if !approved_targets
            .iter()
            .any(|t: &TargetIdentity| t.path == identity.path)
        {
            approved_targets.push(identity);
        }
    }

    // 상위-하위 중첩 경로가 동시에 들어온 경우 상위 경로만 유지
    approved_targets.sort_by_key(|t| t.path.components().count());
    let mut deduped: Vec<TargetIdentity> = Vec::with_capacity(approved_targets.len());
    for candidate in approved_targets {
        if deduped
            .iter()
            .any(|parent| candidate.path.starts_with(&parent.path))
        {
            continue;
        }
        deduped.push(candidate);
    }

    let approved = deduped.iter().map(|t| t.path.clone()).collect();
    ValidationResult {
        approved,
        approved_targets: deduped,
        rejected,
    }
}

pub(crate) fn validate_delete_policy(
    target: &TargetIdentity,
    rules: &RuleEngine,
    allow_protected: bool,
    scan_root: Option<&Path>,
) -> Result<(), String> {
    let path = &target.path;
    if rules.home_dir().is_none() {
        return Err("삭제 보호에 필요한 홈 디렉토리를 확인할 수 없습니다.".to_string());
    }
    if rules.is_absolute_forbidden(path) {
        return Err("절대 삭제 금지 경로".to_string());
    }
    if scan_root == Some(path.as_path()) {
        return Err("스캔 루트 디렉토리 자체는 삭제할 수 없음".to_string());
    }
    if allow_protected {
        return Ok(());
    }

    let mut pending = vec![path.clone()];
    while let Some(current) = pending.pop() {
        let (risk, reason) = rules.classify(&current);
        if risk == RiskLevel::Protected {
            return Err(format!(
                "보호(LOCK) 경로 차단 {current:?}: {}",
                reason.unwrap_or_else(|| "중요 데이터".to_string())
            ));
        }
        let metadata = fs::symlink_metadata(&current)
            .map_err(|err| format!("삭제 범위를 검증할 수 없음 {current:?}: {err}"))?;
        if metadata.dev() != target.dev {
            return Err(format!("다른 볼륨의 경로가 삭제 범위에 있음 {current:?}"));
        }
        if metadata.is_dir() {
            #[cfg(target_os = "macos")]
            if std::os::darwin::fs::MetadataExt::st_flags(&metadata) & crate::scanner::SF_DATALESS
                != 0
            {
                return Err(format!(
                    "로컬에 없는 디렉토리의 삭제 범위를 확인할 수 없음 {current:?}"
                ));
            }
            let entries = fs::read_dir(&current)
                .map_err(|err| format!("하위 경로를 확인할 수 없음 {current:?}: {err}"))?;
            for entry in entries {
                pending.push(
                    entry
                        .map_err(|err| format!("하위 경로를 확인할 수 없음 {current:?}: {err}"))?
                        .path(),
                );
            }
        }
    }
    Ok(())
}

/// 경로 목록 기반 안전 삭제 실행 (TUI 및 일반 호출용)
pub fn execute_delete(
    paths: &[PathBuf],
    method: DeleteMethod,
    rules: &RuleEngine,
    allow_protected: bool,
    scan_root: Option<&Path>,
    dry_run: bool,
) -> DeleteReport {
    let mut validation = validate_targets(paths, rules, allow_protected, scan_root);
    let mut report = execute_delete_with_identities(
        &validation.approved_targets,
        method,
        rules,
        allow_protected,
        scan_root,
        dry_run,
    );

    validation.append_rejections(&mut report);
    report
}

/// (st_dev, st_ino) 바인딩이 포함된 대상 목록 삭제 실행 (MCP 2단계 확인 및 TOCTOU 방어용)
/// 휴지통 이동 실패 시 영구 삭제로 절대 자동 전환하지 않는다.
pub fn execute_delete_with_identities(
    targets: &[TargetIdentity],
    method: DeleteMethod,
    rules: &RuleEngine,
    allow_protected: bool,
    scan_root: Option<&Path>,
    dry_run: bool,
) -> DeleteReport {
    let canonical_root = scan_root.and_then(|r| fs::canonicalize(r).ok());
    let anchor = targets
        .first()
        .map(|t| t.path.as_path())
        .or(scan_root)
        .unwrap_or_else(|| Path::new("/"));
    let free_before = volume_available_bytes(anchor);

    let mut items = Vec::with_capacity(targets.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    for expected in targets {
        let checked = verify_target_unchanged(expected)
            .and_then(|()| {
                validate_delete_policy(expected, rules, allow_protected, canonical_root.as_deref())
            })
            .and_then(|()| verify_target_unchanged(expected));
        if let Err(err) = checked {
            failed += 1;
            items.push(DeleteItemResult {
                path: expected.path.clone(),
                ok: false,
                message: Some(err),
            });
            continue;
        }

        if dry_run {
            succeeded += 1;
            items.push(DeleteItemResult {
                path: expected.path.clone(),
                ok: true,
                message: Some(format!("dry-run: {} 예정", method.as_str())),
            });
            continue;
        }

        // 휴지통 이동 실패 시 영구 삭제로 자동 폴백하지 않고 그대로 오류 반환
        let res = match method {
            DeleteMethod::Trash => move_to_trash(&expected.path),
            DeleteMethod::Permanent => permanent_remove(&expected.path),
        };

        match res {
            Ok(()) => {
                succeeded += 1;
                items.push(DeleteItemResult {
                    path: expected.path.clone(),
                    ok: true,
                    message: None,
                });
            }
            Err(err) => {
                failed += 1;
                items.push(DeleteItemResult {
                    path: expected.path.clone(),
                    ok: false,
                    message: Some(err),
                });
            }
        }
    }

    let free_after = if dry_run {
        free_before
    } else {
        volume_available_bytes(anchor)
    };
    let freed_delta = match (free_before, free_after) {
        (Some(before), Some(after)) => Some(after as i64 - before as i64),
        _ => None,
    };

    let snapshot_note = if !dry_run && succeeded > 0 {
        Some(
            "APFS 로컬 스냅샷(Time Machine) 또는 Purgeable 공간으로 인해 실제 여유 공간 반영이 지연될 수 있습니다."
                .to_string(),
        )
    } else {
        None
    };

    DeleteReport {
        method,
        dry_run,
        succeeded,
        failed,
        free_before_bytes: free_before,
        free_after_bytes: free_after,
        freed_delta_bytes: freed_delta,
        items,
        snapshot_note,
    }
}

/// macOS 네이티브 NSFileManager API로 휴지통 이동 (Finder AppleScript 팝업 회피)
fn move_to_trash(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod as MacTrashMethod, TrashContextExtMacos};
        let mut ctx = trash::TrashContext::default();
        ctx.set_delete_method(MacTrashMethod::NsFileManager);
        ctx.delete(path)
            .map_err(|err| format!("휴지통 이동 실패: {err}"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        trash::delete(path).map_err(|err| format!("휴지통 이동 실패: {err}"))
    }
}

/// 영구 삭제 (디렉토리 또는 단일 파일)
fn permanent_remove(path: &Path) -> Result<(), String> {
    let meta = fs::symlink_metadata(path).map_err(|err| format!("메타데이터 조회 실패: {err}"))?;
    if meta.file_type().is_dir() {
        fs::remove_dir_all(path).map_err(|err| format!("디렉토리 삭제 실패: {err}"))
    } else {
        fs::remove_file(path).map_err(|err| format!("파일 삭제 실패: {err}"))
    }
}
