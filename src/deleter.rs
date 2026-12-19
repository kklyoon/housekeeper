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
        // 1. 존재 여부 및 심볼릭 링크 해제(realpath)
        let canonical = match fs::canonicalize(raw) {
            Ok(p) => p,
            Err(err) => {
                rejected.push(RejectedPath {
                    path: raw.clone(),
                    reason: format!("경로를 확인할 수 없음: {err}"),
                });
                continue;
            }
        };

        // 2. 절대 금지 경로 (/, $HOME, /Users, /System 등) 차단 — 어떤 플래그로도 우회 불가
        if rules.is_absolute_forbidden(&canonical) {
            rejected.push(RejectedPath {
                path: canonical,
                reason: "절대 삭제 금지 경로".to_string(),
            });
            continue;
        }

        // 3. 현재 스캔 루트 자체 삭제 차단
        if let Some(root) = &canonical_root
            && &canonical == root
        {
            rejected.push(RejectedPath {
                path: canonical,
                reason: "스캔 루트 디렉토리 자체는 삭제할 수 없음".to_string(),
            });
            continue;
        }

        // 4. 보호 경로의 상위 디렉토리 (예: ~/Library) 삭제 차단
        if !allow_protected
            && let Some(reason) = rules.is_ancestor_of_protected(&canonical)
        {
            rejected.push(RejectedPath {
                path: canonical,
                reason: format!("보호(LOCK) 상위 경로 차단: {reason}"),
            });
            continue;
        }

        // 5. Protected(LOCK) 등급 경로 차단 (allow_protected 없을 때)
        let (risk, reason) = rules.classify(&canonical);
        if risk == RiskLevel::Protected && !allow_protected {
            rejected.push(RejectedPath {
                path: canonical,
                reason: format!(
                    "보호(LOCK) 경로 차단: {}",
                    reason.unwrap_or_else(|| "중요 데이터".to_string())
                ),
            });
            continue;
        }

        // 6. 대상 동일성(st_dev, st_ino) 캡처
        let identity = match capture_identity(&canonical) {
            Ok(id) => id,
            Err(err) => {
                rejected.push(RejectedPath {
                    path: canonical,
                    reason: err,
                });
                continue;
            }
        };

        // 7. 중복 제거
        if !approved_targets.iter().any(|t: &TargetIdentity| t.path == identity.path) {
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

/// 경로 목록 기반 안전 삭제 실행 (TUI 및 일반 호출용)
pub fn execute_delete(
    paths: &[PathBuf],
    method: DeleteMethod,
    rules: &RuleEngine,
    allow_protected: bool,
    scan_root: Option<&Path>,
    dry_run: bool,
) -> DeleteReport {
    let validation = validate_targets(paths, rules, allow_protected, scan_root);
    let mut report = execute_delete_with_identities(
        &validation.approved_targets,
        method,
        rules,
        allow_protected,
        scan_root,
        dry_run,
    );

    // 사전 검증에서 거부된 항목을 리포트에 포함
    for rej in validation.rejected {
        report.failed += 1;
        report.items.push(DeleteItemResult {
            path: rej.path,
            ok: false,
            message: Some(rej.reason),
        });
    }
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
        // 1. 실행 직전 TOCTOU 재검증 (심볼릭 링크 교체, dev/ino 불일치, 부모 경로 변경)
        if let Err(err) = verify_target_unchanged(expected) {
            failed += 1;
            items.push(DeleteItemResult {
                path: expected.path.clone(),
                ok: false,
                message: Some(err),
            });
            continue;
        }

        // 2. 절대 금지 / 스캔 루트 / 보호 상위 / 보호 규칙 재검증
        if rules.is_absolute_forbidden(&expected.path) {
            failed += 1;
            items.push(DeleteItemResult {
                path: expected.path.clone(),
                ok: false,
                message: Some("절대 삭제 금지 경로".to_string()),
            });
            continue;
        }
        if let Some(root) = &canonical_root
            && &expected.path == root
        {
            failed += 1;
            items.push(DeleteItemResult {
                path: expected.path.clone(),
                ok: false,
                message: Some("스캔 루트 디렉토리 자체는 삭제할 수 없음".to_string()),
            });
            continue;
        }
        if !allow_protected
            && let Some(reason) = rules.is_ancestor_of_protected(&expected.path)
        {
            failed += 1;
            items.push(DeleteItemResult {
                path: expected.path.clone(),
                ok: false,
                message: Some(format!("보호(LOCK) 상위 경로 차단: {reason}")),
            });
            continue;
        }
        let (risk, reason) = rules.classify(&expected.path);
        if risk == RiskLevel::Protected && !allow_protected {
            failed += 1;
            items.push(DeleteItemResult {
                path: expected.path.clone(),
                ok: false,
                message: Some(format!(
                    "보호(LOCK) 경로 차단: {}",
                    reason.unwrap_or_else(|| "중요 데이터".to_string())
                )),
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
