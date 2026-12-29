use crate::deleter::capture_identity;
use crate::model::TargetIdentity;
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const STANDARD_PREFIXES: [&str; 2] = ["/opt/homebrew", "/usr/local"];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Package {
    Brew {
        prefix: PathBuf,
        name: String,
        cask: bool,
    },
    Npm {
        prefix: PathBuf,
        name: String,
    },
}

impl Package {
    pub(super) fn root(&self) -> PathBuf {
        match self {
            Self::Brew { prefix, name, cask } => prefix
                .join(if *cask { "Caskroom" } else { "Cellar" })
                .join(name),
            Self::Npm { prefix, name } => prefix.join("lib/node_modules").join(name),
        }
    }

    pub(super) fn label(&self) -> &'static str {
        match self {
            Self::Brew { cask: true, .. } => "brew cask",
            Self::Brew { cask: false, .. } => "brew formula",
            Self::Npm { .. } => "npm",
        }
    }

    pub(super) fn uninstall(&self, home: &Path) -> io::Result<(Command, Vec<TargetIdentity>)> {
        let (mut command, files) = match self {
            Self::Brew { prefix, name, cask } => {
                if !STANDARD_PREFIXES
                    .iter()
                    .any(|path| prefix == Path::new(path))
                {
                    return Err(io::Error::other(
                        "표준 경로에 설치된 Homebrew만 자동 제거에 사용할 수 있습니다.",
                    ));
                }
                let brew = manager_file(&prefix.join("bin/brew"), prefix, true)?;
                if brew != prefix.join("bin/brew") && brew != prefix.join("Homebrew/bin/brew") {
                    return Err(io::Error::other(
                        "Homebrew 실행 파일 경로를 확인할 수 없습니다.",
                    ));
                }
                let mut command = Command::new(&brew);
                command.args([
                    "uninstall",
                    if *cask { "--cask" } else { "--formula" },
                    "--",
                    name,
                ]);
                (command, vec![brew])
            }
            Self::Npm { prefix, name } => {
                if !standard_node_prefix(prefix, home) && *prefix != home.join(".npm-global") {
                    return Err(io::Error::other("npm 전역 설치 경로를 확인할 수 없습니다."));
                }
                let (node, npm) = std::iter::once(prefix.as_path())
                    .chain(STANDARD_PREFIXES.iter().map(Path::new))
                    .find_map(|runtime| npm_runtime(runtime, home).ok())
                    .ok_or_else(|| {
                        io::Error::other(
                            "표준 경로에서 Node.js와 npm 실행 파일을 확인할 수 없습니다.",
                        )
                    })?;
                let mut command = Command::new(&node);
                command
                    .arg(&npm)
                    .args([
                        "--global",
                        "--ignore-scripts",
                        "--offline",
                        "--userconfig=/dev/null",
                        "--globalconfig=/private/var/empty/housekeeper-npmrc",
                        "--prefix",
                    ])
                    .arg(prefix)
                    .args(["uninstall", "--", name]);
                (command, vec![node, npm])
            }
        };
        command
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .current_dir("/");
        if matches!(self, Self::Brew { .. }) {
            command
                .env("HOMEBREW_NO_AUTO_UPDATE", "1")
                .env("HOMEBREW_NO_AUTOREMOVE", "1");
        }
        let identities = files
            .iter()
            .map(|file| capture_identity(file).map_err(io::Error::other))
            .collect::<io::Result<Vec<_>>>()?;
        Ok((command, identities))
    }
}

fn standard_node_prefix(prefix: &Path, home: &Path) -> bool {
    STANDARD_PREFIXES.iter().any(|base| {
        let base = Path::new(base);
        prefix == base
            || prefix
                .strip_prefix(base.join("Cellar"))
                .is_ok_and(|relative| {
                    let mut parts = relative.iter();
                    parts
                        .next()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name == "node" || name.starts_with("node@"))
                        && parts.next().is_some()
                        && parts.next().is_none()
                })
    }) || prefix
        .strip_prefix(home.join(".nvm/versions/node"))
        .is_ok_and(|relative| {
            relative.components().count() == 1
                && relative
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with('v'))
        })
}

fn npm_runtime(prefix: &Path, home: &Path) -> io::Result<(PathBuf, PathBuf)> {
    if !standard_node_prefix(prefix, home) || prefix.canonicalize()? != prefix {
        return Err(io::Error::other("Node.js 설치 경로를 확인할 수 없습니다."));
    }
    let node = manager_file(&prefix.join("bin/node"), prefix, true)?;
    let npm = manager_file(&prefix.join("bin/npm"), prefix, false)?;
    let runtime_prefix = node.parent().and_then(Path::parent);
    if npm != prefix.join("lib/node_modules/npm/bin/npm-cli.js")
        && !runtime_prefix
            .is_some_and(|runtime| npm == runtime.join("lib/node_modules/npm/bin/npm-cli.js"))
    {
        return Err(io::Error::other("npm 스크립트 경로를 확인할 수 없습니다."));
    }
    if !runtime_prefix.is_some_and(|runtime| {
        standard_node_prefix(runtime, home) && node == runtime.join("bin/node")
    }) {
        return Err(io::Error::other(
            "Node.js 실행 파일 경로를 확인할 수 없습니다.",
        ));
    }
    Ok((node, npm))
}

fn manager_file(path: &Path, prefix: &Path, executable: bool) -> io::Result<PathBuf> {
    let canonical = path.canonicalize()?;
    let metadata = canonical.metadata()?;
    if !canonical.starts_with(prefix)
        || !metadata.is_file()
        || metadata.permissions().mode() & 0o022 != 0
        || (executable && !is_executable(&metadata))
    {
        return Err(io::Error::other(format!(
            "패키지 관리자 파일을 신뢰할 수 없습니다 {path:?}"
        )));
    }
    Ok(canonical)
}

pub(super) fn system_path(path: &Path) -> bool {
    ["/System", "/bin", "/sbin", "/private/var", "/Library/Apple"]
        .iter()
        .any(|root| path.starts_with(root))
        || (path.starts_with("/usr") && !path.starts_with("/usr/local"))
}

pub(super) fn is_executable(metadata: &fs::Metadata) -> bool {
    metadata.is_file() && metadata.permissions().mode() & 0o111 != 0
}

pub(super) fn path_directories() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut directories: Vec<_> = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute() && !system_path(dir))
        .filter_map(|dir| dir.canonicalize().ok())
        .filter(|dir| !system_path(dir))
        .collect();
    directories.sort_unstable();
    directories.dedup();
    directories
}

pub(super) fn cli_owner(entry: &Path, executable: &Path) -> Option<Package> {
    for root in executable.ancestors().skip(1) {
        let Some(parent) = root.parent() else {
            continue;
        };
        let Some(store) = parent.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        let Some(prefix) = parent.parent() else {
            continue;
        };
        let Some(name) = root.file_name().and_then(|value| value.to_str()) else {
            continue;
        };
        if matches!(store, "Cellar" | "Caskroom")
            && prefix.join("bin/brew").is_file()
            && !name.starts_with('-')
        {
            let version = executable.strip_prefix(root).ok()?.components().next()?;
            let cask = store == "Caskroom";
            if cask && root.join(".metadata").is_dir()
                || !cask && root.join(version).join("INSTALL_RECEIPT.json").is_file()
            {
                return Some(Package::Brew {
                    prefix: prefix.into(),
                    name: name.into(),
                    cask,
                });
            }
        }
    }

    let bin = entry.parent()?;
    let prefix = bin.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    let modules = prefix.join("lib/node_modules").canonicalize().ok()?;
    let relative = executable.strip_prefix(&modules).ok()?;
    let mut parts = relative.iter();
    let first = parts.next()?.to_str()?;
    let package = if first.starts_with('@') {
        Path::new(first).join(parts.next()?)
    } else {
        PathBuf::from(first)
    };
    let name = package.to_str()?;
    if name.starts_with('-')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'@' | b'/' | b'.' | b'_' | b'-'))
    {
        return None;
    }
    let manifest = fs::read(modules.join(&package).join("package.json")).ok()?;
    let manifest: serde_json::Value = serde_json::from_slice(&manifest).ok()?;
    if manifest.get("name")?.as_str()? != name {
        return None;
    }
    Some(Package::Npm {
        prefix: prefix.into(),
        name: name.into(),
    })
}

fn children(path: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(path)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
}

pub(super) fn brew_prefixes(directories: &[PathBuf]) -> Vec<PathBuf> {
    let mut prefixes = vec![PathBuf::from("/opt/homebrew"), PathBuf::from("/usr/local")];
    prefixes.extend(directories.iter().filter_map(|dir| {
        dir.join("brew")
            .is_file()
            .then(|| dir.parent().map(Path::to_path_buf))
            .flatten()
    }));
    prefixes.sort_unstable();
    prefixes.dedup();
    prefixes.retain(|prefix| prefix.join("bin/brew").is_file());
    prefixes
}

pub(super) fn installed_bin_directories(prefixes: &[PathBuf], home: Option<&Path>) -> Vec<PathBuf> {
    let mut bins = vec![
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/opt/homebrew/bin"),
    ];
    if let Some(home) = home {
        bins.extend([
            home.join("bin"),
            home.join(".local/bin"),
            home.join(".npm-global/bin"),
        ]);
    }
    let nvm = std::env::var_os("NVM_DIR")
        .map(PathBuf::from)
        .or_else(|| home.map(|home| home.join(".nvm")));
    if let Some(nvm) = nvm {
        bins.extend(children(&nvm.join("versions/node")).map(|version| version.join("bin")));
    }
    for prefix in prefixes {
        for package in children(&prefix.join("Cellar")) {
            for version in
                children(&package).filter(|path| path.join("INSTALL_RECEIPT.json").is_file())
            {
                bins.extend([version.join("bin"), version.join("sbin")]);
            }
        }
    }
    bins.into_iter()
        .filter_map(|path| path.canonicalize().ok())
        .filter(|path| !system_path(path))
        .collect()
}

pub(super) fn cask_apps(prefixes: &[PathBuf]) -> Vec<(PathBuf, Package)> {
    let mut apps = Vec::new();
    for prefix in prefixes {
        for root in children(&prefix.join("Caskroom")) {
            let Some(name) = root.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            if name.starts_with('-') || !root.join(".metadata").is_dir() {
                continue;
            }
            for version in children(&root)
                .filter(|path| path.file_name().is_some_and(|name| name != ".metadata"))
            {
                for artifact in children(&version).filter(|path| super::is_app(path)) {
                    if artifact.is_symlink()
                        && let Ok(app) = artifact.canonicalize()
                        && super::is_app(&app)
                        && !system_path(&app)
                    {
                        apps.push((
                            app,
                            Package::Brew {
                                prefix: prefix.clone(),
                                name: name.into(),
                                cask: true,
                            },
                        ));
                    }
                }
            }
        }
    }
    apps.sort_unstable();
    apps.dedup();
    apps
}

pub(super) fn executable(path: &Path) -> io::Result<(PathBuf, fs::Metadata)> {
    let canonical = path.canonicalize()?;
    let metadata = fs::metadata(&canonical)?;
    if system_path(&canonical) || !is_executable(&metadata) {
        return Err(io::Error::other(
            "시스템 경로 또는 실행 파일이 아닌 경로는 지원하지 않습니다.",
        ));
    }
    Ok((canonical, metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_accepts_conventional_node_prefixes() {
        let home = Path::new("/Users/example");
        assert!(standard_node_prefix(
            Path::new("/opt/homebrew/Cellar/node@22/22.1.0"),
            home
        ));
        assert!(standard_node_prefix(
            &home.join(".nvm/versions/node/v24.0.0"),
            home
        ));
        assert!(!standard_node_prefix(&home.join("Downloads/node"), home));
        assert!(!standard_node_prefix(
            &home.join(".nvm/versions/node/v24.0.0/lib"),
            home
        ));
    }

    #[test]
    fn recognizes_scoped_npm_commands_only_under_their_global_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let prefix = temp.path().canonicalize().unwrap();
        let package = prefix.join("lib/node_modules/@example/tool");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package.json"), r#"{"name":"@example/tool"}"#).unwrap();
        let executable = package.join("cli.js");
        fs::write(&executable, "").unwrap();

        assert_eq!(
            cli_owner(&prefix.join("bin/tool"), &executable),
            Some(Package::Npm {
                prefix: prefix.clone(),
                name: "@example/tool".into()
            })
        );
        assert_eq!(cli_owner(&prefix.join("other/bin/tool"), &executable), None);
    }
}
