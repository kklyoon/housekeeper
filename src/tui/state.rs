use crate::deleter::{ValidationResult, validate_targets};
use crate::model::{
    DeleteMethod, DeleteReport, InspectedEntry, LeafEntry, LeafMode, RiskLevel, ScanProgress,
    format_size,
};
use crate::rules::RuleEngine;
use ratatui::widgets::TableState;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

/// 위험도 필터 탭
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RiskFilter {
    All,
    Safe,
    Caution,
    Protected,
}

impl RiskFilter {
    pub fn matches(self, level: RiskLevel) -> bool {
        match self {
            Self::All => true,
            Self::Safe => level == RiskLevel::Safe,
            Self::Caution => level == RiskLevel::Caution,
            Self::Protected => level == RiskLevel::Protected,
        }
    }
}

/// TUI 현재 입력 모드
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    Search,
    Help,
    ConfirmDelete(DeleteMethod),
}

pub(super) struct DeletePreview {
    pub(super) validation: ValidationResult,
    pub(super) sizes: HashMap<PathBuf, u64>,
}

/// TUI 전체 화면 상태
pub struct TuiState {
    pub root_path: PathBuf,
    pub mode: LeafMode,
    pub min_size_bytes: u64,
    pub binary_units: bool,
    pub default_delete_method: DeleteMethod,
    pub allow_protected: bool,
    pub dry_run: bool,

    pub visited_dirs: u64,
    pub visited_files: u64,
    pub skipped_dirs: u64,
    pub elapsed: Duration,
    pub is_scanning: bool,
    pub is_deleting: bool,
    pub backend: &'static str,

    pub all_entries: Vec<LeafEntry>,
    pub filtered_indices: Vec<usize>,
    pub selected_paths: HashSet<PathBuf>,
    pub table_state: TableState,

    pub risk_filter: RiskFilter,
    pub search_query: String,
    pub input_mode: InputMode,
    pub(super) delete_preview: Option<DeletePreview>,

    pub show_inspector: bool,
    pub inspector_target: Option<PathBuf>,
    pub inspector_entries: Vec<InspectedEntry>,
    pub inspector_error: Option<String>,

    pub status_message: Option<String>,
    pub should_quit: bool,
}

impl TuiState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        root_path: PathBuf,
        mode: LeafMode,
        min_size_bytes: u64,
        binary_units: bool,
        default_delete_method: DeleteMethod,
        allow_protected: bool,
        dry_run: bool,
    ) -> Self {
        Self {
            root_path,
            mode,
            min_size_bytes,
            binary_units,
            default_delete_method,
            allow_protected,
            dry_run,
            visited_dirs: 0,
            visited_files: 0,
            skipped_dirs: 0,
            elapsed: Duration::ZERO,
            is_scanning: true,
            is_deleting: false,
            backend: "getattrlistbulk",
            all_entries: Vec::new(),
            filtered_indices: Vec::new(),
            selected_paths: HashSet::new(),
            table_state: TableState::default(),
            risk_filter: RiskFilter::All,
            search_query: String::new(),
            input_mode: InputMode::Normal,
            delete_preview: None,
            show_inspector: false,
            inspector_target: None,
            inspector_entries: Vec::new(),
            inspector_error: None,
            status_message: None,
            should_quit: false,
        }
    }

    /// 스캔 진행률 스냅샷 반영 및 현재 커서 위치 최대한 유지
    pub fn apply_progress(&mut self, progress: ScanProgress) {
        let prev_selected_path = self.current_entry().map(|e| e.path.clone());
        self.visited_dirs = progress.visited_dirs;
        self.visited_files = progress.visited_files;
        self.skipped_dirs = progress.skipped_dirs;
        self.elapsed = progress.elapsed;
        self.is_scanning = !progress.is_finished;
        self.backend = progress.backend;
        self.all_entries = progress.top_entries;
        self.rebuild_filter();

        if let Some(prev_path) = prev_selected_path
            && let Some(pos) = self
                .filtered_indices
                .iter()
                .position(|&idx| self.all_entries[idx].path == prev_path)
        {
            self.table_state.select(Some(pos));
        }
    }

    /// 위험도 및 검색어 필터 재계산
    pub fn rebuild_filter(&mut self) {
        let query = self.search_query.to_ascii_lowercase();
        self.filtered_indices = self
            .all_entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                self.risk_filter.matches(entry.risk_level)
                    && (query.is_empty()
                        || entry.path.to_string_lossy().to_ascii_lowercase().contains(&query))
            })
            .map(|(i, _)| i)
            .collect();

        if self.filtered_indices.is_empty() {
            self.table_state.select(None);
        } else {
            let max_idx = self.filtered_indices.len() - 1;
            let next_idx = self.table_state.selected().unwrap_or(0).min(max_idx);
            self.table_state.select(Some(next_idx));
        }
    }

    /// 현재 커서가 가리키는 항목 반환
    pub fn current_entry(&self) -> Option<&LeafEntry> {
        let row = self.table_state.selected()?;
        let idx = *self.filtered_indices.get(row)?;
        self.all_entries.get(idx)
    }

    /// 위험도별 개수 집계 (all, safe, caution, protected)
    pub fn risk_counts(&self) -> (usize, usize, usize, usize) {
        let mut safe = 0;
        let mut caution = 0;
        let mut protected = 0;
        for e in &self.all_entries {
            match e.risk_level {
                RiskLevel::Safe => safe += 1,
                RiskLevel::Caution => caution += 1,
                RiskLevel::Protected => protected += 1,
            }
        }
        (self.all_entries.len(), safe, caution, protected)
    }

    /// 선택된 항목 개수 및 예상 확보 용량 합계
    pub fn selection_summary(&self) -> (usize, u64) {
        let mut count = 0usize;
        let mut total = 0u64;
        for entry in &self.all_entries {
            if self.selected_paths.contains(&entry.path) {
                count += 1;
                total = total.saturating_add(entry.allocated_bytes);
            }
        }
        (count, total)
    }

    /// 선택된 항목 목록 반환
    pub fn selected_entries(&self) -> Vec<&LeafEntry> {
        self.all_entries
            .iter()
            .filter(|e| self.selected_paths.contains(&e.path))
            .collect()
    }

    pub(super) fn prepare_delete(&mut self, method: DeleteMethod, rules: &RuleEngine) {
        if self.is_deleting {
            self.status_message = Some("이전 삭제 작업이 진행 중입니다.".to_string());
            return;
        }
        let entries = self.selected_entries();
        if entries.is_empty() {
            self.status_message = Some("먼저 Space 키로 삭제할 항목을 선택하세요.".to_string());
            return;
        }

        let paths: Vec<_> = entries.iter().map(|entry| entry.path.clone()).collect();
        let validation =
            validate_targets(&paths, rules, self.allow_protected, Some(&self.root_path));
        let sizes = entries
            .into_iter()
            .map(|entry| (entry.path.clone(), entry.allocated_bytes))
            .collect();
        self.delete_preview = Some(DeletePreview { validation, sizes });
        self.input_mode = InputMode::ConfirmDelete(method);
    }

    /// 커서 이동
    pub fn move_cursor(&mut self, delta: isize) {
        if self.filtered_indices.is_empty() {
            return;
        }
        let len = self.filtered_indices.len() as isize;
        let cur = self.table_state.selected().unwrap_or(0) as isize;
        let next = (cur + delta).clamp(0, len - 1) as usize;
        self.table_state.select(Some(next));
    }

    pub fn jump_top(&mut self) {
        if !self.filtered_indices.is_empty() {
            self.table_state.select(Some(0));
        }
    }

    pub fn jump_bottom(&mut self) {
        if !self.filtered_indices.is_empty() {
            self.table_state.select(Some(self.filtered_indices.len() - 1));
        }
    }

    /// Space 키로 현재 행 삭제 선택 토글
    pub fn toggle_current_selection(&mut self) {
        let Some(entry) = self.current_entry().cloned() else {
            return;
        };
        if entry.risk_level == RiskLevel::Protected && !self.allow_protected {
            self.status_message = Some(
                "LOCK 보호 경로는 기본 선택할 수 없습니다 (--allow-protected 필요).".to_string(),
            );
            return;
        }
        if !self.selected_paths.remove(&entry.path) {
            self.selected_paths.insert(entry.path);
        }
        self.status_message = None;
    }

    /// 현재 필터 결과 중 SAFE 등급 항목 전체 선택
    pub fn select_all_safe(&mut self) {
        let mut added = 0usize;
        for &idx in &self.filtered_indices {
            let entry = &self.all_entries[idx];
            if entry.risk_level == RiskLevel::Safe && self.selected_paths.insert(entry.path.clone())
            {
                added += 1;
            }
        }
        self.status_message = Some(format!("SAFE 항목 {added}건을 추가 선택했습니다."));
    }

    /// 모든 선택 해제
    pub fn clear_selection(&mut self) {
        self.selected_paths.clear();
        self.status_message = Some("모든 선택을 해제했습니다.".to_string());
    }

    /// 삭제 결과 리포트를 상태에 반영하고 성공한 경로를 목록에서 제거
    pub fn apply_delete_report(&mut self, report: DeleteReport) {
        self.is_deleting = false;
        let removed: HashSet<PathBuf> = report
            .items
            .iter()
            .filter(|i| i.ok && !report.dry_run)
            .map(|i| i.path.clone())
            .collect();

        if !removed.is_empty() {
            self.all_entries.retain(|e| !removed.contains(&e.path));
            self.selected_paths.retain(|p| !removed.contains(p));
            self.rebuild_filter();
        }

        let delta_text = match report.freed_delta_bytes {
            Some(delta) if delta >= 0 => {
                format!("여유 공간 변화: +{}", format_size(delta as u64, self.binary_units))
            }
            Some(delta) => format!(
                "여유 공간 변화: -{}",
                format_size((-delta) as u64, self.binary_units)
            ),
            None => "여유 공간 변화: 측정 불가".to_string(),
        };

        let prefix = if report.dry_run { "[dry-run] " } else { "" };
        self.status_message = Some(format!(
            "{prefix}{} 완료: 성공 {}건, 실패 {}건 | {delta_text}",
            if report.method == DeleteMethod::Trash {
                "휴지통 이동"
            } else {
                "영구 삭제"
            },
            report.succeeded,
            report.failed
        ));
    }

    /// 경로를 ~/ 단축 표기로 변환
    pub fn display_path(&self, path: &std::path::Path) -> String {
        if let Some(home) = std::env::var_os("HOME")
            && let Ok(rel) = path.strip_prefix(PathBuf::from(home))
        {
            return format!("~/{}", rel.display());
        }
        path.display().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deleter::capture_identity;
    use std::fs;

    #[test]
    fn delete_preview_keeps_the_reviewed_identity_after_scan_results_change() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let target = root.join("selected");
        fs::create_dir(&target).unwrap();
        let mut state = TuiState::new(
            root,
            LeafMode::Smart,
            0,
            false,
            DeleteMethod::Trash,
            false,
            true,
        );
        state.all_entries.push(LeafEntry {
            path: target.clone(),
            allocated_bytes: 64,
            logical_bytes: 64,
            file_count: 0,
            dataless_count: 0,
            modified_epoch_secs: 0,
            risk_level: RiskLevel::Caution,
            rule_reason: None,
        });
        state.selected_paths.insert(target.clone());
        state.prepare_delete(DeleteMethod::Trash, &RuleEngine::default());

        state.apply_progress(ScanProgress {
            visited_dirs: 1,
            visited_files: 0,
            skipped_dirs: 0,
            elapsed: Duration::ZERO,
            top_entries: Vec::new(),
            backend: "test",
            is_finished: true,
        });

        assert_eq!(
            state.input_mode,
            InputMode::ConfirmDelete(DeleteMethod::Trash)
        );
        assert!(state.selected_entries().is_empty());
        let preview = state.delete_preview.unwrap();
        assert_eq!(
            preview.validation.approved_targets,
            [capture_identity(&target).unwrap()]
        );
        assert_eq!(preview.sizes.get(&target), Some(&64));
    }
}
