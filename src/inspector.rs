use crate::model::InspectedEntry;
use crate::scanner::bulk_macos::BULK_BUFFER_SIZE;
use crate::scanner::read_dir_auto;
use std::path::Path;
use std::sync::atomic::AtomicBool;

/// 디렉토리 직계 항목별(하위 디렉토리는 재귀 합산) 상위 대용량 항목 목록 조회
/// max_depth_entries로 과도한 탐색 비용을 방지하여 UI/MCP 응답성을 유지
pub fn inspect_top_entries(dir_path: &Path, top_n: usize) -> std::io::Result<Vec<InspectedEntry>> {
    #[cfg(target_os = "macos")]
    {
        use std::os::darwin::fs::MetadataExt;

        if std::fs::symlink_metadata(dir_path)?.st_flags() & crate::scanner::SF_DATALESS != 0 {
            return Ok(Vec::new());
        }
    }

    let limit = top_n.clamp(1, 100);
    let mut buf = vec![0u8; BULK_BUFFER_SIZE];
    let used_fallback = AtomicBool::new(false);

    let output = read_dir_auto(dir_path, &mut buf, &used_fallback).map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!("디렉토리를 열 수 없습니다: {}", dir_path.display()),
        )
    })?;

    let mut items = Vec::with_capacity(output.entries.len());
    for entry in output.entries {
        if entry.is_dataless {
            continue;
        }
        let child_path = dir_path.join(&entry.name);
        if entry.is_dir {
            let (alloc, logical) = sum_dir_bounded(&child_path, &mut buf, &used_fallback);
            items.push(InspectedEntry {
                name: entry.name,
                path: child_path,
                is_dir: true,
                allocated_bytes: alloc,
                logical_bytes: logical,
            });
        } else if entry.is_file {
            items.push(InspectedEntry {
                name: entry.name,
                path: child_path,
                is_dir: false,
                allocated_bytes: entry.allocated_bytes,
                logical_bytes: entry.logical_bytes,
            });
        }
    }

    items.sort_by(|a, b| {
        b.allocated_bytes
            .cmp(&a.allocated_bytes)
            .then_with(|| a.name.cmp(&b.name))
    });
    items.truncate(limit);
    Ok(items)
}

/// 인스펙터 미리보기용 서브 디렉토리 용량 합산 (최대 50,000 엔트리 제한)
fn sum_dir_bounded(dir_path: &Path, buf: &mut [u8], used_fallback: &AtomicBool) -> (u64, u64) {
    const MAX_ENTRIES: usize = 50_000;
    let mut stack = vec![dir_path.to_path_buf()];
    let mut alloc: u64 = 0;
    let mut logical: u64 = 0;
    let mut seen: usize = 0;

    while let Some(current) = stack.pop() {
        if seen >= MAX_ENTRIES {
            break;
        }
        let Ok(out) = read_dir_auto(&current, buf, used_fallback) else {
            continue;
        };
        for entry in out.entries {
            seen += 1;
            if !entry.is_dataless {
                if entry.is_dir {
                    stack.push(current.join(&entry.name));
                } else if entry.is_file {
                    alloc = alloc.saturating_add(entry.allocated_bytes);
                    logical = logical.saturating_add(entry.logical_bytes);
                }
            }
            if seen >= MAX_ENTRIES {
                break;
            }
        }
    }

    (alloc, logical)
}
