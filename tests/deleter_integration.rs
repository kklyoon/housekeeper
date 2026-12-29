use housekeeper::deleter::{
    capture_identity, execute_delete, execute_delete_with_identities, validate_targets,
};
use housekeeper::model::DeleteMethod;
use housekeeper::rules::RuleEngine;
use std::fs;
use std::os::unix::fs::symlink;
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
    fs::write(root.join("package-lock.json"), b"{}").unwrap();

    let rules = RuleEngine::new(
        Vec::new(),
        Vec::new(),
        vec![protected.to_string_lossy().into_owned()],
    );

    let res = validate_targets(
        &[
            PathBuf::from("/"),
            protected.clone(),
            safe_dir.clone(),
            root.to_path_buf(),
        ],
        &rules,
        false,
        Some(root),
    );

    assert_eq!(res.approved.len(), 1);
    assert_eq!(res.approved[0], fs::canonicalize(&safe_dir).unwrap());
    assert_eq!(res.rejected.len(), 3);
}

#[test]
fn rejects_ancestor_of_protected_path_and_deduplicates_overlaps() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let parent_of_protected = root.join("parent_box");
    let protected_child = parent_of_protected.join("secret");
    fs::create_dir_all(&protected_child).unwrap();

    let cache_root = root.join("app_cache");
    let cache_child = cache_root.join("nested");
    fs::create_dir_all(&cache_child).unwrap();

    let rules = RuleEngine::new(
        Vec::new(),
        Vec::new(),
        vec![protected_child.to_string_lossy().into_owned()],
    );

    let res = validate_targets(
        &[
            parent_of_protected.clone(),
            cache_child.clone(),
            cache_root.clone(),
            cache_root.clone(),
        ],
        &rules,
        false,
        Some(&root),
    );

    // 보호 경로의 상위 디렉토리는 반드시 거부되어야 함
    assert!(res.rejected.iter().any(|r| r.path == parent_of_protected));
    // 중복 및 상하위 중첩 경로는 상위 경로 1개만 유지
    assert_eq!(res.approved, vec![cache_root]);
}

#[test]
fn validates_protected_descendants_in_directory_plans() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let target = root.join("candidate");
    fs::create_dir_all(target.join("nested/.git")).unwrap();
    let rules = RuleEngine::default();

    let plan = validate_targets(std::slice::from_ref(&target), &rules, false, Some(&root));
    assert!(plan.approved_targets.is_empty());
    assert_eq!(plan.rejected[0].path, target);
    assert!(plan.rejected[0].reason.contains(".git"));

    let report = execute_delete_with_identities(
        &[capture_identity(&target).unwrap()],
        DeleteMethod::Trash,
        &rules,
        false,
        Some(&root),
        true,
    );
    assert_eq!(report.failed, 1);
    assert!(target.join("nested/.git").is_dir());
}

#[test]
fn dry_run_preserves_directory_and_permanent_removes_it() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let target = root.join("node_modules");
    fs::create_dir_all(&target).unwrap();
    fs::write(root.join("package-lock.json"), b"{}").unwrap();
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

#[test]
fn rejects_toctou_inode_replacement_and_symlink_swap() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let rules = RuleEngine::default();

    // 1. inode 변경 감지 테스트
    let replaced_dir = root.join("replaced");
    fs::create_dir_all(&replaced_dir).unwrap();
    let id_before = capture_identity(&replaced_dir).unwrap();
    fs::remove_dir_all(&replaced_dir).unwrap();
    fs::create_dir_all(&replaced_dir).unwrap();
    fs::write(replaced_dir.join("new_data.txt"), b"keep").unwrap();

    let report_ino = execute_delete_with_identities(
        &[id_before],
        DeleteMethod::Permanent,
        &rules,
        false,
        Some(&root),
        false,
    );
    assert_eq!(report_ino.succeeded, 0);
    assert_eq!(report_ino.failed, 1);
    assert!(replaced_dir.join("new_data.txt").exists());

    // 2. 심볼릭 링크 교체 감지 테스트
    let real_victim = root.join("real_victim");
    let swapped = root.join("swapped");
    fs::create_dir_all(&real_victim).unwrap();
    fs::write(real_victim.join("important.txt"), b"keep").unwrap();
    fs::create_dir_all(&swapped).unwrap();
    let id_swapped = capture_identity(&swapped).unwrap();
    fs::remove_dir_all(&swapped).unwrap();
    symlink(&real_victim, &swapped).unwrap();

    let report_sym = execute_delete_with_identities(
        &[id_swapped],
        DeleteMethod::Permanent,
        &rules,
        false,
        Some(&root),
        false,
    );
    assert_eq!(report_sym.succeeded, 0);
    assert_eq!(report_sym.failed, 1);
    assert!(real_victim.join("important.txt").exists());
}

#[test]
fn trash_failure_does_not_fallback_to_permanent_delete() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let rules = RuleEngine::default();

    // 삭제 검증 단계에서 거부되는 보호 경로를 Trash로 요청했을 때 영구 삭제로 전환되지 않고 원본이 유지되어야 함
    let protected = root.join(".git");
    fs::create_dir_all(&protected).unwrap();
    fs::write(protected.join("HEAD"), b"ref: refs/heads/main\n").unwrap();

    let report = execute_delete(
        std::slice::from_ref(&protected),
        DeleteMethod::Trash,
        &rules,
        false,
        Some(&root),
        false,
    );
    assert_eq!(report.method, DeleteMethod::Trash);
    assert_eq!(report.succeeded, 0);
    assert_eq!(report.failed, 1);
    assert!(protected.join("HEAD").exists());
}
