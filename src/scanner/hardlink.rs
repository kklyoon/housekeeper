use rustc_hash::FxHashSet;
use std::sync::Mutex;

/// 샤딩 개수 (2의 거듭제곱으로 비트 마스킹 샤딩)
const SHARD_COUNT: usize = 16;

/// 하드 링크(link_count > 1) 중복 집계를 방지하기 위한 샤딩된 (dev, inode) 집합
pub struct HardlinkTracker {
    shards: Vec<Mutex<FxHashSet<(u64, u64)>>>,
}

impl Default for HardlinkTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl HardlinkTracker {
    /// 16개 샤드를 갖는 트래커 초기화
    pub fn new() -> Self {
        let mut shards = Vec::with_capacity(SHARD_COUNT);
        for _ in 0..SHARD_COUNT {
            shards.push(Mutex::new(FxHashSet::default()));
        }
        Self { shards }
    }

    /// (dev, ino) 쌍이 처음 등장하면 true를 반환하고 기록, 이미 집계되었으면 false 반환
    /// 성능 유지를 위해 호출자는 반드시 link_count > 1일 때만 호출해야 함
    #[inline]
    pub fn record_if_new(&self, dev: u64, ino: u64) -> bool {
        let hash = ino.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ dev;
        let idx = (hash as usize) & (SHARD_COUNT - 1);
        let mut guard = match self.shards[idx].lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        guard.insert((dev, ino))
    }
}
