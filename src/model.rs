use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::Duration;

/// 리프 디렉토리의 삭제 위험도 분류
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RiskLevel {
    /// 재생성 가능한 빌드 산출물 및 캐시
    Safe,
    /// 재다운로드 비용이 크거나 수동 확인이 필요한 경로
    Caution,
    /// OS 무결성 및 사용자 중요 데이터 (기본 선택 잠금)
    Protected,
}

impl RiskLevel {
    /// TUI 배지용 고정 폭 라벨 반환
    pub fn label(self) -> &'static str {
        match self {
            Self::Safe => "SAFE",
            Self::Caution => "WARN",
            Self::Protected => "LOCK",
        }
    }

    /// CLI/MCP 직렬화용 소문자 이름 반환
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Caution => "caution",
            Self::Protected => "protected",
        }
    }
}

/// 리프 디렉토리 탐지 모드
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum LeafMode {
    /// 하위 디렉토리가 없는 실제 말단 디렉토리 (findBigDir.sh 호환)
    Strict,
    /// macOS 번들/패키지를 단일 리프로 취급
    Bundle,
    /// node_modules, DerivedData 하위 등 실용 단위를 가상 리프로 취급
    Smart,
}

impl LeafMode {
    /// TUI m 키 순환 전환: smart -> bundle -> strict -> smart
    pub fn next(self) -> Self {
        match self {
            Self::Smart => Self::Bundle,
            Self::Bundle => Self::Strict,
            Self::Strict => Self::Smart,
        }
    }

    /// 표시용 소문자 문자열 반환
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Strict => "strict",
            Self::Bundle => "bundle",
            Self::Smart => "smart",
        }
    }
}

/// 스캔 실행 옵션
#[derive(Debug, Clone)]
pub struct ScanOptions {
    /// 스캔 시작 루트 경로
    pub root_path: PathBuf,
    /// 리프 디렉토리 판정 방식
    pub mode: LeafMode,
    /// 결과에 포함할 최소 할당 용량(바이트)
    pub min_allocated_bytes: u64,
    /// 메모리에 유지할 상위 결과 최대 개수
    pub top_n_limit: usize,
    /// 병렬 워커 스레드 수 (APFS 락 경합 방지를 위해 4~8 권장)
    pub max_workers: usize,
    /// 스캔에서 제외할 절대 경로/패턴 목록
    pub excluded_patterns: Vec<String>,
    /// 사용자 정의 Safe 규칙 패턴
    pub custom_safe_patterns: Vec<String>,
    /// 사용자 정의 Protected 규칙 패턴
    pub custom_protected_patterns: Vec<String>,
}

/// 단일 리프 디렉토리 스캔 결과 항목
#[derive(Debug, Clone, Serialize)]
pub struct LeafEntry {
    /// 정규화된 절대 경로
    pub path: PathBuf,
    /// 실제 디스크 할당 크기 합계(바이트)
    pub allocated_bytes: u64,
    /// 논리적 파일 크기 합계(바이트)
    pub logical_bytes: u64,
    /// 포함된 일반 파일 개수
    pub file_count: u64,
    /// iCloud Dataless로 제외된 파일 개수
    pub dataless_count: u64,
    /// 최종 수정 시각(Unix Epoch 초)
    pub modified_epoch_secs: i64,
    /// 규칙 엔진이 판정한 위험도 등급
    pub risk_level: RiskLevel,
    /// 매칭된 규칙 설명 (예: "Xcode DerivedData")
    pub rule_reason: Option<String>,
}

/// TUI 쓰로틀링 전송용 진행률 스냅샷
#[derive(Debug, Clone)]
pub struct ScanProgress {
    /// 누적 탐색 디렉토리 수
    pub visited_dirs: u64,
    /// 누적 탐색 파일 수
    pub visited_files: u64,
    /// 권한 부족(EACCES/EPERM) 등으로 건너뛴 디렉토리 수
    pub skipped_dirs: u64,
    /// 현재까지 수집된 상위 리프 디렉토리 목록(용량 내림차순)
    pub top_entries: Vec<LeafEntry>,
    /// 스캔 경과 시간
    pub elapsed: Duration,
    /// 스캔 완료 여부
    pub is_finished: bool,
    /// 현재 사용된 스캔 백엔드 이름 ("getattrlistbulk" 또는 "posix-fallback")
    pub backend: &'static str,
}

/// 디렉토리 내부 상위 대용량 항목 정보 (인스펙터용)
#[derive(Debug, Clone, Serialize)]
pub struct InspectedEntry {
    /// 직계 항목 이름
    pub name: String,
    /// 절대 경로
    pub path: PathBuf,
    /// 디렉토리 여부
    pub is_dir: bool,
    /// 할당 크기(바이트)
    pub allocated_bytes: u64,
    /// 논리 크기(바이트)
    pub logical_bytes: u64,
}

/// 삭제 실행 방식
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeleteMethod {
    /// macOS 휴지통 이동 (기본값, 복구 가능)
    Trash,
    /// 영구 삭제 (복구 불가)
    Permanent,
}

impl DeleteMethod {
    /// 표시용 문자열 반환
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Trash => "trash",
            Self::Permanent => "permanent",
        }
    }
}

/// MCP 서버 기동 시 고정되는 권한 제한 설정
#[derive(Debug, Clone, Copy)]
pub struct McpServerConfig {
    /// 삭제 계획 및 실행 도구 허용 여부 (기본 false)
    pub allow_delete: bool,
    /// 영구 삭제 실행 허용 여부 (기본 false)
    pub allow_permanent: bool,
    /// Protected 등급 경로 삭제 계획 허용 여부 (기본 false)
    pub allow_protected: bool,
}

/// 삭제 계획 발급 시점의 대상 동일성 식별 정보 (TOCTOU 방어용)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetIdentity {
    /// 정규화된 절대 경로
    pub path: PathBuf,
    /// 디바이스 식별자(st_dev)
    pub dev: u64,
    /// inode 번호(st_ino)
    pub ino: u64,
}

/// MCP plan_delete가 발급하고 execute_delete가 1회 소진하는 검증 완료 삭제 계획
#[derive(Debug, Clone)]
pub struct DeletePlan {
    /// 1회용 계획 식별자
    pub plan_id: String,
    /// realpath 정규화, 보호 규칙 및 (st_dev, st_ino)가 바인딩된 삭제 대상 목록
    pub approved_targets: Vec<TargetIdentity>,
    /// 바인딩된 삭제 방식 (실행 시 변경 불가)
    pub method: DeleteMethod,
    /// 계획 발급 시 승인한 보호 경로 허용 여부
    pub allow_protected: bool,
    /// 예상 확보 용량 합계(바이트)
    pub estimated_bytes: u64,
    /// 만료 시각(Unix Epoch 초, 발급 후 300초)
    pub expires_at_epoch_secs: i64,
}

/// 개별 항목 삭제 실행 결과
#[derive(Debug, Clone, Serialize)]
pub struct DeleteItemResult {
    /// 대상 경로
    pub path: PathBuf,
    /// 성공 여부
    pub ok: bool,
    /// 실패 시 사유 또는 dry-run 안내 메시지
    pub message: Option<String>,
}

/// 전체 삭제 실행 리포트
#[derive(Debug, Clone, Serialize)]
pub struct DeleteReport {
    /// 사용된 삭제 방식
    pub method: DeleteMethod,
    /// dry-run 여부
    pub dry_run: bool,
    /// 성공 건수
    pub succeeded: usize,
    /// 실패 건수
    pub failed: usize,
    /// 삭제 전 볼륨 여유 공간(바이트)
    pub free_before_bytes: Option<u64>,
    /// 삭제 후 볼륨 여유 공간(바이트)
    pub free_after_bytes: Option<u64>,
    /// 실제 볼륨 여유 공간 증가량(바이트, 음수 가능)
    pub freed_delta_bytes: Option<i64>,
    /// 항목별 상세 결과
    pub items: Vec<DeleteItemResult>,
    /// APFS 로컬 스냅샷 관련 안내 문구
    pub snapshot_note: Option<String>,
}

/// 크기 문자열("0", "500K", "100M", "1.5G", "2GiB" 등)을 바이트 수로 파싱
pub fn parse_size(input: &str) -> Result<u64, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("크기 값이 비어 있습니다.".to_string());
    }

    // 숫자와 단위 접미사 분리
    let split_idx = s
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(s.len());
    let (num_part, unit_part) = s.split_at(split_idx);
    let value: f64 = num_part
        .parse()
        .map_err(|_| format!("유효하지 않은 크기 숫자입니다: '{input}'"))?;
    if !value.is_finite() || value < 0.0 {
        return Err(format!("크기는 0 이상이어야 합니다: '{input}'"));
    }

    let unit = unit_part.trim().to_ascii_uppercase();
    let multiplier: f64 = match unit.as_str() {
        "" | "B" => 1.0,
        "K" | "KB" => 1_000.0,
        "M" | "MB" => 1_000_000.0,
        "G" | "GB" => 1_000_000_000.0,
        "T" | "TB" => 1_000_000_000_000.0,
        "KI" | "KIB" => 1024.0,
        "MI" | "MIB" => 1024.0 * 1024.0,
        "GI" | "GIB" => 1024.0 * 1024.0 * 1024.0,
        "TI" | "TIB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return Err(format!("지원하지 않는 크기 단위입니다: '{unit_part}'")),
    };

    Ok((value * multiplier).round() as u64)
}

/// 바이트 값을 SI(1000) 또는 Binary(1024) 단위 문자열로 포맷
pub fn format_size(bytes: u64, binary: bool) -> String {
    let base: f64 = if binary { 1024.0 } else { 1000.0 };
    let units: &[&str] = if binary {
        &["B", "KiB", "MiB", "GiB", "TiB"]
    } else {
        &["B", "KB", "MB", "GB", "TB"]
    };

    let mut value = bytes as f64;
    let mut unit_idx = 0;
    while value >= base && unit_idx < units.len() - 1 {
        value /= base;
        unit_idx += 1;
    }

    if unit_idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", units[unit_idx])
    }
}

/// --plain 출력용 축약 용량 문자열 (예: "14.2G", "512K", "0B")
pub fn format_size_compact(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "K", "M", "G", "T"];
    let mut value = bytes as f64;
    let mut unit_idx = 0;
    while value >= 1000.0 && unit_idx < UNITS.len() - 1 {
        value /= 1000.0;
        unit_idx += 1;
    }
    if unit_idx == 0 {
        format!("{bytes}B")
    } else {
        format!("{value:.1}{}", UNITS[unit_idx])
    }
}

/// 논리 코어 수 기반 기본 워커 수 계산 (APFS vnode 락 경합 방지를 위해 4~8 범위)
pub fn default_worker_count() -> usize {
    let cores = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    cores.clamp(4, 8)
}

/// Unix Epoch 초를 YYYY-MM-DD 형식 문자열로 변환
pub fn format_epoch_date(epoch_secs: i64) -> String {
    if epoch_secs <= 0 {
        return "-".to_string();
    }
    // libc localtime_r을 사용해 시스템 로컬 타임존 기준으로 날짜 포맷
    let t = epoch_secs as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ptr = unsafe { libc::localtime_r(&t, &mut tm) };
    if ptr.is_null() {
        return "-".to_string();
    }
    format!(
        "{:04}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_si_and_binary_sizes() {
        assert_eq!(parse_size("0").unwrap(), 0);
        assert_eq!(parse_size("500K").unwrap(), 500_000);
        assert_eq!(parse_size("100M").unwrap(), 100_000_000);
        assert_eq!(parse_size("1.5GB").unwrap(), 1_500_000_000);
        assert_eq!(parse_size("2GiB").unwrap(), 2 * 1024 * 1024 * 1024);
        assert!(parse_size("abc").is_err());
        assert!(parse_size("10X").is_err());
    }

    #[test]
    fn formats_sizes_correctly() {
        assert_eq!(format_size(512, false), "512 B");
        assert_eq!(format_size(14_200_000_000, false), "14.2 GB");
        assert_eq!(format_size(1024 * 1024, true), "1.0 MiB");
        assert_eq!(format_size_compact(6_800_000_000), "6.8G");
    }

    #[test]
    fn leaf_mode_cycles_properly() {
        assert_eq!(LeafMode::Smart.next(), LeafMode::Bundle);
        assert_eq!(LeafMode::Bundle.next(), LeafMode::Strict);
        assert_eq!(LeafMode::Strict.next(), LeafMode::Smart);
    }
}
