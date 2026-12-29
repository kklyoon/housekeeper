use clap::Parser;
use housekeeper::cli::{AppCommand, Cli, Command, DEFAULT_UNUSED_DAYS};
use housekeeper::config::AppConfig;
#[cfg(feature = "mcp")]
use housekeeper::model::McpServerConfig;
use housekeeper::model::{
    DeleteMethod, LeafMode, ScanOptions, default_worker_count, format_size_compact,
};
use housekeeper::scanner::scan_blocking;
use housekeeper::tui::run_tui;
use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut cli = Cli::parse();
    if cfg!(target_os = "macos") && std::env::args_os().len() == 1 {
        cli.command = Some(Command::Apps {
            action: AppCommand::Unused {
                days: DEFAULT_UNUSED_DAYS,
            },
        });
    }
    let app_cfg = AppConfig::load();

    if let Some(Command::Apps { action }) = cli.command {
        return match housekeeper::apps::run(action, app_cfg, cli.dry_run) {
            Ok(()) => ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("housekeeper apps: {err}");
                ExitCode::FAILURE
            }
        };
    }

    // MCP 서브커맨드 진입 (stdio JSON-RPC 2.0)
    #[cfg(feature = "mcp")]
    if let Some(Command::Mcp {
        allow_delete,
        allow_permanent,
        allow_protected,
    }) = cli.command
    {
        let server_cfg = McpServerConfig {
            allow_delete,
            allow_permanent,
            allow_protected,
        };
        if let Err(err) = housekeeper::mcp::run_stdio_server(server_cfg, app_cfg) {
            eprintln!("housekeeper-mcp: 서버 오류: {err}");
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    let mode = cli.mode.or(app_cfg.default_mode).unwrap_or(LeafMode::Smart);
    let min_allocated_bytes = cli.min_size.unwrap_or_else(|| app_cfg.resolved_min_size());
    let top_n_limit = cli.top.or(app_cfg.default_top).unwrap_or(200).max(1);
    let max_workers = cli
        .threads
        .map(|n| n.clamp(1, 16))
        .unwrap_or_else(default_worker_count);
    let binary_units = cli.binary_units || app_cfg.binary_units.unwrap_or(false);

    let mut excluded_patterns = app_cfg.excludes.clone();
    excluded_patterns.extend(cli.excludes);

    let options = ScanOptions {
        root_path: cli.path,
        mode,
        min_allocated_bytes,
        top_n_limit,
        max_workers,
        excluded_patterns,
        custom_safe_patterns: app_cfg.custom_safe_rules.clone(),
        custom_protected_patterns: app_cfg.custom_protected_rules.clone(),
    };

    if !options.root_path.exists() {
        eprintln!(
            "housekeeper: 경로가 존재하지 않습니다: {}",
            options.root_path.display()
        );
        return ExitCode::FAILURE;
    }

    // stdout이 TTY가 아니거나 --plain/--json 지정 시 비대화형 출력 모드 사용
    let is_tty = io::stdout().is_terminal();
    if cli.json {
        return print_json_mode(options);
    }
    if cli.plain || !is_tty {
        return print_plain_mode(options);
    }

    let default_delete_method = if cli.permanent {
        DeleteMethod::Permanent
    } else {
        DeleteMethod::Trash
    };

    if let Err(err) = run_tui(
        options,
        binary_units,
        default_delete_method,
        cli.allow_protected,
        cli.dry_run,
    ) {
        housekeeper::tui::restore_terminal();
        eprintln!("housekeeper: TUI 오류: {err}");
        return ExitCode::FAILURE;
    }

    ExitCode::SUCCESS
}

/// findBigDir.sh 호환 탭 구분 출력 (용량\t경로)
fn print_plain_mode(options: ScanOptions) -> ExitCode {
    let progress = scan_blocking(options);
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    for entry in progress.top_entries {
        if writeln!(
            handle,
            "{}\t{}",
            format_size_compact(entry.allocated_bytes),
            entry.path.display()
        )
        .is_err()
        {
            // 파이프(head 등) 조기 종료(BrokenPipe)는 정상 종료로 처리
            return ExitCode::SUCCESS;
        }
    }
    ExitCode::SUCCESS
}

/// 스크립트 후처리용 JSON 배열 출력
fn print_json_mode(options: ScanOptions) -> ExitCode {
    let progress = scan_blocking(options);
    let payload = serde_json::json!({
        "backend": progress.backend,
        "visited_dirs": progress.visited_dirs,
        "visited_files": progress.visited_files,
        "skipped_dirs": progress.skipped_dirs,
        "elapsed_ms": progress.elapsed.as_millis() as u64,
        "entries": progress.top_entries
    });
    match serde_json::to_string_pretty(&payload) {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(err) => {
            eprintln!("housekeeper: JSON 직렬화 실패: {err}");
            ExitCode::FAILURE
        }
    }
}
