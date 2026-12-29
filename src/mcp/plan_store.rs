use crate::model::{DeleteMethod, DeletePlan, TargetIdentity};
use std::collections::{HashMap, hash_map::Entry};
use std::io;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 삭제 계획 유효 기간 (300초 = 5분)
pub const PLAN_TTL_SECS: i64 = 300;
const MAX_ACTIVE_PLANS: usize = 32;

/// 세션 한정 메모리 내 1회용 DeletePlan 저장소
#[derive(Default)]
pub struct PlanStore {
    plans: HashMap<String, (DeletePlan, Instant)>,
}

impl PlanStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// 현재 Unix Epoch 초 반환
    pub fn now_secs() -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    /// 검증 완료된 (st_dev, st_ino) 대상 목록으로 1회용 plan_id 발급 및 저장
    pub fn create_plan(
        &mut self,
        approved_targets: Vec<TargetIdentity>,
        method: DeleteMethod,
        allow_protected: bool,
        estimated_bytes: u64,
    ) -> io::Result<DeletePlan> {
        self.prune_expired(Instant::now());
        if self.plans.len() >= MAX_ACTIVE_PLANS {
            return Err(io::Error::other(
                "세션의 활성 삭제 계획 한도(32개)에 도달했습니다.",
            ));
        }
        let (plan_id, slot) = loop {
            let plan_id = random_plan_id()?;
            if let Entry::Vacant(slot) = self.plans.entry(plan_id.clone()) {
                break (plan_id, slot);
            }
        };
        let plan = DeletePlan {
            plan_id,
            approved_targets,
            method,
            allow_protected,
            estimated_bytes,
            expires_at_epoch_secs: Self::now_secs() + PLAN_TTL_SECS,
        };
        let deadline = Instant::now() + Duration::from_secs(PLAN_TTL_SECS as u64);
        slot.insert((plan.clone(), deadline));
        Ok(plan)
    }

    /// plan_id를 1회 소진하여 꺼냄 (만료되었거나 없으면 에러 반환)
    pub fn take_valid_plan(&mut self, plan_id: &str) -> Result<DeletePlan, String> {
        self.prune_expired(Instant::now());
        self.plans
            .remove(plan_id)
            .map(|(plan, _)| plan)
            .ok_or_else(|| {
                "유효하지 않거나 이미 사용/만료된 plan_id입니다. plan_delete를 다시 호출하세요."
                    .to_string()
            })
    }

    fn prune_expired(&mut self, now: Instant) {
        self.plans.retain(|_, (_, deadline)| now < *deadline);
    }
}

fn random_plan_id() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    // SAFETY: bytes is writable for its entire length, below getentropy's 256-byte limit.
    if unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(format!("plan-{:032x}", u128::from_be_bytes(bytes)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_expired_plan_without_consuming_another_plan() {
        let mut store = PlanStore::new();
        let expired = store
            .create_plan(Vec::new(), DeleteMethod::Trash, false, 0)
            .unwrap();
        let active = store
            .create_plan(Vec::new(), DeleteMethod::Permanent, true, 0)
            .unwrap();
        store.plans.get_mut(&expired.plan_id).unwrap().1 = Instant::now();

        assert!(store.take_valid_plan(&expired.plan_id).is_err());
        assert!(
            store
                .take_valid_plan(&active.plan_id)
                .unwrap()
                .allow_protected
        );
        assert!(store.take_valid_plan(&active.plan_id).is_err());
    }

    #[test]
    fn generates_distinct_128_bit_plan_ids() {
        let mut store = PlanStore::new();
        let first = store
            .create_plan(Vec::new(), DeleteMethod::Trash, false, 0)
            .unwrap();
        let second = store
            .create_plan(Vec::new(), DeleteMethod::Trash, false, 0)
            .unwrap();
        let hex = first.plan_id.strip_prefix("plan-").unwrap();

        assert_eq!(hex.len(), 32);
        assert!(hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(first.plan_id, second.plan_id);
    }
}
