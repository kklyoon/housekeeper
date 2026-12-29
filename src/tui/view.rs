use super::state::{InputMode, RiskFilter, TuiState};
use crate::model::{DeleteMethod, RiskLevel, format_epoch_date, format_size};
use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Cell, Clear, Paragraph, Row, Table, Wrap};

/// 전체 TUI 프레임 렌더링
pub fn render(frame: &mut Frame, state: &mut TuiState) {
    let area = frame.area();
    let inspector_height = if state.show_inspector { 8 } else { 0 };
    // 한글 전각 폭을 고려해 터미널 너비별로 푸터(테두리 2행 + 상태 1행 + 키맵핑 줄바꿈) 높이를 넉넉히 확보
    let footer_height = if state.input_mode == InputMode::Search {
        4
    } else if area.width < 95 {
        7
    } else if area.width < 120 {
        6
    } else {
        5
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(4),
            Constraint::Min(5),
            Constraint::Length(inspector_height),
            Constraint::Length(footer_height),
        ])
        .split(area);

    render_header(frame, chunks[0], state);
    render_table(frame, chunks[1], state);
    if state.show_inspector {
        render_inspector(frame, chunks[2], state);
    }
    render_footer(frame, chunks[3], state);

    match state.input_mode {
        InputMode::Help => render_help_modal(frame, area),
        InputMode::ConfirmDelete(method) => render_confirm_modal(frame, area, state, method),
        InputMode::Normal | InputMode::Search => {}
    }
}

/// 상단 헤더 (경로, 모드, 스캔 통계, 위험도 필터 탭, 검색 입력)
fn render_header(frame: &mut Frame, area: Rect, state: &TuiState) {
    let (all_c, safe_c, warn_c, lock_c) = state.risk_counts();
    let scan_state = if state.is_deleting {
        "삭제 중"
    } else if state.is_scanning {
        "스캔 중"
    } else {
        "완료"
    };

    let line1 = Line::from(vec![
        Span::styled(
            " housekeeper ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(
            "  path: {}  mode: {}  min: {}  [{scan_state}] {:.2}s | {} dirs | {} files | skip: {} ({})",
            state.display_path(&state.root_path),
            state.mode.as_str(),
            format_size(state.min_size_bytes, state.binary_units),
            state.elapsed.as_secs_f64(),
            state.visited_dirs,
            state.visited_files,
            state.skipped_dirs,
            state.backend,
        )),
    ]);

    let tab_style = |active: bool, color: Color| {
        if active {
            Style::default()
                .fg(Color::Black)
                .bg(color)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(color)
        }
    };

    let search_style = if state.input_mode == InputMode::Search {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(Color::Gray)
    };

    let line2 = Line::from(vec![
        Span::raw(" filter: "),
        Span::styled(
            format!(" [1:ALL {all_c}] "),
            tab_style(state.risk_filter == RiskFilter::All, Color::White),
        ),
        Span::raw(" "),
        Span::styled(
            format!(" [2:SAFE {safe_c}] "),
            tab_style(state.risk_filter == RiskFilter::Safe, Color::Green),
        ),
        Span::raw(" "),
        Span::styled(
            format!(" [3:WARN {warn_c}] "),
            tab_style(state.risk_filter == RiskFilter::Caution, Color::Yellow),
        ),
        Span::raw(" "),
        Span::styled(
            format!(" [4:LOCK {lock_c}] "),
            tab_style(state.risk_filter == RiskFilter::Protected, Color::Red),
        ),
        Span::raw("   "),
        Span::styled(format!("search(/): {}", state.search_query), search_style),
    ]);

    let block = Block::default().borders(Borders::ALL).title("상태");
    let header = Paragraph::new(vec![line1, line2]).block(block);
    frame.render_widget(header, area);
}

/// 메인 리프 디렉토리 테이블 (가상화 스크롤)
fn render_table(frame: &mut Frame, area: Rect, state: &mut TuiState) {
    let max_bytes = state
        .all_entries
        .first()
        .map(|e| e.allocated_bytes)
        .unwrap_or(1)
        .max(1);

    let header = Row::new(vec![
        Cell::from("SEL"),
        Cell::from("RISK"),
        Cell::from("SIZE"),
        Cell::from("BAR"),
        Cell::from("FILES"),
        Cell::from("MODIFIED"),
        Cell::from("PATH"),
    ])
    .style(
        Style::default()
            .fg(Color::Cyan)
            .add_modifier(Modifier::BOLD),
    )
    .height(1);

    let rows: Vec<Row> = state
        .filtered_indices
        .iter()
        .map(|&idx| {
            let entry = &state.all_entries[idx];
            let is_selected = state.selected_paths.contains(&entry.path);
            let is_locked = entry.risk_level == RiskLevel::Protected && !state.allow_protected;

            let sel_cell = if is_locked {
                Cell::from("[-]").style(Style::default().fg(Color::DarkGray))
            } else if is_selected {
                Cell::from("[x]").style(
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                )
            } else {
                Cell::from("[ ]")
            };

            let risk_color = match entry.risk_level {
                RiskLevel::Safe => Color::Green,
                RiskLevel::Caution => Color::Yellow,
                RiskLevel::Protected => Color::Red,
            };
            let risk_cell = Cell::from(entry.risk_level.label())
                .style(Style::default().fg(risk_color).add_modifier(Modifier::BOLD));

            let size_text = format_size(entry.allocated_bytes, state.binary_units);
            let bar = size_bar(entry.allocated_bytes, max_bytes, 8);
            let files_text = format_count(entry.file_count);
            let modified = format_epoch_date(entry.modified_epoch_secs);
            let path_display = state.display_path(&entry.path);

            Row::new(vec![
                sel_cell,
                risk_cell,
                Cell::from(size_text),
                Cell::from(bar).style(Style::default().fg(risk_color)),
                Cell::from(files_text),
                Cell::from(modified),
                Cell::from(path_display),
            ])
        })
        .collect();

    let table = Table::new(
        rows,
        [
            Constraint::Length(4),
            Constraint::Length(5),
            Constraint::Length(11),
            Constraint::Length(9),
            Constraint::Length(8),
            Constraint::Length(11),
            Constraint::Min(20),
        ],
    )
    .header(header)
    .block(
        Block::default()
            .borders(Borders::ALL)
            .title(format!("리프 디렉토리 ({}건)", state.filtered_indices.len())),
    )
    .row_highlight_style(
        Style::default()
            .bg(Color::DarkGray)
            .add_modifier(Modifier::BOLD),
    )
    .highlight_symbol(">");

    frame.render_stateful_widget(table, area, &mut state.table_state);
}

/// 선택 항목 내부 상위 파일 인스펙터 패널
fn render_inspector(frame: &mut Frame, area: Rect, state: &TuiState) {
    let title = match state.current_entry() {
        Some(entry) => {
            let reason = entry
                .rule_reason
                .as_deref()
                .map(|r| format!(" · {r}"))
                .unwrap_or_default();
            format!("내부 상위 항목 (i:닫기) — {}{reason}", state.display_path(&entry.path))
        }
        None => "내부 상위 항목 (i:닫기)".to_string(),
    };

    let lines: Vec<Line> = if let Some(err) = &state.inspector_error {
        vec![Line::from(Span::styled(
            format!(" 조회 실패: {err}"),
            Style::default().fg(Color::Red),
        ))]
    } else if state.inspector_entries.is_empty() {
        vec![Line::from(" 항목 없음 또는 로딩 중")]
    } else {
        state
            .inspector_entries
            .iter()
            .take(6)
            .enumerate()
            .map(|(i, item)| {
                let kind = if item.is_dir { "/" } else { "" };
                Line::from(format!(
                    " {}. {:>10}  {}{kind}",
                    i + 1,
                    format_size(item.allocated_bytes, state.binary_units),
                    item.name
                ))
            })
            .collect()
    };

    let block = Block::default().borders(Borders::ALL).title(title);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

/// 하단 고정 액션 및 키맵핑 설명 바
fn render_footer(frame: &mut Frame, area: Rect, state: &TuiState) {
    let (sel_count, sel_bytes) = state.selection_summary();
    let line1 = if let Some(msg) = &state.status_message {
        Line::from(Span::styled(
            format!(" {msg}"),
            Style::default().fg(Color::Yellow),
        ))
    } else {
        Line::from(format!(
            " 선택: {sel_count}개 (예상 확보: {})",
            format_size(sel_bytes, state.binary_units)
        ))
    };

    let key_span = |label: &'static str, color: Color| {
        Span::styled(
            label,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        )
    };
    let desc_span = |desc: &'static str| Span::styled(desc, Style::default().fg(Color::Gray));

    let mut lines = vec![line1];
    if state.input_mode == InputMode::Search {
        lines.push(Line::from(vec![
            Span::raw(" "),
            key_span("[문자]", Color::Cyan),
            desc_span(" 필터 입력  "),
            key_span("[Backspace]", Color::Cyan),
            desc_span(" 삭제  "),
            key_span("[Enter]", Color::Cyan),
            desc_span(" 필터 유지  "),
            key_span("[Esc]", Color::Cyan),
            desc_span(" 검색 초기화"),
        ]));
    } else {
        lines.push(Line::from(vec![
            Span::raw(" "),
            key_span("[↑↓/jk]", Color::Cyan),
            desc_span(" 이동  "),
            key_span("[PgUp/Dn]", Color::Cyan),
            desc_span(" 페이지  "),
            key_span("[g/G]", Color::Cyan),
            desc_span(" 처음/끝  "),
            key_span("[Space]", Color::Cyan),
            desc_span(" 선택  "),
            key_span("[a]", Color::Cyan),
            desc_span(" SAFE전체  "),
            key_span("[u]", Color::Cyan),
            desc_span(" 해제  "),
            key_span("[1-4]", Color::Cyan),
            desc_span(" 필터"),
        ]));
        lines.push(Line::from(vec![
            Span::raw(" "),
            key_span("[/]", Color::Cyan),
            desc_span(" 검색  "),
            key_span("[m]", Color::Cyan),
            desc_span(" 모드전환  "),
            key_span("[i/Enter]", Color::Cyan),
            desc_span(" 내부파일  "),
            key_span("[o]", Color::Cyan),
            desc_span(" Finder  "),
            key_span("[d]", Color::Yellow),
            desc_span(" 휴지통  "),
            key_span("[D]", Color::Red),
            desc_span(" 영구삭제  "),
            key_span("[r]", Color::Cyan),
            desc_span(" 재스캔  "),
            key_span("[?]", Color::Cyan),
            desc_span(" 도움말  "),
            key_span("[q]", Color::Cyan),
            desc_span(" 종료"),
        ]));
    }

    let block = Block::default()
        .borders(Borders::ALL)
        .title("선택 및 키맵핑 (? : 전체 도움말)");
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        area,
    );
}

/// 전체 키맵핑 도움말 팝업 모달 (? / h 키)
fn render_help_modal(frame: &mut Frame, area: Rect) {
    let modal_area = centered_rect(72, 74, area);
    frame.render_widget(Clear, modal_area);

    let key = |k: &'static str, color: Color| {
        Span::styled(
            format!("{k:<16}"),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        )
    };
    let section = |title: &'static str| {
        Line::from(Span::styled(
            title,
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ))
    };

    let lines = vec![
        section(" 이동"),
        Line::from(vec![Span::raw("  "), key("↑ / ↓, j / k", Color::White), Span::raw("목록 커서 1행 이동")]),
        Line::from(vec![Span::raw("  "), key("PgUp / PgDn", Color::White), Span::raw("목록 커서 15행 이동")]),
        Line::from(vec![Span::raw("  "), key("g / Home, G/End", Color::White), Span::raw("최상단 / 최하단 이동")]),
        Line::from(""),
        section(" 선택 및 필터"),
        Line::from(vec![Span::raw("  "), key("Space", Color::Green), Span::raw("현재 행 삭제 선택 토글 (LOCK 기본 차단)")]),
        Line::from(vec![Span::raw("  "), key("a / u", Color::Green), Span::raw("필터 결과 SAFE 전체 선택 / 전체 해제")]),
        Line::from(vec![Span::raw("  "), key("1 / 2 / 3 / 4", Color::White), Span::raw("위험도 필터 (ALL / SAFE / WARN / LOCK)")]),
        Line::from(vec![Span::raw("  "), key("/", Color::White), Span::raw("실시간 경로 검색 (Enter 유지, Esc 초기화)")]),
        Line::from(""),
        section(" 조회 및 모드"),
        Line::from(vec![Span::raw("  "), key("i / Enter", Color::White), Span::raw("선택 항목 내부 상위 파일 인스펙터 토글")]),
        Line::from(vec![Span::raw("  "), key("o", Color::White), Span::raw("현재 항목을 Finder에서 보기 (open -R)")]),
        Line::from(vec![Span::raw("  "), key("m", Color::White), Span::raw("탐지 모드 전환 (smart -> bundle -> strict)")]),
        Line::from(vec![Span::raw("  "), key("r", Color::White), Span::raw("현재 경로 재스캔")]),
        Line::from(""),
        section(" 삭제 및 종료"),
        Line::from(vec![Span::raw("  "), key("d", Color::Yellow), Span::raw("휴지통 이동 확인 모달 (기본 안전 삭제)")]),
        Line::from(vec![Span::raw("  "), key("D", Color::Red), Span::raw("영구 삭제 확인 모달 (복구 불가)")]),
        Line::from(vec![Span::raw("  "), key("? / h", Color::White), Span::raw("키맵핑 도움말 팝업 열기/닫기")]),
        Line::from(vec![Span::raw("  "), key("q / Esc / Ctrl+C", Color::White), Span::raw("터미널 상태 복구 후 종료")]),
        Line::from(""),
        Line::from(Span::styled(
            " [Esc / Enter / ? / h / q] 닫기",
            Style::default().fg(Color::DarkGray),
        )),
    ];

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" 전체 키맵핑 도움말 ");
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        modal_area,
    );
}

/// 삭제 확인 오버레이 모달
fn render_confirm_modal(frame: &mut Frame, area: Rect, state: &TuiState, method: DeleteMethod) {
    let Some(preview) = &state.delete_preview else {
        return;
    };
    let modal_area = centered_rect(76, 60, area);
    frame.render_widget(Clear, modal_area);

    let targets = &preview.validation.approved_targets;
    let rejected = &preview.validation.rejected;
    let total_bytes = targets
        .iter()
        .filter_map(|target| preview.sizes.get(&target.path))
        .copied()
        .fold(0u64, u64::saturating_add);
    let (title, method_desc, accent) = match method {
        DeleteMethod::Trash => (
            " 삭제 확인 (휴지통 이동) ",
            "macOS 휴지통으로 이동합니다 (복구 가능).",
            Color::Yellow,
        ),
        DeleteMethod::Permanent => (
            " 삭제 확인 (영구 삭제 - 복구 불가) ",
            "영구 삭제됩니다. 복구할 수 없습니다.",
            Color::Red,
        ),
    };

    let mut lines = vec![
        Line::from(vec![
            Span::styled("대상 개수: ", Style::default().add_modifier(Modifier::BOLD)),
            Span::raw(format!(
                "{}개 / 차단 {}개    예상 확보 용량: {}",
                targets.len(),
                rejected.len(),
                format_size(total_bytes, state.binary_units)
            )),
        ]),
        Line::from(Span::styled(
            format!(
                "방식: {method_desc}{}",
                if state.dry_run { " [dry-run]" } else { "" }
            ),
            Style::default().fg(accent).add_modifier(Modifier::BOLD),
        )),
        Line::from(""),
    ];

    let paths = targets
        .iter()
        .map(|target| {
            let size = preview.sizes.get(&target.path).map_or_else(
                || "미확인".to_string(),
                |bytes| format_size(*bytes, state.binary_units),
            );
            Line::from(format!(" - {size:>10}  {:?}", target.path))
        })
        .chain(
            rejected
                .iter()
                .map(|item| Line::from(format!(" - [차단] {:?} ({:?})", item.path, item.reason))),
        );
    lines.extend(paths.take(12));
    let hidden = (targets.len() + rejected.len()).saturating_sub(12);
    if hidden > 0 {
        lines.push(Line::from(format!(" ... 외 {hidden}건")));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(vec![
        Span::styled(
            "실행하시겠습니까?  ",
            Style::default().add_modifier(Modifier::BOLD),
        ),
        Span::styled("[y / Enter] 확인", Style::default().fg(Color::Green)),
        Span::raw("    "),
        Span::styled("[n / Esc] 취소", Style::default().fg(Color::Red)),
    ]));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(accent))
        .title(title);
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .wrap(Wrap { trim: false }),
        modal_area,
    );
}

/// 화면 중앙 팝업 영역 계산
fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage((100 - percent_y) / 2),
            Constraint::Percentage(percent_y),
            Constraint::Percentage((100 - percent_y) / 2),
        ])
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Percentage((100 - percent_x) / 2),
            Constraint::Percentage(percent_x),
            Constraint::Percentage((100 - percent_x) / 2),
        ])
        .split(popup_layout[1])[1]
}

/// 비중 시각화 막대 생성
fn size_bar(value: u64, max: u64, width: usize) -> String {
    let filled = ((value as f64 / max as f64) * width as f64)
        .round()
        .clamp(0.0, width as f64) as usize;
    let empty = width.saturating_sub(filled);
    format!("{}{}", "█".repeat(filled), "░".repeat(empty))
}

/// 천 단위 쉼표 포함 정수 포맷
fn format_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::LeafMode;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use std::path::PathBuf;

    fn render_to_string(width: u16, height: u16, mode: InputMode) -> String {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut state = TuiState::new(
            PathBuf::from("/tmp/sample"),
            LeafMode::Smart,
            0,
            false,
            DeleteMethod::Trash,
            false,
            false,
        );
        state.input_mode = mode;
        terminal.draw(|frame| render(frame, &mut state)).unwrap();
        let buf = terminal.backend().buffer();
        let mut out = String::new();
        for y in 0..height {
            let mut x = 0;
            while x < width {
                let sym = buf[(x, y)].symbol();
                out.push_str(sym);
                // 전각(한글/CJK) 문자가 차지하는 뒤쪽 패딩 셀 1칸을 건너뜀
                let is_wide = sym.chars().any(|c| {
                    matches!(c, '\u{1100}'..='\u{11FF}' | '\u{2E80}'..='\u{A4CF}' | '\u{AC00}'..='\u{D7A3}' | '\u{F900}'..='\u{FAFF}' | '\u{FF00}'..='\u{FF60}')
                });
                x += if is_wide { 2 } else { 1 };
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn footer_keymap_is_visible_at_standard_and_narrow_widths() {
        for (w, h) in [(120, 30), (80, 24)] {
            let screen = render_to_string(w, h, InputMode::Normal);
            for expected in ["Space", "선택", "휴지통", "영구삭제", "모드전환", "내부파일", "도움말"]
            {
                assert!(
                    screen.contains(expected),
                    "{w}x{h} 화면에 키맵핑 '{expected}'가 표시되어야 합니다:\n{screen}"
                );
            }
        }
    }

    #[test]
    fn help_modal_displays_full_keymap_descriptions() {
        let screen = render_to_string(100, 30, InputMode::Help);
        assert!(screen.contains("전체 키맵핑 도움말"));
        assert!(screen.contains("최상단 / 최하단 이동"));
        assert!(screen.contains("영구 삭제 확인 모달"));
    }
}
