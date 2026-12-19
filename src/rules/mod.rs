pub mod defaults;

use crate::model::{LeafMode, RiskLevel};
use serde::Serialize;
use std::path::{Component, Path, PathBuf};

/// 규칙 엔진 인스턴스 (홈 경로 및 사용자 정의 패턴 보관)
#[derive(Debug, Clone)]
pub struct RuleEngine {
    home_dir: Option<PathBuf>,
    excluded_patterns: Vec<String>,
    custom_safe_patterns: Vec<String>,
    custom_protected_patterns: Vec<String>,
}

/// MCP 리소스(housekeeper://rules) 직렬화용 활성 규칙 요약
#[derive(Debug, Clone, Serialize)]
pub struct RulesSummary {
    pub bundle_extensions: Vec<&'static str>,
    pub smart_unit_names: Vec<&'static str>,
    pub safe_home_prefixes: Vec<&'static str>,
    pub caution_home_prefixes: Vec<&'static str>,
    pub protected_home_prefixes: Vec<&'static str>,
    pub absolute_forbidden_paths: Vec<&'static str>,
    pub custom_safe_patterns: Vec<String>,
    pub custom_protected_patterns: Vec<String>,
    pub excluded_patterns: Vec<String>,
}

impl Default for RuleEngine {
    fn default() -> Self {
        Self::new(Vec::new(), Vec::new(), Vec::new())
    }
}

impl RuleEngine {
    /// 사용자 설정을 반영한 규칙 엔진 생성
    /// macOS의 /var -> /private/var 등 심볼릭 링크 별칭을 고려해 존재하는 절대 패턴은 정규화 경로도 함께 등록
    pub fn new(
        excluded_patterns: Vec<String>,
        custom_safe_patterns: Vec<String>,
        custom_protected_patterns: Vec<String>,
    ) -> Self {
        let home_dir = std::env::var_os("HOME").map(PathBuf::from);
        let expand_and_canon = |patterns: Vec<String>| -> Vec<String> {
            let mut out = Vec::with_capacity(patterns.len());
            for p in patterns {
                let raw_path = Path::new(&p);
                if raw_path.is_absolute()
                    && let Ok(canon) = std::fs::canonicalize(raw_path)
                {
                    let canon_str = canon.to_string_lossy().into_owned();
                    if canon_str != p {
                        out.push(canon_str);
                    }
                }
                out.push(p);
            }
            out
        };
        Self {
            home_dir,
            excluded_patterns: expand_and_canon(excluded_patterns),
            custom_safe_patterns: expand_and_canon(custom_safe_patterns),
            custom_protected_patterns: expand_and_canon(custom_protected_patterns),
        }
    }

    /// 현재 홈 디렉토리 반환
    pub fn home_dir(&self) -> Option<&Path> {
        self.home_dir.as_deref()
    }

    /// 활성 규칙 요약 반환 (housekeeper://rules 용)
    pub fn summary(&self) -> RulesSummary {
        RulesSummary {
            bundle_extensions: defaults::BUNDLE_EXTENSIONS.to_vec(),
            smart_unit_names: defaults::SMART_UNIT_NAMES.to_vec(),
            safe_home_prefixes: defaults::SAFE_HOME_PREFIXES
                .iter()
                .map(|(p, _)| *p)
                .collect(),
            caution_home_prefixes: defaults::CAUTION_HOME_PREFIXES
                .iter()
                .map(|(p, _)| *p)
                .collect(),
            protected_home_prefixes: defaults::PROTECTED_HOME_PREFIXES
                .iter()
                .map(|(p, _)| *p)
                .collect(),
            absolute_forbidden_paths: defaults::ABSOLUTE_FORBIDDEN_PATHS.to_vec(),
            custom_safe_patterns: self.custom_safe_patterns.clone(),
            custom_protected_patterns: self.custom_protected_patterns.clone(),
            excluded_patterns: self.excluded_patterns.clone(),
        }
    }

    /// 어떤 옵션으로도 삭제가 금지된 절대 경로인지 확인
    pub fn is_absolute_forbidden(&self, path: &Path) -> bool {
        let path_str = path.to_string_lossy();
        if defaults::ABSOLUTE_FORBIDDEN_PATHS
            .iter()
            .any(|p| path_str.as_ref() == *p)
        {
            return true;
        }
        if let Some(home) = &self.home_dir
            && path == home
        {
            return true;
        }
        false
    }

    /// 스캔 자체를 건너뛰어야 하는 경로인지 판정
    pub fn is_excluded(&self, path: &Path, name: &str) -> bool {
        if name.starts_with("com.apple.TimeMachine.") {
            return true;
        }
        let path_str = path.to_string_lossy();
        if defaults::SYSTEM_EXCLUDED_PATHS
            .iter()
            .any(|prefix| path_str == *prefix || path_str.starts_with(&format!("{prefix}/")))
        {
            return true;
        }
        for pattern in &self.excluded_patterns {
            if matches_user_pattern(pattern, &path_str, name) {
                return true;
            }
        }
        false
    }

    /// 디렉토리 이름이 macOS 번들/패키지인지 판정
    pub fn is_bundle_leaf(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        defaults::BUNDLE_EXTENSIONS
            .iter()
            .any(|ext| lower.ends_with(ext))
    }

    /// 탐색 모드에 따라 해당 디렉토리를 가상 리프(누적 전용 서브트리)로 취급할지 판정
    pub fn is_virtual_leaf(&self, mode: LeafMode, path: &Path, name: &str) -> bool {
        match mode {
            LeafMode::Strict => false,
            LeafMode::Bundle => Self::is_bundle_leaf(name),
            LeafMode::Smart => Self::is_bundle_leaf(name) || self.is_smart_unit(path, name),
        }
    }

    /// Smart Unit 경계 판정 (의존성, 빌드 산출물, 캐시 단위)
    fn is_smart_unit(&self, path: &Path, name: &str) -> bool {
        if defaults::SMART_UNIT_NAMES.contains(&name) {
            return true;
        }

        // 부모 디렉토리 기준 프로젝트 산출물 경계 확인
        if let Some(parent) = path.parent() {
            match name {
                "target" if parent.join("Cargo.toml").is_file() => return true,
                ".build" if parent.join("Package.swift").is_file() => return true,
                "Pods" if parent.join("Podfile").is_file() => return true,
                "build"
                    if parent.join("build.gradle").is_file()
                        || parent.join("build.gradle.kts").is_file()
                        || parent.join("pubspec.yaml").is_file()
                        || parent.join("CMakeLists.txt").is_file() =>
                {
                    return true;
                }
                _ => {}
            }

            // Xcode DerivedData/<Project>, Archives/<Archive>, CoreSimulator/Devices/<UDID>
            let parent_str = parent.to_string_lossy();
            if parent_str.ends_with("Library/Developer/Xcode/DerivedData")
                || parent_str.ends_with("Library/Developer/Xcode/Archives")
                || parent_str.ends_with("Library/Developer/CoreSimulator/Devices")
                || parent_str.ends_with("Library/Caches")
                || parent_str.ends_with(".gradle/caches")
            {
                return true;
            }
        }

        false
    }

    /// 경로의 삭제 위험도 등급 및 매칭 사유 판정
    /// 우선순위: 절대 금지/Protected -> 사용자 Protected -> 사용자 Safe -> 기본 Safe -> 기본 Caution -> 미분류(Caution)
    pub fn classify(&self, path: &Path) -> (RiskLevel, Option<String>) {
        let path_str = path.to_string_lossy();
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();

        // 1. 절대 금지 시스템 경로
        if self.is_absolute_forbidden(path) {
            return (RiskLevel::Protected, Some("절대 보호 시스템/홈 경로".to_string()));
        }

        // 2. 시스템 루트 하위 직접 보호 영역
        if path_str.starts_with("/System/")
            || path_str.starts_with("/usr/")
            || path_str.starts_with("/bin/")
            || path_str.starts_with("/sbin/")
            || path_str.starts_with("/Library/")
            || path_str.starts_with("/Applications/")
        {
            return (RiskLevel::Protected, Some("macOS 시스템/앱 영역".to_string()));
        }

        // 3. 사용자 정의 Protected 규칙
        for pattern in &self.custom_protected_patterns {
            if matches_user_pattern(pattern, &path_str, &file_name) {
                return (
                    RiskLevel::Protected,
                    Some(format!("사용자 보호 규칙: {pattern}")),
                );
            }
        }

        // 4. 위치 무관 Protected 디렉토리 이름 (.git, .ssh 등)
        if has_component_name(path, defaults::PROTECTED_DIR_NAMES) {
            for (dir_name, reason) in defaults::PROTECTED_DIR_NAMES {
                if path
                    .components()
                    .any(|c| matches!(c, Component::Normal(os) if os == *dir_name))
                {
                    return (RiskLevel::Protected, Some((*reason).to_string()));
                }
            }
        }

        // 5. 알려진 프로젝트 빌드/의존성 산출물은 ~/Documents/workspace 하위에서도 Safe로 분류
        // (단, 위의 절대 금지/시스템/사용자 보호/.git·.ssh 규칙이 항상 최우선)
        if let Some(reason) = match_safe_project_artifact(path, &file_name) {
            return (RiskLevel::Safe, Some(reason));
        }

        // 6. 홈 상대 Protected 접두사 (~/Documents, ~/Desktop, Keychains 등)
        if let Some(rel) = self.relative_to_home(path) {
            for (prefix, reason) in defaults::PROTECTED_HOME_PREFIXES {
                if rel == Path::new(prefix) || rel.starts_with(prefix) {
                    return (RiskLevel::Protected, Some((*reason).to_string()));
                }
            }
        }

        // 7. 사용자 정의 Safe 규칙
        for pattern in &self.custom_safe_patterns {
            if matches_user_pattern(pattern, &path_str, &file_name) {
                return (RiskLevel::Safe, Some(format!("사용자 안전 규칙: {pattern}")));
            }
        }

        // 8. 홈 상대 Safe 접두사
        if let Some(rel) = self.relative_to_home(path) {
            for (prefix, reason) in defaults::SAFE_HOME_PREFIXES {
                if rel == Path::new(prefix) || rel.starts_with(prefix) {
                    return (RiskLevel::Safe, Some((*reason).to_string()));
                }
            }
        }

        // 9. 홈 상대 Caution 접두사
        if let Some(rel) = self.relative_to_home(path) {
            for (prefix, reason) in defaults::CAUTION_HOME_PREFIXES {
                if rel == Path::new(prefix) || rel.starts_with(prefix) {
                    return (RiskLevel::Caution, Some((*reason).to_string()));
                }
            }
        }

        // 10. 규칙 미분류 경로는 안전을 위해 Caution으로 분류
        (RiskLevel::Caution, None)
    }

    /// 홈 디렉토리 기준 상대 경로 추출
    fn relative_to_home<'a>(&self, path: &'a Path) -> Option<&'a Path> {
        let home = self.home_dir.as_ref()?;
        path.strip_prefix(home).ok()
    }
}

/// 프로젝트 빌드 산출물 또는 캐시 디렉토리(및 그 하위 경로)인지 확인
fn match_safe_project_artifact(path: &Path, file_name: &str) -> Option<String> {
    // 1. 현재 디렉토리 또는 상위 경로가 잘 알려진 의존성/캐시 이름인 경우
    for (dir_name, reason) in defaults::SAFE_DIR_NAMES {
        if file_name == *dir_name
            || path
                .components()
                .any(|c| matches!(c, Component::Normal(os) if os == *dir_name))
        {
            return Some((*reason).to_string());
        }
    }

    // 2. 현재 디렉토리 또는 상위 경로가 매니페스트 파일을 동반한 빌드 디렉토리인 경우
    for ancestor in path.ancestors() {
        let Some(name) = ancestor.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(parent) = ancestor.parent() else {
            continue;
        };
        if name == "target" && parent.join("Cargo.toml").is_file() {
            return Some("Rust Cargo 빌드 산출물".to_string());
        }
        if name == ".build" && parent.join("Package.swift").is_file() {
            return Some("SwiftPM 빌드 산출물".to_string());
        }
        if name == "build"
            && (parent.join("build.gradle").is_file()
                || parent.join("build.gradle.kts").is_file()
                || parent.join("pubspec.yaml").is_file()
                || parent.join("CMakeLists.txt").is_file())
        {
            return Some("프로젝트 빌드 산출물".to_string());
        }
    }

    None
}

/// 경로 구성 요소 중 특정 디렉토리 이름 포함 여부 확인
fn has_component_name(path: &Path, targets: &[(&str, &str)]) -> bool {
    path.components().any(|c| {
        if let Component::Normal(os) = c {
            targets.iter().any(|(name, _)| os == *name)
        } else {
            false
        }
    })
}

/// 간단한 사용자 패턴 매칭 (정확 일치, 접두사, 와일드카드 '*' 지원)
pub fn matches_user_pattern(pattern: &str, path_str: &str, name: &str) -> bool {
    let trimmed = pattern.trim();
    if trimmed.is_empty() {
        return false;
    }

    // "~/" 확장
    let expanded = if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = std::env::var_os("HOME") {
            format!("{}/{rest}", PathBuf::from(home).display())
        } else {
            trimmed.to_string()
        }
    } else {
        trimmed.to_string()
    };

    if !expanded.contains('/') && !expanded.contains('*') {
        return name == expanded;
    }
    if !expanded.contains('*') {
        return path_str == expanded || path_str.starts_with(&format!("{expanded}/"));
    }
    if let Some(prefix) = expanded.strip_suffix("/*") {
        return path_str.starts_with(&format!("{prefix}/"));
    }
    if let Some(suffix) = expanded.strip_prefix("**/") {
        return name == suffix || path_str.ends_with(&format!("/{suffix}"));
    }

    // 일반 와일드카드("*") 글로브 매칭
    wildcard_match(&expanded, path_str)
}

/// 단순 '*' 와일드카드 매처 (외부 regex/glob 의존성 회피)
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0;

    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_idx = Some(pi);
            match_idx = ti;
            pi += 1;
        } else if let Some(si) = star_idx {
            pi = si + 1;
            match_idx += 1;
            ti = match_idx;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_protected_and_safe_paths() {
        let engine = RuleEngine::default();
        assert_eq!(engine.classify(Path::new("/")).0, RiskLevel::Protected);
        assert_eq!(engine.classify(Path::new("/System/Library")).0, RiskLevel::Protected);
        assert_eq!(
            engine.classify(Path::new("/tmp/project/.git/objects")).0,
            RiskLevel::Protected
        );
        assert_eq!(
            engine.classify(Path::new("/tmp/project/node_modules")).0,
            RiskLevel::Safe
        );
        assert_eq!(
            engine.classify(Path::new("/tmp/unclassified_dir")).0,
            RiskLevel::Caution
        );
    }

    #[test]
    fn detects_bundles_and_exclusions() {
        let engine = RuleEngine::new(vec!["skip_me".to_string()], vec![], vec![]);
        assert!(RuleEngine::is_bundle_leaf("MyApp.xcarchive"));
        assert!(RuleEngine::is_bundle_leaf("Example.app"));
        assert!(!RuleEngine::is_bundle_leaf("src"));
        assert!(engine.is_excluded(Path::new("/dev/fd"), "fd"));
        assert!(engine.is_excluded(Path::new("/tmp/a/skip_me"), "skip_me"));
        assert!(engine.is_excluded(
            Path::new("/tmp/com.apple.TimeMachine.2026"),
            "com.apple.TimeMachine.2026"
        ));
    }

    #[test]
    fn custom_rules_override_defaults() {
        let engine = RuleEngine::new(
            vec![],
            vec!["/tmp/my_cache/*".to_string()],
            vec!["/tmp/my_cache/keep".to_string()],
        );
        assert_eq!(
            engine.classify(Path::new("/tmp/my_cache/drop")).0,
            RiskLevel::Safe
        );
        assert_eq!(
            engine.classify(Path::new("/tmp/my_cache/keep")).0,
            RiskLevel::Protected
        );
    }

    #[test]
    fn project_artifacts_inside_documents_are_safe_while_docs_stay_protected() {
        let engine = RuleEngine::default();
        if let Some(home) = engine.home_dir() {
            // 실제 사용자 문서는 보호 유지
            assert_eq!(
                engine.classify(&home.join("Documents/notes")).0,
                RiskLevel::Protected
            );
            // Documents/workspace 하위의 node_modules 및 .git은 각각 Safe / Protected
            assert_eq!(
                engine.classify(&home.join("Documents/workspace/app/node_modules")).0,
                RiskLevel::Safe
            );
            assert_eq!(
                engine.classify(&home.join("Documents/workspace/app/node_modules/pkg/dist")).0,
                RiskLevel::Safe
            );
            assert_eq!(
                engine.classify(&home.join("Documents/workspace/app/.git/objects")).0,
                RiskLevel::Protected
            );
        }

        // 임시 Cargo 프로젝트 내부 target/debug/out은 strict 모드에서도 Safe
        let tmp = std::env::temp_dir().join(format!("hk_rule_test_{}", std::process::id()));
        let nested = tmp.join("target/debug/out");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::write(tmp.join("Cargo.toml"), b"[package]\nname = \"x\"\n").unwrap();
        assert_eq!(engine.classify(&nested).0, RiskLevel::Safe);
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
