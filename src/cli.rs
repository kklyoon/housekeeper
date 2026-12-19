use crate::model::{LeafMode, parse_size};
use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// macOS 대용량 리프 디렉토리 초고속 탐색 및 안전 삭제 도구
#[derive(Debug, Parser)]
#[command(name = "housekeeper", version, about)]
pub struct Cli {
    /// 실행할 서브커맨드 (생략 시 스캔 및 TUI/출력 모드 실행)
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
    /// stdio JSON-RPC 2.0 기반 MCP 서버 기동
    #[cfg(feature = "mcp")]
    Mcp {
        /// 영구 삭제 요청 허용 (기본 비활성화, 휴지통 이동만 허용)
        #[arg(long)]
        allow_permanent: bool,

        /// Protected(LOCK) 등급 경로 삭제 계획 허용 (기본 비활성화)
        #[arg(long)]
        allow_protected: bool,
    },
}
