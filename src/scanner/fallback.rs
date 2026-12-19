use super::{DirEntryRaw, DirScanError, DirScanOutput};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

// macOS SF_DATALESS 플래그 (stat.h)
#[cfg(target_os = "macos")]
const SF_DATALESS: u32 = 0x4000_0000;

/// ENOTSUP(외장 exFAT, SMB, NFS 등) 또는 비-macOS 환경용 POSIX read_dir + lstat 폴백
pub fn read_dir_fallback(dir_path: &Path) -> Result<DirScanOutput, DirScanError> {
    let dir_meta = fs::symlink_metadata(dir_path).map_err(|_| DirScanError::PermissionOrIo)?;
    if !dir_meta.file_type().is_dir() {
        return Err(DirScanError::PermissionOrIo);
    }

    let read_dir = fs::read_dir(dir_path).map_err(|_| DirScanError::PermissionOrIo)?;
    let mut entries = Vec::new();

    for entry_res in read_dir {
        let Ok(entry) = entry_res else {
            continue;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == "." || name == ".." {
            continue;
        }

        // symlink_metadata(lstat)를 사용해 심볼릭 링크를 따라가지 않음
        let Ok(meta) = fs::symlink_metadata(entry.path()) else {
            continue;
        };
        let ft = meta.file_type();
        if ft.is_symlink() {
            continue;
        }

        #[cfg(target_os = "macos")]
        let (is_dataless, alloc_bytes) = {
            let flags = std::os::darwin::fs::MetadataExt::st_flags(&meta);
            let blocks_bytes = meta.blocks().saturating_mul(512);
            ((flags & SF_DATALESS) != 0, blocks_bytes)
        };
        #[cfg(not(target_os = "macos"))]
        let (is_dataless, alloc_bytes) = (false, meta.blocks().saturating_mul(512));

        // 파일 크기 필드는 일반 파일에만 누적 (디렉토리 자체 st_size=64 등은 getattrlistbulk와 일치하도록 0 처리)
        let (final_alloc, final_logical) = if ft.is_file() {
            (alloc_bytes, meta.len())
        } else {
            (0, 0)
        };

        entries.push(DirEntryRaw {
            name,
            is_dir: ft.is_dir(),
            is_file: ft.is_file(),
            is_dataless,
            dev: meta.dev(),
            inode: meta.ino(),
            link_count: meta.nlink() as u32,
            allocated_bytes: final_alloc,
            logical_bytes: final_logical,
            modified_epoch_secs: meta.mtime(),
        });
    }

    Ok(DirScanOutput {
        dir_dev: dir_meta.dev(),
        dir_mtime: dir_meta.mtime(),
        entries,
    })
}
