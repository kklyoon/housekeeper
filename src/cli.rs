use crate::model::{LeafMode, parse_size};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

pub const DEFAULT_UNUSED_DAYS: u32 = 90;

/// macOS 대용량 리프 디렉토리 초고속 탐색 및 안전 삭제 도구
#[derive(Debug, Parser)]
#[command(name = "housekeeper", version, about)]
pub struct Cli {
    /// 실행할 서브커맨드 (인자 없이 실행하면 미사용 앱과 CLI 검색)
    #[command(subcommand)]
    pub command: Option<Command>,

    /// 스캔 시작 루트 경로
    #[arg(default_value = ".")]
    pub path: PathBuf,

    /// 리프 디렉토리 탐지 모드 (smart, bundle, strict)
    #[arg(long, value_enum)]
    pub mode: Option<LeafMode>,

    /// 결과에 포함할 최소 할당 용량 (예: 0, 500K, 100M, 1G)
    #[arg(long, value_parser = parse_size)]
    pub min_size: Option<u64>,

    /// 메모리에 유지하고 표시할 상위 결과 최대 개수
    #[arg(long)]
    pub top: Option<usize>,

    /// 추가 스캔 제외 경로 또는 이름 패턴 (반복 지정 가능)
    #[arg(long = "exclude")]
    pub excludes: Vec<String>,

    /// 병렬 워커 스레드 수 (기본값: 코어 수 기반 4~8)
    #[arg(long)]
    pub threads: Option<usize>,

    /// findBigDir.sh 호환 탭 구분 텍스트 출력 (용량\t경로)
    #[arg(long)]
    pub plain: bool,

    /// JSON 배열 형식 출력
    #[arg(long)]
    pub json: bool,

    /// 기본 삭제 동작을 휴지통 이동 대신 영구 삭제로 변경 (확인 모달 유지)
    #[arg(long)]
    pub permanent: bool,

    /// Protected(LOCK) 등급 경로의 선택 잠금 해제 (주의 필요)
    #[arg(long)]
    pub allow_protected: bool,

    /// 삭제 확인 시 실제 삭제 대신 수행 예정 항목만 기록
    #[arg(long)]
    pub dry_run: bool,

    /// 용량 단위를 Binary(1024, GiB) 기준으로 표시
    #[arg(long)]
    pub binary_units: bool,
}

/// 서브커맨드 정의
#[derive(Debug, Subcommand)]
pub enum Command {
    /// macOS 앱 검색 및 제거
    Apps {
        #[command(subcommand)]
        action: AppCommand,
    },
    /// stdio JSON-RPC 2.0 기반 MCP 서버 기동
    #[cfg(feature = "mcp")]
    Mcp {
        /// 삭제 도구 활성화 (기본은 읽기 전용)
        #[arg(long)]
        allow_delete: bool,

        /// 영구 삭제 요청 허용
        #[arg(long, requires = "allow_delete")]
        allow_permanent: bool,

        /// Protected(LOCK) 등급 경로 삭제 계획 허용 (기본 비활성화)
        #[arg(long, requires = "allow_delete")]
        allow_protected: bool,
    },
}

#[derive(Debug, Subcommand)]
pub enum AppCommand {
    /// 오랫동안 접근하지 않은 앱과 CLI 도구 검색
    Unused {
        /// 소속 파일의 마지막 접근 이후 최소 경과 일수
        #[arg(long, default_value_t = DEFAULT_UNUSED_DAYS, value_parser = clap::value_parser!(u32).range(1..=36500))]
        days: u32,
    },
    /// 앱 또는 CLI 도구와 관련 파일 제거
    Uninstall {
        path: PathBuf,

        /// 목록 확인 후 휴지통 이동 (기본은 목록만 표시)
        #[arg(long)]
        apply: bool,

        /// 보호된 앱 및 앱 데이터 경로 허용
        #[arg(long)]
        allow_protected: bool,

        /// 설치된 패키지의 범위 전체를 Homebrew 또는 npm으로 제거하도록 허용
        #[arg(long)]
        allow_package_manager: bool,

        /// 함께 휴지통으로 옮길 추가 파일 또는 디렉토리 (반복 가능)
        #[arg(long = "related")]
        related: Vec<PathBuf>,

        /// 기존 옵션 안내용. 추가 파일 정리에는 --related를 사용하세요.
        #[arg(long, hide = true)]
        zap: bool,
    },
}
