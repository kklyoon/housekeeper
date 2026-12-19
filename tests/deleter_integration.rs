use housekeeper::deleter::{execute_delete, validate_targets};
use housekeeper::model::DeleteMethod;
use housekeeper::rules::RuleEngine;
use std::fs;
use std::path::PathBuf;
use tempfile::TempDir;

#[test]
fn rejects_forbidden_and_protected_paths() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let protected = root.join("keep_me");
    let safe_dir = root.join("node_modules");
    fs::create_dir_all(&protected).unwrap();
    fs::create_dir_all(&safe_dir).unwrap();

    let rules = RuleEngine::new(
        Vec::new(),
        Vec::new(),
        vec![protected.to_string_lossy().into_owned()],
    );

    let res = validate_targets(
        &[PathBuf::from("/"), protected.clone(), safe_dir.clone(), root.to_path_buf()],
        &rules,
        false,
        Some(root),
    );

    assert_eq!(res.approved.len(), 1);
    assert_eq!(res.approved[0], fs::canonicalize(&safe_dir).unwrap());
    assert_eq!(res.rejected.len(), 3);
}

#[test]
fn dry_run_preserves_directory_and_permanent_removes_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let target = root.join("node_modules");
    fs::create_dir_all(&target).unwrap();
    fs::write(target.join("a.js"), b"console.log(1);").unwrap();

    let rules = RuleEngine::default();

    // dry-run에서는 파일이 그대로 남아야 함
    let dry_report = execute_delete(
        std::slice::from_ref(&target),
        DeleteMethod::Permanent,
        &rules,
        false,
        Some(root),
        true,
    );
    assert!(dry_report.dry_run);
    assert_eq!(dry_report.succeeded, 1);
    assert!(target.exists());

    // 실제 영구 삭제 후 존재하지 않아야 함
    let real_report = execute_delete(
        std::slice::from_ref(&target),
        DeleteMethod::Permanent,
        &rules,
        false,
        Some(root),
        false,
    );
    assert_eq!(real_report.succeeded, 1);
    assert_eq!(real_report.failed, 0);
    assert!(!target.exists());
}
