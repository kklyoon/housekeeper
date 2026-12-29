use crate::cli::AppCommand;
use crate::config::AppConfig;
use crate::deleter::{
    execute_delete_with_identities, validate_delete_policy, validate_targets,
    verify_target_unchanged,
};
use crate::model::DeleteMethod;
use crate::rules::RuleEngine;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};
use std::{
    collections::{BTreeMap, btree_map::Entry},
    fs,
};

mod packages;
use packages::Package;

pub fn run(action: AppCommand, config: AppConfig, dry_run: bool) -> io::Result<()> {
    if !cfg!(target_os = "macos") {
        return Err(io::Error::other("앱 명령은 macOS에서 지원합니다."));
    }
    let rules = RuleEngine::new(
        config.excludes,
        config.custom_safe_rules,
        config.custom_protected_rules,
    );
    match action {
        AppCommand::Unused { days } => list_unused(days, rules.home_dir()),
        AppCommand::Uninstall {
            path,
            apply,
            allow_protected,
            related,
            zap,
            allow_package_manager,
        } => {
            if zap {
                return Err(io::Error::other(
                    "검증할 수 없는 --zap 정리는 지원하지 않습니다. 확인한 경로를 --related로 지정하세요.",
                ));
            }
            uninstall(
                &path,
                &related,
                apply && !dry_run,
                allow_protected,
                allow_package_manager,
                &rules,
            )
        }
    }
}

fn is_app(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
}

fn collect_apps(root: &Path, apps: &mut Vec<PathBuf>) -> io::Result<()> {
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let path = entry.path();
        if !entry.file_type()?.is_dir() {
            continue;
        }
        if is_app(&path) {
            apps.push(path);
        } else if !path.extension().is_some_and(|ext| {
            crate::rules::defaults::BUNDLE_EXTENSIONS
                .iter()
                .any(|suffix| ext.eq_ignore_ascii_case(&suffix[1..]))
        }) {
            collect_apps(&path, apps)?;
        }
    }
    Ok(())
}

fn list_unused(days: u32, home: Option<&Path>) -> io::Result<()> {
    let mut apps = Vec::new();
    let mut roots = vec![PathBuf::from("/Applications")];
    if let Some(home) = home {
        roots.push(home.join("Applications"));
    }
    let mut directories = packages::path_directories();
    let prefixes = packages::brew_prefixes(&directories);
    let extra = packages::installed_bin_directories(&prefixes, home);
    directories.extend(extra);
    let casks = packages::cask_apps(&prefixes);
    apps.extend(casks.iter().map(|(path, _)| path.clone()));
    for root in roots {
        match fs::symlink_metadata(&root) {
            Ok(metadata) if metadata.is_dir() => collect_apps(&root, &mut apps)?,
            Ok(_) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(io::Error::other(format!("{root:?}: {err}"))),
        }
    }
    apps.sort_unstable();
    apps.dedup();
    let now = SystemTime::now();
    let cutoff = now - Duration::from_secs(u64::from(days) * 86400);
    let library = home
        .and_then(|path| path.canonicalize().ok())
        .map(|path| path.join("Library"));
    let mut software = BTreeMap::new();
    let mut unknown = 0;
    for app in apps {
        match app_accessed(&app, library.as_deref(), cutoff) {
            Ok(access) => {
                let owner = casks
                    .iter()
                    .find(|(path, _)| *path == app)
                    .map(|(_, owner)| owner.clone());
                record_access(&mut software, owner, app, access);
            }
            Err(_) => unknown += 1,
        }
    }
    let mut visited_dirs = std::collections::HashSet::new();
    for dir in directories {
        if !visited_dirs.insert(dir.clone()) {
            continue;
        }
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if let Ok((executable, metadata)) = packages::executable(&path)
                && !executable.ancestors().skip(1).any(is_app)
            {
                match metadata.accessed() {
                    Ok(accessed) => record_access(
                        &mut software,
                        packages::cli_owner(&path, &executable),
                        path,
                        (accessed, executable),
                    ),
                    Err(_) => unknown += 1,
                }
            }
        }
    }
    let mut unused = Vec::new();
    for ((owner, _), (mut access, path)) in software {
        if access.0 > cutoff {
            continue;
        }
        if let Some(package) = &owner
            && update_latest_file(&package.root(), cutoff, &mut access).is_err()
        {
            unknown += 1;
            continue;
        }
        if access.0 <= cutoff {
            unused.push((access.0, path, owner, access.1));
        }
    }
    unused.sort_unstable();
    for (accessed, path, owner, file) in unused {
        let age_days = now
            .duration_since(accessed)
            .map_err(io::Error::other)?
            .as_secs()
            / 86400;
        let label = owner
            .as_ref()
            .map_or(if is_app(&path) { "앱" } else { "CLI" }, Package::label);
        println!("마지막 접근 {age_days}일 전\t{label}\t{path:?}\t기준 파일 {file:?}");
    }
    if unknown > 0 {
        eprintln!("파일 접근 시각을 확인할 수 없는 항목 {unknown}개");
    }
    Ok(())
}

type FileAccess = (SystemTime, PathBuf);
type AccessTimes = BTreeMap<(Option<Package>, PathBuf), (FileAccess, PathBuf)>;

fn record_access(
    times: &mut AccessTimes,
    owner: Option<Package>,
    path: PathBuf,
    access: FileAccess,
) {
    let key_path = if owner.is_some() {
        PathBuf::new()
    } else {
        path.clone()
    };
    let record = match times.entry((owner, key_path)) {
        Entry::Vacant(entry) => {
            entry.insert((access, path));
            return;
        }
        Entry::Occupied(entry) => entry.into_mut(),
    };
    if access > record.0 {
        record.0 = access;
    }
    if is_app(&path) && !is_app(&record.1) {
        record.1 = path;
    }
}

fn app_accessed(app: &Path, library: Option<&Path>, cutoff: SystemTime) -> io::Result<FileAccess> {
    let mut latest = executable_accessed(app)?;
    update_latest_file(app, cutoff, &mut latest)?;
    if latest.0 <= cutoff
        && let Some(library) = library
        && let Ok(id) = bundle_string(app, "CFBundleIdentifier")
    {
        for path in related_paths(library, id.trim())? {
            update_latest_file(&path, cutoff, &mut latest)?;
        }
    }
    Ok(latest)
}

fn update_latest_file(path: &Path, cutoff: SystemTime, latest: &mut FileAccess) -> io::Result<()> {
    if latest.0 > cutoff {
        return Ok(());
    }
    let metadata = fs::symlink_metadata(path)?;
    if metadata.is_dir() {
        for entry in fs::read_dir(path)? {
            update_latest_file(&entry?.path(), cutoff, latest)?;
            if latest.0 > cutoff {
                break;
            }
        }
    } else if metadata.is_file() {
        // Reading these manifests during discovery can update their atime.
        if path
            .file_name()
            .is_some_and(|name| name == "Info.plist" || name == "package.json")
        {
            return Ok(());
        }
        let accessed = metadata.accessed()?;
        if accessed > latest.0 || (accessed == latest.0 && path > latest.1.as_path()) {
            *latest = (accessed, path.to_path_buf());
        }
    }
    Ok(())
}

fn executable_accessed(app: &Path) -> io::Result<FileAccess> {
    let name = bundle_string(app, "CFBundleExecutable")?;
    let name = std::ffi::OsStr::new(&name);
    if Path::new(name).file_name() != Some(name) {
        return Err(io::Error::other("유효한 주 실행 파일 이름이 필요합니다."));
    }
    let bundle = app.canonicalize()?;
    let executable = bundle.join("Contents/MacOS").join(name).canonicalize()?;
    let metadata = fs::metadata(&executable)?;
    if !executable.starts_with(&bundle) || !metadata.is_file() {
        return Err(io::Error::other("번들 내부의 실행 파일이 필요합니다."));
    }
    Ok((metadata.accessed()?, executable))
}

fn bundle_string(app: &Path, key: &str) -> io::Result<String> {
    let output = Command::new("/usr/bin/plutil")
        .args([
            "-extract", key, "raw", "-expect", "string", "-n", "-o", "-", "--",
        ])
        .arg(app.join("Contents/Info.plist"))
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "Info.plist에서 {key} 값을 읽을 수 없습니다."
        )));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

fn related_paths(library: &Path, id: &str) -> io::Result<Vec<PathBuf>> {
    if !id.contains('.')
        || id.split('.').any(str::is_empty)
        || !id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
    {
        return Err(io::Error::other("유효한 번들 ID가 필요합니다."));
    }

    let mut paths = Vec::new();
    for (parent, suffix) in [
        ("Application Support", ""),
        ("Application Scripts", ""),
        ("Caches", ""),
        ("Containers", ""),
        ("HTTPStorages", ""),
        ("HTTPStorages", ".binarycookies"),
        ("Cookies", ".binarycookies"),
        ("Logs", ""),
        ("Preferences", ".plist"),
        ("Saved Application State", ".savedState"),
        ("WebKit", ""),
        ("LaunchAgents", ".plist"),
    ] {
        let path = library.join(parent).join(format!("{id}{suffix}"));
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_symlink() => eprintln!("심볼릭 링크 제외 {path:?}"),
            Ok(_) if fs::canonicalize(&path)? == path => paths.push(path),
            Ok(_) => eprintln!("경로 별칭 제외 {path:?}"),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(io::Error::other(format!("{path:?}: {err}"))),
        }
    }
    Ok(paths)
}

fn uninstall(
    path: &Path,
    related: &[PathBuf],
    apply: bool,
    allow_protected: bool,
    allow_package_manager: bool,
    rules: &RuleEngine,
) -> io::Result<()> {
    let entry = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .canonicalize()?
        .join(
            path.file_name()
                .ok_or_else(|| io::Error::other("파일 경로가 필요합니다."))?,
        );
    let target = entry.canonicalize()?;
    if packages::system_path(&target) || target.ancestors().skip(1).any(is_app) {
        return Err(io::Error::other(
            "시스템 경로와 앱 번들 내부의 항목은 제거할 수 없습니다.",
        ));
    }
    let mut paths = vec![target.clone()];
    let owner = if is_app(&target) && target.is_dir() {
        let id = bundle_string(&target, "CFBundleIdentifier")?;
        let home = rules
            .home_dir()
            .ok_or_else(|| io::Error::other("홈 디렉토리를 확인할 수 없습니다."))?;
        paths.extend(related_paths(&home.join("Library"), id.trim())?);
        let casks = packages::cask_apps(&packages::brew_prefixes(&packages::path_directories()));
        let mut owners = casks
            .into_iter()
            .filter(|(app, _)| *app == target)
            .map(|(_, owner)| owner);
        let owner = owners.next();
        if owners.next().is_some() {
            return Err(io::Error::other(
                "앱에 여러 Homebrew cask가 연결되어 있습니다.",
            ));
        }
        owner
    } else {
        packages::executable(&entry)?;
        packages::cli_owner(&entry, &target)
    };
    if owner.is_none() && entry != target {
        return Err(io::Error::other(
            "설치 관리자를 확인할 수 없는 심볼릭 링크입니다.",
        ));
    }
    for path in related {
        let canonical = path.canonicalize()?;
        if fs::symlink_metadata(path)?.is_symlink() || packages::system_path(&canonical) {
            return Err(io::Error::other(format!(
                "관련 파일로 지정할 수 없는 경로 {path:?}"
            )));
        }
        if !canonical.starts_with(&target) {
            paths.push(canonical);
        }
    }
    paths.sort_unstable();
    paths.dedup();
    let mut manager = None;
    let mut package_target = None;
    if let Some(owner) = &owner {
        let home = rules
            .home_dir()
            .ok_or_else(|| io::Error::other("홈 디렉토리를 확인할 수 없습니다."))?;
        let root = owner.root();
        if root.canonicalize()? != root || packages::system_path(&root) {
            return Err(io::Error::other(
                "정규화된 패키지 설치 경로를 확인할 수 없습니다.",
            ));
        }
        let mut validation =
            validate_targets(std::slice::from_ref(&root), rules, allow_protected, None);
        if let Some(rejection) = validation.rejected.first() {
            println!(
                "패키지 설치 경로 차단 {:?} ({})",
                rejection.path, rejection.reason
            );
        }
        package_target = validation.approved_targets.pop();
        let (command, identities) = owner.uninstall(home)?;
        println!(
            "패키지 관리자 제거 {:?} {:?}",
            command.get_program(),
            command.get_args()
        );
        println!(
            "패키지 설치 경로 {root:?}. 패키지 관리자 제거 규칙은 경로 밖의 등록 파일과 링크에도 적용될 수 있습니다."
        );
        manager = Some((command, identities));
    }

    let mut plan = validate_targets(&paths, rules, allow_protected, None);
    for item in &plan.approved_targets {
        if manager.is_some() && item.path == target {
            println!("패키지 소속 실행 경로 {:?}", entry);
        } else {
            println!("휴지통 이동 후보 {:?}", item.path);
        }
    }
    for item in &plan.rejected {
        println!("차단 {:?} ({})", item.path, item.reason);
    }
    if !apply {
        return Ok(());
    }
    if manager.is_some() && !allow_package_manager {
        return Err(io::Error::other(
            "패키지 관리자를 통한 제거에는 --allow-package-manager가 필요합니다.",
        ));
    }
    if manager.is_some() && package_target.is_none() {
        return Err(io::Error::other("패키지 설치 경로를 검증할 수 없습니다."));
    }
    // 거부되거나 합쳐진 경로가 있으면 계획 전체를 실행하기 전에 중단한다.
    if plan.approved_targets.len() != paths.len() {
        return Err(io::Error::other(
            "모든 후보가 검증되어야 앱을 제거할 수 있습니다.",
        ));
    }
    let app_index = plan
        .approved_targets
        .iter()
        .position(|item| item.path == target)
        .ok_or_else(|| io::Error::other("제거 대상 경로가 검증 중 변경되었습니다."))?;
    let app_target = plan.approved_targets.remove(app_index);
    if plan
        .approved_targets
        .iter()
        .any(|target| !paths.contains(&target.path))
    {
        return Err(io::Error::other("관련 파일 경로가 검증 중 변경되었습니다."));
    }

    print!("위의 소프트웨어와 데이터를 제거하시겠습니까? [y/N] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    if !answer.trim().eq_ignore_ascii_case("y") {
        return Ok(());
    }
    if let Some((command, manager_files)) = manager.as_mut() {
        for item in std::iter::once(&app_target)
            .chain(&plan.approved_targets)
            .chain(&package_target)
        {
            validate_delete_policy(item, rules, allow_protected, None).map_err(io::Error::other)?;
            verify_target_unchanged(item).map_err(io::Error::other)?;
        }
        for item in manager_files {
            verify_target_unchanged(item).map_err(io::Error::other)?;
        }
        if entry.canonicalize()? != target || !command.status()?.success() {
            return Err(io::Error::other("패키지 관리자 제거에 실패했습니다."));
        }
        plan.approved_targets.retain(|item| {
            if fs::symlink_metadata(&item.path)
                .is_err_and(|err| err.kind() == io::ErrorKind::NotFound)
            {
                println!("패키지 제거 후 경로 없음 {:?}", item.path);
                false
            } else {
                true
            }
        });
    }
    let primary = if manager.is_some() {
        Vec::new()
    } else {
        vec![app_target]
    };
    for targets in [primary.as_slice(), &plan.approved_targets] {
        if targets.is_empty() {
            continue;
        }
        let report = execute_delete_with_identities(
            targets,
            DeleteMethod::Trash,
            rules,
            allow_protected,
            None,
            false,
        );
        for item in report.items {
            match item.message {
                Some(message) => eprintln!("이동 실패 {:?} ({message})", item.path),
                None => println!("이동 완료 {:?}", item.path),
            }
        }
        if report.failed > 0 {
            return Err(io::Error::other(
                "일부 후보를 휴지통으로 이동할 수 없습니다.",
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_package_commands_using_the_newest_access() {
        let package = Package::Npm {
            prefix: PathBuf::from("/opt/node"),
            name: "example".into(),
        };
        let mut times = AccessTimes::new();
        let old = std::time::UNIX_EPOCH;
        let recent = old + Duration::from_secs(180 * 86400);
        record_access(
            &mut times,
            Some(package.clone()),
            PathBuf::from("first"),
            (old, PathBuf::from("first")),
        );
        record_access(
            &mut times,
            Some(package),
            PathBuf::from("second"),
            (recent, PathBuf::from("second")),
        );
        assert_eq!(
            times.into_values().collect::<Vec<_>>(),
            [((recent, PathBuf::from("second")), PathBuf::from("first"))]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn considers_bundle_and_related_files_besides_the_executable() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("Example.app");
        let executable = app.join("Contents/MacOS/Main Program");
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::write(
            app.join("Contents/Info.plist"),
            "<plist version=\"1.0\"><dict><key>CFBundleExecutable</key><string>Main Program</string><key>CFBundleIdentifier</key><string>com.example.app</string></dict></plist>",
        )
        .unwrap();
        let accessed = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        fs::File::create(&executable)
            .unwrap()
            .set_times(fs::FileTimes::new().set_accessed(accessed))
            .unwrap();

        assert_eq!(
            executable_accessed(&app).unwrap(),
            (accessed, executable.canonicalize().unwrap())
        );
        let library = temp.path().canonicalize().unwrap().join("Library");
        let state = library.join("Caches/com.example.app/state");
        fs::create_dir_all(state.parent().unwrap()).unwrap();
        let cutoff = accessed + Duration::from_secs(10);
        let later = cutoff + Duration::from_secs(10);
        fs::File::create(&state)
            .unwrap()
            .set_times(fs::FileTimes::new().set_accessed(later))
            .unwrap();
        assert_eq!(
            app_accessed(&app, Some(&library), cutoff).unwrap(),
            (later, state)
        );
    }

    #[test]
    fn related_paths_requires_an_exact_bundle_id_and_skips_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let library = temp.path().canonicalize().unwrap();
        let cache = library.join("Caches");
        fs::create_dir(&cache).unwrap();
        let own = cache.join("com.example.app");
        let other = cache.join("com.example.app.helper");
        fs::create_dir(&own).unwrap();
        fs::create_dir(&other).unwrap();
        std::os::unix::fs::symlink(&other, library.join("Containers")).unwrap();
        fs::create_dir(other.join("com.example.app")).unwrap();

        assert_eq!(related_paths(&library, "com.example.app").unwrap(), [own]);
        assert!(related_paths(&library, "../Caches").is_err());
    }

    #[test]
    fn collects_apps_without_traversing_bundles_or_symlinks() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let app = root.join("Utilities/Example.APP");
        fs::create_dir_all(app.join("Contents/Helper.app")).unwrap();
        fs::create_dir_all(root.join("Example.bundle/Nested.app")).unwrap();
        std::os::unix::fs::symlink(&app, root.join("Alias.app")).unwrap();
        let mut apps = Vec::new();
        collect_apps(root, &mut apps).unwrap();
        assert_eq!(apps, [app]);
    }
}
