use crate::model::{DeleteItemResult, DeleteMethod, DeleteReport, RiskLevel};
use crate::rules::RuleEngine;
use serde::Serialize;
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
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
    pub rejected: Vec<RejectedPath>,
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

/// 삭제 대상 경로 목록을 realpath 기준으로 정규화하고 안전 규칙에 따라 승인/거부 분류
pub fn validate_targets(
    paths: &[PathBuf],
    rules: &RuleEngine,
    allow_protected: bool,
    scan_root: Option<&Path>,
) -> ValidationResult {
    let canonical_root = scan_root.and_then(|r| fs::canonicalize(r).ok());
    let mut approved = Vec::new();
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

        // 2. 절대 금지 경로 (/, $HOME, /System 등) 차단 — 어떤 플래그로도 우회 불가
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

        // 4. Protected(LOCK) 등급 경로 차단 (allow_protected 없을 때)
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

        // 5. 중복 제거
        if !approved.contains(&canonical) {
            approved.push(canonical);
        }
    }

    // 상위-하위 중첩 경로가 동시에 들어온 경우 상위 경로만 유지
    approved.sort_by_key(|p| p.components().count());
    let mut deduped: Vec<PathBuf> = Vec::with_capacity(approved.len());
    for candidate in approved {
        if deduped.iter().any(|parent| candidate.starts_with(parent)) {
            continue;
        }
        deduped.push(candidate);
    }

    ValidationResult {
        approved: deduped,
        rejected,
    }
}

/// 검증된 경로 목록을 휴지통 이동(기본) 또는 영구 삭제 방식으로 안전하게 처리
pub fn execute_delete(
    paths: &[PathBuf],
    method: DeleteMethod,
    rules: &RuleEngine,
    allow_protected: bool,
    scan_root: Option<&Path>,
    dry_run: bool,
) -> DeleteReport {
    // 실행 직전 반드시 정규화 및 금지/보호 규칙을 재검증
    let validation = validate_targets(paths, rules, allow_protected, scan_root);
    let anchor = validation
        .approved
        .first()
        .map(PathBuf::as_path)
        .or(scan_root)
        .unwrap_or_else(|| Path::new("/"));
    let free_before = volume_available_bytes(anchor);

    let mut items = Vec::with_capacity(validation.approved.len() + validation.rejected.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;

    // 거부된 항목 먼저 기록
    for rej in validation.rejected {
        failed += 1;
        items.push(DeleteItemResult {
            path: rej.path,
            ok: false,
            message: Some(rej.reason),
        });
    }

    for target in &validation.approved {
        if dry_run {
            succeeded += 1;
            items.push(DeleteItemResult {
                path: target.clone(),
                ok: true,
                message: Some(format!("dry-run: {} 예정", method.as_str())),
            });
            continue;
        }

        let res = match method {
            DeleteMethod::Trash => move_to_trash(target),
            DeleteMethod::Permanent => permanent_remove(target),
        };

        match res {
            Ok(()) => {
                succeeded += 1;
                items.push(DeleteItemResult {
                    path: target.clone(),
                    ok: true,
                    message: None,
                });
            }
            Err(err) => {
                failed += 1;
                items.push(DeleteItemResult {
                    path: target.clone(),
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
