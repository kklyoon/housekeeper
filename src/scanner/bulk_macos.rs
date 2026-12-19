#[cfg(target_os = "macos")]
use super::{DirEntryRaw, DirScanError, DirScanOutput};
#[cfg(target_os = "macos")]
use std::ffi::CString;
#[cfg(target_os = "macos")]
use std::os::unix::ffi::OsStrExt;
#[cfg(target_os = "macos")]
use std::path::Path;

// macOS SDK sys/attr.h / sys/vnode.h / sys/stat.h 검증 상수
#[cfg(target_os = "macos")]
const ATTR_BIT_MAP_COUNT: u16 = 5;
#[cfg(target_os = "macos")]
const ATTR_CMN_NAME: u32 = 0x0000_0001;
#[cfg(target_os = "macos")]
const ATTR_CMN_DEVID: u32 = 0x0000_0002;
#[cfg(target_os = "macos")]
const ATTR_CMN_OBJTYPE: u32 = 0x0000_0008;
#[cfg(target_os = "macos")]
const ATTR_CMN_MODTIME: u32 = 0x0000_0400;
#[cfg(target_os = "macos")]
const ATTR_CMN_FLAGS: u32 = 0x0004_0000;
#[cfg(target_os = "macos")]
const ATTR_CMN_FILEID: u32 = 0x0200_0000;
#[cfg(target_os = "macos")]
const ATTR_CMN_ERROR: u32 = 0x2000_0000;
#[cfg(target_os = "macos")]
const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;

#[cfg(target_os = "macos")]
const ATTR_FILE_LINKCOUNT: u32 = 0x0000_0001;
#[cfg(target_os = "macos")]
const ATTR_FILE_TOTALSIZE: u32 = 0x0000_0002;
#[cfg(target_os = "macos")]
const ATTR_FILE_ALLOCSIZE: u32 = 0x0000_0004;

#[cfg(target_os = "macos")]
const FSOPT_NOFOLLOW: u64 = 0x0000_0001;

// sys/vnode.h enum vtype
#[cfg(target_os = "macos")]
const VREG: u32 = 1;
#[cfg(target_os = "macos")]
const VDIR: u32 = 2;

// sys/stat.h
#[cfg(target_os = "macos")]
const SF_DATALESS: u32 = 0x4000_0000;

/// 워커별 재사용 getattrlistbulk 버퍼 크기 (64 KB)
pub const BULK_BUFFER_SIZE: usize = 64 * 1024;

#[cfg(target_os = "macos")]
#[repr(C)]
struct AttrList {
    bitmapcount: u16,
    reserved: u16,
    commonattr: u32,
    volattr: u32,
    dirattr: u32,
    fileattr: u32,
    forkattr: u32,
}

#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn getattrlistbulk(
        dirfd: libc::c_int,
        alist: *mut AttrList,
        attribute_buffer: *mut libc::c_void,
        buffer_size: libc::size_t,
        options: u64,
    ) -> libc::c_int;
}

/// 안전하게 경계 검사를 수행하며 u32를 네이티브 엔디안으로 읽음 (비정렬 안전)
#[cfg(target_os = "macos")]
#[inline]
fn read_u32(slice: &[u8], offset: &mut usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = slice.get(*offset..end)?.try_into().ok()?;
    *offset = end;
    Some(u32::from_ne_bytes(bytes))
}

/// 안전하게 경계 검사를 수행하며 i32를 네이티브 엔디안으로 읽음 (비정렬 안전)
#[cfg(target_os = "macos")]
#[inline]
fn read_i32(slice: &[u8], offset: &mut usize) -> Option<i32> {
    let end = offset.checked_add(4)?;
    let bytes: [u8; 4] = slice.get(*offset..end)?.try_into().ok()?;
    *offset = end;
    Some(i32::from_ne_bytes(bytes))
}

/// 안전하게 경계 검사를 수행하며 u64를 네이티브 엔디안으로 읽음 (비정렬 안전)
#[cfg(target_os = "macos")]
#[inline]
fn read_u64(slice: &[u8], offset: &mut usize) -> Option<u64> {
    let end = offset.checked_add(8)?;
    let bytes: [u8; 8] = slice.get(*offset..end)?.try_into().ok()?;
    *offset = end;
    Some(u64::from_ne_bytes(bytes))
}

/// 안전하게 경계 검사를 수행하며 i64를 네이티브 엔디안으로 읽음 (비정렬 안전)
#[cfg(target_os = "macos")]
#[inline]
fn read_i64(slice: &[u8], offset: &mut usize) -> Option<i64> {
    let end = offset.checked_add(8)?;
    let bytes: [u8; 8] = slice.get(*offset..end)?.try_into().ok()?;
    *offset = end;
    Some(i64::from_ne_bytes(bytes))
}

/// macOS getattrlistbulk(2)를 사용해 디렉토리의 직계 엔트리를 단일 패스로 일괄 조회
#[cfg(target_os = "macos")]
pub fn read_dir_bulk(dir_path: &Path, buf: &mut [u8]) -> Result<DirScanOutput, DirScanError> {
    let c_path = CString::new(dir_path.as_os_str().as_bytes())
        .map_err(|_| DirScanError::PermissionOrIo)?;

    // 심볼릭 링크를 따라가지 않고 디렉토리 전용 FD 오픈
    let fd = unsafe {
        libc::open(
            c_path.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        return if errno == libc::ENOTSUP || errno == libc::EOPNOTSUPP {
            Err(DirScanError::Unsupported)
        } else {
            Err(DirScanError::PermissionOrIo)
        };
    }

    // RAII FD 가드
    struct FdGuard(libc::c_int);
    impl Drop for FdGuard {
        fn drop(&mut self) {
            unsafe {
                libc::close(self.0);
            }
        }
    }
    let _fd_guard = FdGuard(fd);

    // 디렉토리 자체의 st_dev와 mtime 확보
    let mut dir_stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut dir_stat) } != 0 {
        return Err(DirScanError::PermissionOrIo);
    }
    let dir_dev = dir_stat.st_dev as u64;
    let dir_mtime = dir_stat.st_mtime as i64;

    let mut attr_list = AttrList {
        bitmapcount: ATTR_BIT_MAP_COUNT,
        reserved: 0,
        commonattr: ATTR_CMN_RETURNED_ATTRS
            | ATTR_CMN_NAME
            | ATTR_CMN_DEVID
            | ATTR_CMN_OBJTYPE
            | ATTR_CMN_MODTIME
            | ATTR_CMN_FLAGS
            | ATTR_CMN_FILEID
            | ATTR_CMN_ERROR,
        volattr: 0,
        dirattr: 0,
        fileattr: ATTR_FILE_LINKCOUNT | ATTR_FILE_TOTALSIZE | ATTR_FILE_ALLOCSIZE,
        forkattr: 0,
    };

    let mut output = DirScanOutput {
        dir_dev,
        dir_mtime,
        entries: Vec::new(),
    };

    loop {
        let count = unsafe {
            getattrlistbulk(
                fd,
                &mut attr_list,
                buf.as_mut_ptr() as *mut libc::c_void,
                buf.len(),
                FSOPT_NOFOLLOW,
            )
        };

        if count < 0 {
            let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
            return if errno == libc::ENOTSUP || errno == libc::EOPNOTSUPP {
                Err(DirScanError::Unsupported)
            } else {
                Err(DirScanError::PermissionOrIo)
            };
        }
        if count == 0 {
            break;
        }

        let mut cursor = 0usize;
        for _ in 0..count {
            let entry_start = cursor;
            let Some(entry_len_u32) = read_u32(buf, &mut cursor) else {
                return Err(DirScanError::Unsupported);
            };
            let entry_len = entry_len_u32 as usize;
            let Some(entry_end) = entry_start.checked_add(entry_len) else {
                return Err(DirScanError::Unsupported);
            };
            if entry_len < 24 || entry_end > buf.len() {
                return Err(DirScanError::Unsupported);
            }
            let entry = &buf[entry_start..entry_end];
            let mut off = 4usize;

            // ATTR_CMN_RETURNED_ATTRS는 항상 첫 번째 속성(20바이트)으로 반환됨
            let Some(ret_cmn) = read_u32(entry, &mut off) else {
                cursor = entry_end;
                continue;
            };
            let Some(_ret_vol) = read_u32(entry, &mut off) else {
                cursor = entry_end;
                continue;
            };
            let Some(_ret_dir) = read_u32(entry, &mut off) else {
                cursor = entry_end;
                continue;
            };
            let Some(ret_file) = read_u32(entry, &mut off) else {
                cursor = entry_end;
                continue;
            };
            let Some(_ret_fork) = read_u32(entry, &mut off) else {
                cursor = entry_end;
                continue;
            };

            // commonattr 파싱 (반드시 비트 오름차순으로 읽어야 함)
            let mut name_bytes: &[u8] = &[];
            if (ret_cmn & ATTR_CMN_NAME) != 0 {
                let ref_start = off;
                let Some(rel_off) = read_i32(entry, &mut off) else {
                    cursor = entry_end;
                    continue;
                };
                let Some(name_len) = read_u32(entry, &mut off) else {
                    cursor = entry_end;
                    continue;
                };
                let name_start_isize = ref_start as isize + rel_off as isize;
                if name_start_isize >= 0 {
                    let ns = name_start_isize as usize;
                    if let Some(ne) = ns.checked_add(name_len as usize)
                        && let Some(raw) = entry.get(ns..ne)
                    {
                        // 말미의 NUL 바이트 제거
                        name_bytes = match raw.iter().position(|&b| b == 0) {
                            Some(pos) => &raw[..pos],
                            None => raw,
                        };
                    }
                }
            }

            let mut dev = dir_dev;
            if (ret_cmn & ATTR_CMN_DEVID) != 0
                && let Some(v) = read_i32(entry, &mut off)
            {
                dev = v as u64;
            }

            let mut obj_type: u32 = 0;
            if (ret_cmn & ATTR_CMN_OBJTYPE) != 0
                && let Some(v) = read_u32(entry, &mut off)
            {
                obj_type = v;
            }

            let mut mtime: i64 = dir_mtime;
            if (ret_cmn & ATTR_CMN_MODTIME) != 0
                && let Some(tv_sec) = read_i64(entry, &mut off)
                && let Some(_tv_nsec) = read_i64(entry, &mut off)
            {
                mtime = tv_sec;
            }

            let mut flags: u32 = 0;
            if (ret_cmn & ATTR_CMN_FLAGS) != 0
                && let Some(v) = read_u32(entry, &mut off)
            {
                flags = v;
            }

            let mut inode: u64 = 0;
            if (ret_cmn & ATTR_CMN_FILEID) != 0
                && let Some(v) = read_u64(entry, &mut off)
            {
                inode = v;
            }

            let mut entry_err: u32 = 0;
            if (ret_cmn & ATTR_CMN_ERROR) != 0
                && let Some(v) = read_u32(entry, &mut off)
            {
                entry_err = v;
            }

            if entry_err != 0 || name_bytes.is_empty() || name_bytes == b"." || name_bytes == b".."
            {
                cursor = entry_end;
                continue;
            }

            // fileattr 파싱 (일반 파일에만 반환됨, 비트 오름차순)
            let mut link_count: u32 = 1;
            if (ret_file & ATTR_FILE_LINKCOUNT) != 0
                && let Some(v) = read_u32(entry, &mut off)
            {
                link_count = v;
            }

            let mut total_size: u64 = 0;
            if (ret_file & ATTR_FILE_TOTALSIZE) != 0
                && let Some(v) = read_i64(entry, &mut off)
                && v > 0
            {
                total_size = v as u64;
            }

            let mut alloc_size: u64 = total_size;
            if (ret_file & ATTR_FILE_ALLOCSIZE) != 0
                && let Some(v) = read_i64(entry, &mut off)
                && v >= 0
            {
                alloc_size = v as u64;
            }

            let name_str = String::from_utf8_lossy(name_bytes).into_owned();
            output.entries.push(DirEntryRaw {
                name: name_str,
                is_dir: obj_type == VDIR,
                is_file: obj_type == VREG,
                is_dataless: (flags & SF_DATALESS) != 0,
                dev,
                inode,
                link_count,
                allocated_bytes: alloc_size,
                logical_bytes: total_size,
                modified_epoch_secs: mtime,
            });

            cursor = entry_end;
        }
    }

    Ok(output)
}
