use housekeeper::model::{LeafMode, RiskLevel, ScanOptions};
use housekeeper::scanner::{bulk_macos, fallback, scan_blocking};
use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use tempfile::TempDir;

/// 테스트용 파일 생성 (실제 할당 크기를 보장하기 위해 내용 기록)
fn write_bytes(path: &std::path::Path, size: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, vec![0xABu8; size]).unwrap();
}

fn default_opts(root: &std::path::Path, mode: LeafMode) -> ScanOptions {
    ScanOptions {
        root_path: root.to_path_buf(),
        mode,
        min_allocated_bytes: 0,
        top_n_limit: 100,
        max_workers: 4,
        excluded_patterns: Vec::new(),
        custom_safe_patterns: Vec::new(),
        custom_protected_patterns: Vec::new(),
    }
}

#[test]
fn strict_bundle_and_smart_modes_behave_correctly() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();

    // 일반 리프 디렉토리
    write_bytes(&root.join("plain_leaf/data.bin"), 4096);
    // macOS 번들 (.app) 내부에 하위 디렉토리 존재
    write_bytes(&root.join("MyApp.app/Contents/MacOS/binary"), 8192);
    // node_modules 내부에 중첩 패키지 존재 (재생성 가능 락파일 포함)
    write_bytes(&root.join("proj/package-lock.json"), 16);
    write_bytes(&root.join("proj/node_modules/pkg/dist/index.js"), 16384);
    // .git 하위 디렉토리를 가진 프로젝트 루트는 리프가 아니어야 함
    write_bytes(&root.join("repo/.git/HEAD"), 128);
    write_bytes(&root.join("repo/main.rs"), 1024);

    // 1. Strict 모드: 실제 말단 디렉토리만 리프로 반환
    let strict = scan_blocking(default_opts(&root, LeafMode::Strict));
    let strict_names: Vec<String> = strict
        .top_entries
        .iter()
        .map(|e| e.path.strip_prefix(&root).unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(strict_names.iter().any(|n| n == "plain_leaf"));
    assert!(strict_names.iter().any(|n| n == "MyApp.app/Contents/MacOS"));
    assert!(strict_names.iter().any(|n| n == "proj/node_modules/pkg/dist"));
    assert!(strict_names.iter().any(|n| n == "repo/.git"));
    // .git을 가진 repo 루트는 절대 리프가 되면 안 됨
    assert!(!strict_names.iter().any(|n| n == "repo"));

    // 2. Bundle 모드: MyApp.app이 단일 리프로 집계됨
    let bundle = scan_blocking(default_opts(&root, LeafMode::Bundle));
    let bundle_names: Vec<String> = bundle
        .top_entries
        .iter()
        .map(|e| e.path.strip_prefix(&root).unwrap().to_string_lossy().into_owned())
        .collect();
    assert!(bundle_names.iter().any(|n| n == "MyApp.app"));
    assert!(!bundle_names.iter().any(|n| n == "MyApp.app/Contents/MacOS"));

    // 3. Smart 모드: node_modules가 단일 SAFE 가상 리프로 집계됨
    let smart = scan_blocking(default_opts(&root, LeafMode::Smart));
    let nm_entry = smart
        .top_entries
        .iter()
        .find(|e| e.path.ends_with("proj/node_modules"))
        .expect("smart 모드에서 node_modules가 집계되어야 함");
    assert_eq!(nm_entry.risk_level, RiskLevel::Safe);
    assert!(nm_entry.logical_bytes >= 16384);
    assert!(
        !smart
            .top_entries
            .iter()
            .any(|e| e.path.to_string_lossy().ends_with("pkg/dist"))
    );
}

#[cfg(target_os = "macos")]
#[test]
fn bulk_macos_matches_posix_fallback_parity() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_bytes(&root.join("alpha.bin"), 4096);
    write_bytes(&root.join("beta.txt"), 100);
    fs::create_dir_all(root.join("nested")).unwrap();
    // 심볼릭 링크는 양쪽 모두 무시해야 함
    let _ = symlink(root.join("alpha.bin"), root.join("link_to_alpha"));

    let mut buf = vec![0u8; bulk_macos::BULK_BUFFER_SIZE];
    let bulk_out = bulk_macos::read_dir_bulk(root, &mut buf).expect("getattrlistbulk 성공 필요");
    let fb_out = fallback::read_dir_fallback(root).expect("fallback 성공 필요");

    assert_eq!(bulk_out.dir_dev, fb_out.dir_dev);

    let mut bulk_files: Vec<_> = bulk_out
        .entries
        .iter()
        .filter(|e| e.is_file || e.is_dir)
        .map(|e| (e.name.clone(), e.is_dir, e.is_file, e.logical_bytes, e.allocated_bytes, e.inode))
        .collect();
    bulk_files.sort();

    let mut fb_files: Vec<_> = fb_out
        .entries
        .iter()
        .filter(|e| e.is_file || e.is_dir)
        .map(|e| (e.name.clone(), e.is_dir, e.is_file, e.logical_bytes, e.allocated_bytes, e.inode))
        .collect();
    fb_files.sort();

    assert_eq!(bulk_files, fb_files);
}

#[test]
fn deduplicates_hardlinks_and_avoids_symlink_loops() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    let leaf_a = root.join("leaf_a");
    let leaf_b = root.join("leaf_b");
    let orig = leaf_a.join("shared.bin");
    write_bytes(&orig, 65536);
    fs::create_dir_all(&leaf_b).unwrap();
    // leaf_a와 leaf_b에 동일 inode의 하드 링크 생성
    fs::hard_link(&orig, leaf_b.join("shared_link.bin")).unwrap();
    // 순환 심볼릭 링크 생성
    let _ = symlink(root, leaf_a.join("loop_to_root"));

    let mut opts = default_opts(root, LeafMode::Strict);
    opts.max_workers = 1;
    let res = scan_blocking(opts);
    let total_logical: u64 = res.top_entries.iter().map(|e| e.logical_bytes).sum();
    // 하드 링크 중복 제거로 정확히 1회(65536)만 계상되어야 함
    assert_eq!(total_logical, 65536);
}

#[test]
fn respects_min_size_and_top_n_limits() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();

    write_bytes(&root.join("tiny/a.bin"), 10);
    write_bytes(&root.join("med/a.bin"), 16_384);
    write_bytes(&root.join("big/a.bin"), 65_536);

    let mut opts = default_opts(root, LeafMode::Strict);
    opts.min_allocated_bytes = 8192;
    opts.top_n_limit = 1;

    let res = scan_blocking(opts);
    assert_eq!(res.top_entries.len(), 1);
    assert!(res.top_entries[0].path.ends_with("big"));
}

#[test]
fn scanner_skips_unreadable_directory_and_continues_scanning() {
    if unsafe { libc::geteuid() } == 0 {
        return;
    }

    let tmp = TempDir::new().unwrap();
    let denied = tmp.path().join("Fixture.app/denied");
    write_bytes(&denied.join("hidden.bin"), 8192);
    write_bytes(&tmp.path().join("Fixture.app/visible/local.bin"), 4096);
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();

    let read_error = fs::read_dir(&denied).unwrap_err();
    let scans = [LeafMode::Strict, LeafMode::Bundle]
        .map(|mode| scan_blocking(default_opts(tmp.path(), mode)));
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o700)).unwrap();

    assert_eq!(read_error.kind(), std::io::ErrorKind::PermissionDenied);
    for res in scans {
        assert!(res.is_finished);
        assert_eq!(res.skipped_dirs, 1);
        assert_eq!(res.visited_files, 1);
        assert_eq!(res.top_entries.len(), 1);
        assert_eq!(res.top_entries[0].logical_bytes, 4096);
    }
}
