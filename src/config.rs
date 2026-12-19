use crate::model::{LeafMode, parse_size};
use serde::Deserialize;
use std::path::PathBuf;

/// ~/.config/housekeeper/config.toml 사용자 설정 스키마
#[derive(Debug, Clone, Default, Deserialize)]
pub struct AppConfig {
    /// 기본 탐지 모드
    pub default_mode: Option<LeafMode>,
    /// 기본 최소 용량 문자열 (예: "10M", "100M")
    pub default_min_size: Option<String>,
    /// 기본 최대 표시 개수
    pub default_top: Option<usize>,
    /// Binary(1024) 단위 기본 사용 여부
    pub binary_units: Option<bool>,
    /// 스캔 제외 경로 또는 이름 패턴 목록
    #[serde(default)]
    pub excludes: Vec<String>,
    /// 사용자 정의 Safe 규칙 패턴 목록
    #[serde(default)]
    pub custom_safe_rules: Vec<String>,
    /// 사용자 정의 Protected 규칙 패턴 목록
    #[serde(default)]
    pub custom_protected_rules: Vec<String>,
}

impl AppConfig {
    /// 기본 설정 파일 경로(~/.config/housekeeper/config.toml) 반환
    pub fn default_path() -> Option<PathBuf> {
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join(".config")
                .join("housekeeper")
                .join("config.toml"),
        )
    }

    /// 설정 파일이 존재하면 로드하고, 없으면 기본값 반환
    /// 파싱 오류 시에는 stderr에 경고만 남기고 기본값으로 계속 진행
    pub fn load() -> Self {
        let Some(path) = Self::default_path() else {
            return Self::default();
        };
        if !path.is_file() {
            return Self::default();
        }
        match std::fs::read_to_string(&path) {
            Ok(content) => toml::from_str(&content).unwrap_or_else(|err| {
                eprintln!(
                    "housekeeper: 설정 파일 파싱 실패 ({}): {err}",
                    path.display()
                );
                Self::default()
            }),
            Err(err) => {
                eprintln!(
                    "housekeeper: 설정 파일 읽기 실패 ({}): {err}",
                    path.display()
                );
                Self::default()
            }
        }
    }

    /// default_min_size 문자열을 파싱하여 바이트 값 반환 (기본 10 MB)
    pub fn resolved_min_size(&self) -> u64 {
        self.default_min_size
            .as_deref()
            .and_then(|s| parse_size(s).ok())
            .unwrap_or(10_000_000)
    }
}
