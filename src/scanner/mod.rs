pub mod bulk_macos;
pub mod fallback;
pub mod hardlink;

use crate::model::{LeafEntry, LeafMode, ScanOptions, ScanProgress};
use crate::rules::RuleEngine;
use crossbeam_channel::{Receiver, Sender, unbounded};
use crossbeam_deque::{Injector, Steal, Worker};
use hardlink::HardlinkTracker;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

// sys/stat.h
#[cfg(target_os = "macos")]
pub(super) const SF_DATALESS: u32 = 0x4000_0000;

/// 단일 디렉토리 열거 결과의 개별 엔트리
#[derive(Debug, Clone)]
pub struct DirEntryRaw {
    pub name: String,
    pub is_dir: bool,
    pub is_file: bool,
    pub is_dataless: bool,
    pub dev: u64,
    pub inode: u64,
    pub link_count: u32,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub modified_epoch_secs: i64,
}

/// 단일 디렉토리 열거 결과 묶음
#[derive(Debug, Clone)]
pub struct DirScanOutput {
    pub dir_dev: u64,
    pub dir_mtime: i64,
    pub entries: Vec<DirEntryRaw>,
}

/// 디렉토리 열거 실패 분류
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirScanError {
    /// getattrlistbulk 미지원 파일시스템 (POSIX 폴백 트리거)
    Unsupported,
    /// 권한 부족(EACCES/EPERM) 또는 기타 I/O 오류 (건너뛰기)
    PermissionOrIo,
}

/// Top-N 최소 힙 정렬 래퍼 (가장 작은 allocated_bytes가 맨 위에 위치)
struct HeapItem(LeafEntry);

impl PartialEq for HeapItem {
    fn eq(&self, other: &Self) -> bool {
        self.0.allocated_bytes == other.0.allocated_bytes && self.0.path == other.0.path
    }
}

impl Eq for HeapItem {}

impl PartialOrd for HeapItem {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for HeapItem {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0
            .allocated_bytes
            .cmp(&other.0.allocated_bytes)
            .then_with(|| self.0.path.cmp(&other.0.path))
    }
}

/// 메모리 상한을 유지하는 Top-N 최소 힙 수집기
struct TopNHeap {
    limit: usize,
    heap: BinaryHeap<Reverse<HeapItem>>,
}

impl TopNHeap {
    fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            heap: BinaryHeap::new(),
        }
    }

    fn push(&mut self, entry: LeafEntry) {
        if self.heap.len() < self.limit {
            self.heap.push(Reverse(HeapItem(entry)));
        } else if let Some(min_entry) = self.heap.peek()
            && entry.allocated_bytes > min_entry.0.0.allocated_bytes
        {
            self.heap.pop();
            self.heap.push(Reverse(HeapItem(entry)));
        }
    }

    /// 내림차순 정렬된 스냅샷 반환
    fn sorted_snapshot(&self) -> Vec<LeafEntry> {
        let mut items: Vec<LeafEntry> = self.heap.iter().map(|r| r.0.0.clone()).collect();
        items.sort_by(|a, b| {
            b.allocated_bytes
                .cmp(&a.allocated_bytes)
                .then_with(|| a.path.cmp(&b.path))
        });
        items
    }
}

/// 스캔 제어 핸들 (취소 플래그 및 백그라운드 조인)
pub struct ScanHandle {
    pub rx: Receiver<ScanProgress>,
    cancel_flag: Arc<AtomicBool>,
}

impl ScanHandle {
    /// 진행 중인 스캔 취소 요청
    pub fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::Relaxed);
    }
}

/// 현재 디렉토리 스캔(getattrlistbulk 우선, ENOTSUP 시 POSIX 폴백)
pub fn read_dir_auto(
    dir_path: &Path,
    buf: &mut [u8],
    used_fallback: &AtomicBool,
) -> Result<DirScanOutput, DirScanError> {
    #[cfg(target_os = "macos")]
    {
        match bulk_macos::read_dir_bulk(dir_path, buf) {
            Ok(out) => Ok(out),
            Err(DirScanError::Unsupported) => {
                used_fallback.store(true, Ordering::Relaxed);
                fallback::read_dir_fallback(dir_path)
            }
            Err(err) => Err(err),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = buf;
        used_fallback.store(true, Ordering::Relaxed);
        fallback::read_dir_fallback(dir_path)
    }
}

/// 동기(블로킹) 스캔 실행 — CLI --plain/--json 및 MCP scan_leaf_dirs용
pub fn scan_blocking(options: ScanOptions) -> ScanProgress {
    let handle = scan_streaming(options);
    let mut last = ScanProgress {
        visited_dirs: 0,
        visited_files: 0,
        skipped_dirs: 0,
        top_entries: Vec::new(),
        elapsed: Duration::ZERO,
        is_finished: true,
        backend: "getattrlistbulk",
    };
    while let Ok(progress) = handle.rx.recv() {
        let done = progress.is_finished;
        last = progress;
        if done {
            break;
        }
    }
    last
}

/// 병렬 워커 풀 기반 스트리밍 스캔 시작 (15 Hz 진행률 스냅샷 전송)
pub fn scan_streaming(options: ScanOptions) -> ScanHandle {
    let (tx, rx) = unbounded();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let cancel_for_thread = Arc::clone(&cancel_flag);

    thread::spawn(move || {
        run_scan(options, tx, cancel_for_thread, read_dir_auto);
    });

    ScanHandle { rx, cancel_flag }
}

/// 공유 스캔 상태
struct SharedState {
    injector: Injector<PathBuf>,
    rules: RuleEngine,
    hardlinks: HardlinkTracker,
    mode: LeafMode,
    min_allocated_bytes: u64,
    root_dev: u64,
    visited_dirs: AtomicU64,
    visited_files: AtomicU64,
    skipped_dirs: AtomicU64,
    active_tasks: AtomicUsize,
    used_fallback: AtomicBool,
    cancel: Arc<AtomicBool>,
    top_n: Mutex<TopNHeap>,
}

fn run_scan(
    options: ScanOptions,
    tx: Sender<ScanProgress>,
    cancel: Arc<AtomicBool>,
    read_directory: impl Fn(&Path, &mut [u8], &AtomicBool) -> Result<DirScanOutput, DirScanError>
    + Copy
    + Send
    + 'static,
) {
    let start = Instant::now();
    let root_path = std::fs::canonicalize(&options.root_path)
        .unwrap_or_else(|_| options.root_path.clone());
    let root_metadata = std::fs::symlink_metadata(&root_path).ok();
    let root_dev = root_metadata.as_ref().map_or(0, MetadataExt::dev);
    #[cfg(target_os = "macos")]
    let root_dataless = root_metadata.is_some_and(|metadata| {
        std::os::darwin::fs::MetadataExt::st_flags(&metadata) & SF_DATALESS != 0
    });
    #[cfg(not(target_os = "macos"))]
    let root_dataless = false;

    let rules = RuleEngine::new(
        options.excluded_patterns,
        options.custom_safe_patterns,
        options.custom_protected_patterns,
    );

    let injector = Injector::new();
    if !root_dataless {
        injector.push(root_path);
    }

    let state = Arc::new(SharedState {
        injector,
        rules,
        hardlinks: HardlinkTracker::new(),
        mode: options.mode,
        min_allocated_bytes: options.min_allocated_bytes,
        root_dev,
        visited_dirs: AtomicU64::new(0),
        visited_files: AtomicU64::new(0),
        skipped_dirs: AtomicU64::new(u64::from(root_dataless)),
        active_tasks: AtomicUsize::new(usize::from(!root_dataless)),
        used_fallback: AtomicBool::new(false),
        cancel,
        top_n: Mutex::new(TopNHeap::new(options.top_n_limit)),
    });

    let worker_count = options.max_workers.clamp(1, 16);
    let mut workers = Vec::with_capacity(worker_count);
    let mut stealers = Vec::with_capacity(worker_count);
    for _ in 0..worker_count {
        let w = Worker::new_fifo();
        stealers.push(w.stealer());
        workers.push(w);
    }

    let done_flag = Arc::new(AtomicBool::new(false));
    let mut handles = Vec::with_capacity(worker_count + 1);

    // 15 Hz 진행률 보고 전용 스레드 (약 66 ms 주기)
    let state_reporter = Arc::clone(&state);
    let done_reporter = Arc::clone(&done_flag);
    let tx_reporter = tx.clone();
    handles.push(thread::spawn(move || {
        while !done_reporter.load(Ordering::Relaxed) && !state_reporter.cancel.load(Ordering::Relaxed)
        {
            thread::sleep(Duration::from_millis(66));
            if done_reporter.load(Ordering::Relaxed) {
                break;
            }
            let snap = build_snapshot(&state_reporter, start.elapsed(), false);
            if tx_reporter.send(snap).is_err() {
                state_reporter.cancel.store(true, Ordering::Relaxed);
                break;
            }
        }
    }));

    // 병렬 워커 스레드 생성
    for local in workers {
        let state_w = Arc::clone(&state);
        let stealers_w = stealers.clone();
        handles.push(thread::spawn(move || {
            let mut buf = vec![0u8; bulk_macos::BULK_BUFFER_SIZE];
            while !state_w.cancel.load(Ordering::Relaxed) {
                let maybe_dir = pop_task(&local, &state_w.injector, &stealers_w);
                if let Some(dir_path) = maybe_dir {
                    process_directory(&state_w, &local, &dir_path, &mut buf, &read_directory);
                    state_w.active_tasks.fetch_sub(1, Ordering::AcqRel);
                } else {
                    if state_w.active_tasks.load(Ordering::Acquire) == 0 {
                        break;
                    }
                    thread::yield_now();
                }
            }
        }));
    }

    // 모든 워커 종료 대기 (리포터는 마지막)
    let reporter_handle = handles.remove(0);
    for h in handles {
        let _ = h.join();
    }
    done_flag.store(true, Ordering::Release);
    let _ = reporter_handle.join();

    // 최종 완료 스냅샷 전송
    let final_snap = build_snapshot(&state, start.elapsed(), true);
    let _ = tx.send(final_snap);
}

fn build_snapshot(state: &SharedState, elapsed: Duration, is_finished: bool) -> ScanProgress {
    let top_entries = match state.top_n.lock() {
        Ok(guard) => guard.sorted_snapshot(),
        Err(poisoned) => poisoned.into_inner().sorted_snapshot(),
    };
    let backend = if state.used_fallback.load(Ordering::Relaxed) {
        "posix-fallback"
    } else {
        "getattrlistbulk"
    };
    ScanProgress {
        visited_dirs: state.visited_dirs.load(Ordering::Relaxed),
        visited_files: state.visited_files.load(Ordering::Relaxed),
        skipped_dirs: state.skipped_dirs.load(Ordering::Relaxed),
        top_entries,
        elapsed,
        is_finished,
        backend,
    }
}

/// 로컬 큐 -> 글로벌 인젝터 -> 타 워커 훔치기 순으로 작업 인출
fn pop_task(
    local: &Worker<PathBuf>,
    global: &Injector<PathBuf>,
    stealers: &[crossbeam_deque::Stealer<PathBuf>],
) -> Option<PathBuf> {
    local.pop().or_else(|| {
        std::iter::repeat_with(|| {
            global
                .steal_batch_and_pop(local)
                .or_else(|| stealers.iter().map(|s| s.steal()).collect())
        })
        .find(|s| !matches!(s, Steal::Retry))
        .and_then(|s| match s {
            Steal::Success(t) => Some(t),
            _ => None,
        })
    })
}

/// 단일 디렉토리 처리: 직계 파일 합산 + 하위 디렉토리 푸시 또는 가상 리프 누적
fn process_directory(
    state: &SharedState,
    local: &Worker<PathBuf>,
    dir_path: &Path,
    buf: &mut [u8],
    read_directory: &impl Fn(&Path, &mut [u8], &AtomicBool) -> Result<DirScanOutput, DirScanError>,
) {
    state.visited_dirs.fetch_add(1, Ordering::Relaxed);

    let output = match read_directory(dir_path, buf, &state.used_fallback) {
        Ok(out) => out,
        Err(_) => {
            state.skipped_dirs.fetch_add(1, Ordering::Relaxed);
            return;
        }
    };

    // 루트 볼륨 경계 검사 (다른 마운트 포인트 차단)
    if state.root_dev != 0 && output.dir_dev != state.root_dev {
        return;
    }

    let mut has_subdir = false;
    let mut direct_alloc: u64 = 0;
    let mut direct_logical: u64 = 0;
    let mut direct_files: u64 = 0;
    let mut direct_dataless: u64 = 0;
    let mut latest_mtime: i64 = output.dir_mtime;

    for entry in output.entries {
        if entry.is_dir {
            // 중요: 제외/타 볼륨 하위 디렉토리라도 존재하면 현재 디렉토리는 리프가 아님
            has_subdir = true;

            let child_path = dir_path.join(&entry.name);
            if state.rules.is_excluded(&child_path, &entry.name) {
                continue;
            }
            if state.root_dev != 0 && entry.dev != state.root_dev {
                continue;
            }
            if entry.is_dataless {
                state.skipped_dirs.fetch_add(1, Ordering::Relaxed);
                continue;
            }

            if state
                .rules
                .is_virtual_leaf(state.mode, &child_path, &entry.name)
            {
                // Bundle/Smart 가상 리프: 하위 전체 용량을 반복적(Iterative)으로 합산
                if let Some(leaf) = accumulate_virtual_leaf(state, &child_path, buf, read_directory)
                {
                    push_if_qualifies(state, leaf);
                }
            } else {
                state.active_tasks.fetch_add(1, Ordering::AcqRel);
                local.push(child_path);
            }
        } else if entry.is_file {
            if entry.modified_epoch_secs > latest_mtime {
                latest_mtime = entry.modified_epoch_secs;
            }
            if entry.is_dataless {
                direct_dataless += 1;
                continue;
            }
            direct_files += 1;
            // 하드 링크 중복 제거는 link_count > 1인 파일에만 수행
            let count_size = entry.link_count <= 1
                || state.hardlinks.record_if_new(entry.dev, entry.inode);
            if count_size {
                direct_alloc = direct_alloc.saturating_add(entry.allocated_bytes);
                direct_logical = direct_logical.saturating_add(entry.logical_bytes);
            }
        }
    }

    if direct_files > 0 {
        state
            .visited_files
            .fetch_add(direct_files, Ordering::Relaxed);
    }

    if !has_subdir {
        let (risk_level, rule_reason) = state.rules.classify(dir_path);
        let leaf = LeafEntry {
            path: dir_path.to_path_buf(),
            allocated_bytes: direct_alloc,
            logical_bytes: direct_logical,
            file_count: direct_files,
            dataless_count: direct_dataless,
            modified_epoch_secs: latest_mtime,
            risk_level,
            rule_reason,
        };
        push_if_qualifies(state, leaf);
    }
}

/// Bundle/Smart 가상 리프의 하위 전체 서브트리를 스택 기반으로 합산 (스택 오버플로 방지)
fn accumulate_virtual_leaf(
    state: &SharedState,
    leaf_root: &Path,
    buf: &mut [u8],
    read_directory: &impl Fn(&Path, &mut [u8], &AtomicBool) -> Result<DirScanOutput, DirScanError>,
) -> Option<LeafEntry> {
    let mut stack = vec![leaf_root.to_path_buf()];
    let mut total_alloc: u64 = 0;
    let mut total_logical: u64 = 0;
    let mut total_files: u64 = 0;
    let mut total_dataless: u64 = 0;
    let mut latest_mtime: i64 = 0;

    while let Some(current) = stack.pop() {
        if state.cancel.load(Ordering::Relaxed) {
            return None;
        }
        state.visited_dirs.fetch_add(1, Ordering::Relaxed);

        let output = match read_directory(&current, buf, &state.used_fallback) {
            Ok(out) => out,
            Err(_) => {
                state.skipped_dirs.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        };
        if state.root_dev != 0 && output.dir_dev != state.root_dev {
            continue;
        }
        if output.dir_mtime > latest_mtime {
            latest_mtime = output.dir_mtime;
        }

        let mut dir_files: u64 = 0;
        for entry in output.entries {
            if entry.is_dir {
                let child = current.join(&entry.name);
                if state.rules.is_excluded(&child, &entry.name) {
                    continue;
                }
                if state.root_dev != 0 && entry.dev != state.root_dev {
                    continue;
                }
                if entry.is_dataless {
                    state.skipped_dirs.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                stack.push(child);
            } else if entry.is_file {
                if entry.modified_epoch_secs > latest_mtime {
                    latest_mtime = entry.modified_epoch_secs;
                }
                if entry.is_dataless {
                    total_dataless += 1;
                    continue;
                }
                dir_files += 1;
                let count_size = entry.link_count <= 1
                    || state.hardlinks.record_if_new(entry.dev, entry.inode);
                if count_size {
                    total_alloc = total_alloc.saturating_add(entry.allocated_bytes);
                    total_logical = total_logical.saturating_add(entry.logical_bytes);
                }
            }
        }
        if dir_files > 0 {
            total_files += dir_files;
            state.visited_files.fetch_add(dir_files, Ordering::Relaxed);
        }
    }

    let (risk_level, rule_reason) = state.rules.classify(leaf_root);
    Some(LeafEntry {
        path: leaf_root.to_path_buf(),
        allocated_bytes: total_alloc,
        logical_bytes: total_logical,
        file_count: total_files,
        dataless_count: total_dataless,
        modified_epoch_secs: latest_mtime,
        risk_level,
        rule_reason,
    })
}

/// 최소 용량 필터 통과 시에만 Top-N 최소 힙에 삽입
#[inline]
fn push_if_qualifies(state: &SharedState, entry: LeafEntry) {
    if entry.allocated_bytes < state.min_allocated_bytes {
        return;
    }
    if let Ok(mut guard) = state.top_n.lock() {
        guard.push(entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_entry(name: &str, is_dir: bool, is_dataless: bool) -> DirEntryRaw {
        DirEntryRaw {
            name: name.into(),
            is_dir,
            is_file: !is_dir,
            is_dataless,
            dev: 1,
            inode: 1,
            link_count: 1,
            allocated_bytes: if is_dir { 0 } else { 4096 },
            logical_bytes: if is_dir { 0 } else { 512 },
            modified_epoch_secs: 0,
        }
    }

    #[test]
    fn excludes_dataless_files_and_skips_dataless_directories_in_both_traversals() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("scan_root");
        for mode in [LeafMode::Strict, LeafMode::Bundle] {
            let (tx, rx) = unbounded();
            run_scan(
                ScanOptions {
                    root_path: root.clone(),
                    mode,
                    min_allocated_bytes: 0,
                    top_n_limit: 10,
                    max_workers: 1,
                    excluded_patterns: Vec::new(),
                    custom_safe_patterns: Vec::new(),
                    custom_protected_patterns: Vec::new(),
                },
                tx,
                Arc::new(AtomicBool::new(false)),
                |path, _, _| {
                    let entries = match path.file_name().and_then(|name| name.to_str()) {
                        Some("scan_root") => vec![
                            fixture_entry("Fixture.app", true, false),
                            fixture_entry("dataless-at-root", true, true),
                        ],
                        Some("Fixture.app") => vec![
                            fixture_entry("visible", true, false),
                            fixture_entry("dataless-in-bundle", true, true),
                        ],
                        Some("visible") => vec![
                            fixture_entry("local.bin", false, false),
                            fixture_entry("dataless.bin", false, true),
                        ],
                        _ => panic!("unexpected directory read: {}", path.display()),
                    };
                    Ok(DirScanOutput {
                        dir_dev: 1,
                        dir_mtime: 0,
                        entries,
                    })
                },
            );

            let progress = rx.try_iter().last().unwrap();
            assert!(progress.is_finished);
            assert_eq!(progress.visited_dirs, 3);
            assert_eq!(progress.skipped_dirs, 2);
            assert_eq!(progress.visited_files, 1);
            let [leaf] = progress.top_entries.as_slice() else {
                panic!("expected one leaf in {mode:?} mode");
            };
            assert_eq!(leaf.allocated_bytes, 4096);
            assert_eq!(leaf.logical_bytes, 512);
            assert_eq!(leaf.file_count, 1);
            assert_eq!(leaf.dataless_count, 1);
        }
    }
}
