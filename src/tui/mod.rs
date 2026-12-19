pub mod state;
pub mod view;

use crate::deleter::execute_delete;
use crate::inspector::inspect_top_entries;
use crate::model::{DeleteMethod, DeleteReport, ScanOptions};
use crate::rules::RuleEngine;
use crate::scanner::{ScanHandle, scan_streaming};
use crossbeam_channel::{Receiver, unbounded};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use state::{InputMode, RiskFilter, TuiState};
use std::io;
use std::path::PathBuf;
use std::process::Command;
use std::thread;
use std::time::Duration;

/// 종료/패닉 시 터미널 raw mode 및 대체 화면을 무조건 복구하는 RAII 가드
struct TerminalGuard;

impl TerminalGuard {
    fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        execute!(io::stdout(), EnterAlternateScreen)?;
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        restore_terminal();
    }
}

/// 터미널 원상 복구 유틸리티 (패닉 훅 및 Drop에서 공용)
pub fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
}

/// 인터랙티브 TUI 메인 루프 실행
#[allow(clippy::too_many_arguments)]
pub fn run_tui(
    base_options: ScanOptions,
    binary_units: bool,
    default_delete_method: DeleteMethod,
    allow_protected: bool,
    dry_run: bool,
) -> io::Result<()> {
    // 패닉 발생 시에도 터미널 상태가 깨지지 않도록 훅 설치
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        default_hook(info);
    }));

    let _guard = TerminalGuard::enter()?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;

    let rules = RuleEngine::new(
        base_options.excluded_patterns.clone(),
        base_options.custom_safe_patterns.clone(),
        base_options.custom_protected_patterns.clone(),
    );

    let mut state = TuiState::new(
        base_options.root_path.clone(),
        base_options.mode,
        base_options.min_allocated_bytes,
        binary_units,
        default_delete_method,
        allow_protected,
        dry_run,
    );

    let mut scan_handle = start_scan(&base_options, &mut state);
    let (delete_tx, delete_rx): (
        crossbeam_channel::Sender<DeleteReport>,
        Receiver<DeleteReport>,
    ) = unbounded();

    while !state.should_quit {
        // 스캔 진행률 채널 드레인 (최신 스냅샷만 유지하여 렌더링 부하 최소화)
        let mut latest_progress = None;
        while let Ok(progress) = scan_handle.rx.try_recv() {
            latest_progress = Some(progress);
        }
        if let Some(progress) = latest_progress {
            state.apply_progress(progress);
        }

        // 백그라운드 삭제 완료 수신
        while let Ok(report) = delete_rx.try_recv() {
            state.apply_delete_report(report);
        }

        // 인스펙터가 켜져 있고 선택 행이 바뀌면 지연 로딩
        refresh_inspector_if_needed(&mut state);

        terminal.draw(|frame| view::render(frame, &mut state))?;

        // 약 30 Hz 폴링으로 입력 응답성과 CPU 효율 균형 유지
        if event::poll(Duration::from_millis(33))?
            && let Event::Key(key) = event::read()?
        {
            if key.kind != KeyEventKind::Press {
                continue;
            }
            handle_key_event(
                key,
                &mut state,
                &base_options,
                &mut scan_handle,
                &rules,
                &delete_tx,
            );
        }
    }

    scan_handle.cancel();
    Ok(())
}

fn start_scan(base_options: &ScanOptions, state: &mut TuiState) -> ScanHandle {
    let mut opts = base_options.clone();
    opts.mode = state.mode;
    state.is_scanning = true;
    state.inspector_target = None;
    state.inspector_entries.clear();
    scan_streaming(opts)
}

fn refresh_inspector_if_needed(state: &mut TuiState) {
    if !state.show_inspector {
        return;
    }
    let current_path = state.current_entry().map(|e| e.path.clone());
    if current_path == state.inspector_target {
        return;
    }
    state.inspector_target = current_path.clone();
    state.inspector_entries.clear();
    state.inspector_error = None;
    if let Some(path) = current_path {
        match inspect_top_entries(&path, 8) {
            Ok(items) => state.inspector_entries = items,
            Err(err) => state.inspector_error = Some(err.to_string()),
        }
    }
}

fn handle_key_event(
    key: KeyEvent,
    state: &mut TuiState,
    base_options: &ScanOptions,
    scan_handle: &mut ScanHandle,
    rules: &RuleEngine,
    delete_tx: &crossbeam_channel::Sender<DeleteReport>,
) {
    // Ctrl+C는 어느 모드에서나 즉시 안전 종료
    if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
        state.should_quit = true;
        return;
    }

    match state.input_mode {
        InputMode::ConfirmDelete(method) => match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                let targets: Vec<PathBuf> = state
                    .selected_entries()
                    .into_iter()
                    .map(|e| e.path.clone())
                    .collect();
                state.input_mode = InputMode::Normal;
                if targets.is_empty() {
                    return;
                }
                state.is_deleting = true;
                state.status_message = Some(format!("{} 실행 중...", targets.len()));
                let tx = delete_tx.clone();
                let rules_clone = rules.clone();
                let allow_protected = state.allow_protected;
                let scan_root = state.root_path.clone();
                let dry_run = state.dry_run;
                thread::spawn(move || {
                    let report = execute_delete(
                        &targets,
                        method,
                        &rules_clone,
                        allow_protected,
                        Some(&scan_root),
                        dry_run,
                    );
                    let _ = tx.send(report);
                });
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                state.input_mode = InputMode::Normal;
                state.status_message = Some("삭제를 취소했습니다.".to_string());
            }
            _ => {}
        },
        InputMode::Help => match key.code {
            KeyCode::Char('?')
            | KeyCode::Char('h')
            | KeyCode::Char('q')
            | KeyCode::Esc
            | KeyCode::Enter => {
                state.input_mode = InputMode::Normal;
            }
            _ => {}
        },
        InputMode::Search => match key.code {
            KeyCode::Esc => {
                state.search_query.clear();
                state.rebuild_filter();
                state.input_mode = InputMode::Normal;
            }
            KeyCode::Enter => {
                state.input_mode = InputMode::Normal;
            }
            KeyCode::Backspace => {
                state.search_query.pop();
                state.rebuild_filter();
            }
            KeyCode::Char(ch) => {
                state.search_query.push(ch);
                state.rebuild_filter();
            }
            _ => {}
        },
        InputMode::Normal => match key.code {
            KeyCode::Char('q') | KeyCode::Esc => state.should_quit = true,
            KeyCode::Down | KeyCode::Char('j') => state.move_cursor(1),
            KeyCode::Up | KeyCode::Char('k') => state.move_cursor(-1),
            KeyCode::PageDown => state.move_cursor(15),
            KeyCode::PageUp => state.move_cursor(-15),
            KeyCode::Char('g') | KeyCode::Home => state.jump_top(),
            KeyCode::Char('G') | KeyCode::End => state.jump_bottom(),
            KeyCode::Char(' ') => state.toggle_current_selection(),
            KeyCode::Char('a') => state.select_all_safe(),
            KeyCode::Char('u') => state.clear_selection(),
            KeyCode::Char('/') => state.input_mode = InputMode::Search,
            KeyCode::Char('1') => {
                state.risk_filter = RiskFilter::All;
                state.rebuild_filter();
            }
            KeyCode::Char('2') => {
                state.risk_filter = RiskFilter::Safe;
                state.rebuild_filter();
            }
            KeyCode::Char('3') => {
                state.risk_filter = RiskFilter::Caution;
                state.rebuild_filter();
            }
            KeyCode::Char('4') => {
                state.risk_filter = RiskFilter::Protected;
                state.rebuild_filter();
            }
            KeyCode::Char('m') => {
                scan_handle.cancel();
                state.mode = state.mode.next();
                state.selected_paths.clear();
                state.status_message =
                    Some(format!("모드 전환: {} (재스캔 중)", state.mode.as_str()));
                *scan_handle = start_scan(base_options, state);
            }
            KeyCode::Char('r') => {
                scan_handle.cancel();
                state.status_message = Some("재스캔을 시작했습니다.".to_string());
                *scan_handle = start_scan(base_options, state);
            }
            KeyCode::Char('i') | KeyCode::Enter => {
                state.show_inspector = !state.show_inspector;
                state.inspector_target = None;
            }
            KeyCode::Char('o') => {
                if let Some(entry) = state.current_entry() {
                    let _ = Command::new("open").arg("-R").arg(&entry.path).spawn();
                    state.status_message = Some("Finder에서 열었습니다.".to_string());
                }
            }
            KeyCode::Char('?') | KeyCode::Char('h') => {
                state.input_mode = InputMode::Help;
            }
            KeyCode::Char('d') => {
                let (count, _) = state.selection_summary();
                if count == 0 {
                    state.status_message =
                        Some("먼저 Space 키로 삭제할 항목을 선택하세요.".to_string());
                } else {
                    state.input_mode = InputMode::ConfirmDelete(state.default_delete_method);
                }
            }
            KeyCode::Char('D') => {
                let (count, _) = state.selection_summary();
                if count == 0 {
                    state.status_message =
                        Some("먼저 Space 키로 삭제할 항목을 선택하세요.".to_string());
                } else {
                    state.input_mode = InputMode::ConfirmDelete(DeleteMethod::Permanent);
                }
            }
            _ => {}
        },
    }
}
