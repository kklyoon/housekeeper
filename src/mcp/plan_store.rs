use crate::model::{DeleteMethod, DeletePlan, TargetIdentity};
use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

/// 삭제 계획 유효 기간 (300초 = 5분)
pub const PLAN_TTL_SECS: i64 = 300;

/// 세션 한정 메모리 내 1회용 DeletePlan 저장소
#[derive(Default)]
pub struct PlanStore {
    plans: HashMap<String, DeletePlan>,
    seq: u64,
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
        estimated_bytes: u64,
    ) -> DeletePlan {
        self.prune_expired();
        self.seq += 1;
        let now = Self::now_secs();
        let pid = std::process::id();
        let plan_id = format!("plan-{pid}-{now}-{}", self.seq);
        let plan = DeletePlan {
            plan_id: plan_id.clone(),
            approved_targets,
            method,
            estimated_bytes,
            expires_at_epoch_secs: now + PLAN_TTL_SECS,
        };
        self.plans.insert(plan_id, plan.clone());
        plan
    }

    /// plan_id를 1회 소진하여 꺼냄 (만료되었거나 없으면 에러 반환)
    pub fn take_valid_plan(&mut self, plan_id: &str) -> Result<DeletePlan, String> {
        self.prune_expired();
        let Some(plan) = self.plans.remove(plan_id) else {
            return Err(
                "유효하지 않거나 이미 사용/만료된 plan_id입니다. plan_delete를 다시 호출하세요."
                    .to_string(),
            );
        };
        if plan.expires_at_epoch_secs < Self::now_secs() {
            return Err("plan_id가 만료되었습니다 (TTL 300초).".to_string());
        }
        Ok(plan)
    }

    fn prune_expired(&mut self) {
        let now = Self::now_secs();
        self.plans.retain(|_, p| p.expires_at_epoch_secs >= now);
    }
}
