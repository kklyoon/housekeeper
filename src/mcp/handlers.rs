use super::plan_store::PlanStore;
use crate::config::AppConfig;
use crate::deleter::{execute_delete_with_identities, validate_targets};
use crate::inspector::inspect_top_entries;
use crate::model::{
    DeleteMethod, LeafMode, McpServerConfig, RiskLevel, ScanOptions, default_worker_count,
    parse_size,
};
use crate::rules::RuleEngine;
use crate::scanner::hardlink::HardlinkTracker;
use crate::scanner::scan_blocking;
use serde_json::{Value, json};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

const MAX_DELETE_PATHS: usize = 64;

/// tools/list 응답용 도구 메타데이터 정의
pub fn tools_list_value(allow_delete: bool) -> Value {
    let mut result = json!({
        "tools": [
            {
                "name": "scan_leaf_dirs",
                "description": "지정 경로의 대용량 리프 디렉토리를 단일 패스 병렬 탐색으로 조회합니다 (읽기 전용).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "스캔 시작 디렉토리 경로" },
                        "mode": { "type": "string", "enum": ["smart", "bundle", "strict"], "default": "smart" },
                        "min_size": { "type": "string", "description": "최소 할당 크기 (예: 0, 10M, 100M, 1G)", "default": "10M" },
                        "top_n": { "type": "integer", "minimum": 1, "maximum": 500, "default": 50 },
                        "risk_filter": { "type": "string", "enum": ["all", "safe", "caution", "protected"], "default": "all" },
                        "exclude": { "type": "array", "items": { "type": "string" } }
                    },
                    "required": ["path"]
                },
                "annotations": {
                    "readOnlyHint": true,
                    "idempotentHint": true,
                    "destructiveHint": false,
                    "openWorldHint": false
                }
            },
            {
                "name": "inspect_dir",
                "description": "특정 디렉토리 내부의 상위 대용량 항목과 위험도 분류 사유를 조회합니다 (읽기 전용).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "조회할 디렉토리 경로" },
                        "top_files": { "type": "integer", "minimum": 1, "maximum": 50, "default": 10 }
                    },
                    "required": ["path"]
                },
                "annotations": {
                    "readOnlyHint": true,
                    "idempotentHint": true,
                    "destructiveHint": false,
                    "openWorldHint": false
                }
            },
            {
                "name": "plan_delete",
                "description": "삭제 대상 경로를 realpath 및 보호 규칙으로 사전 검증하고 1회용 plan_id(TTL 300초)를 발급합니다 (실제 삭제 없음).",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "paths": { "type": "array", "items": { "type": "string" }, "minItems": 1, "maxItems": MAX_DELETE_PATHS },
                        "method": { "type": "string", "enum": ["trash", "permanent"], "default": "trash" },
                        "allow_protected": { "type": "boolean", "default": false }
                    },
                    "required": ["paths"]
                },
                "annotations": {
                    "readOnlyHint": true,
                    "idempotentHint": false,
                    "destructiveHint": false,
                    "openWorldHint": false
                }
            },
            {
                "name": "execute_delete",
                "description": "plan_delete로 발급받은 1회용 plan_id를 소진하여 삭제를 실행합니다. 실제 사용자 승인 확인 책임은 호스트 에이전트에 있으며, 서버는 plan_id 만료·재사용·기동 플래그·(st_dev, st_ino) 동일성을 검증합니다.",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "plan_id": { "type": "string" },
                        "confirm": { "type": "boolean" }
                    },
                    "required": ["plan_id", "confirm"]
                },
                "annotations": {
                    "readOnlyHint": false,
                    "idempotentHint": false,
                    "destructiveHint": true,
                    "openWorldHint": false
                }
            }
        ]
    });
    if !allow_delete && let Some(tools) = result.get_mut("tools").and_then(Value::as_array_mut) {
        tools.retain(|tool| {
            !matches!(
                tool["name"].as_str(),
                Some("plan_delete" | "execute_delete")
            )
        });
    }
    result
}

/// resources/list 응답 정의
pub fn resources_list_value() -> Value {
    json!({
        "resources": [
            {
                "uri": "housekeeper://rules",
                "name": "Housekeeper Active Rules",
                "description": "활성화된 Safe/Caution/Protected 및 Smart Unit 경계 규칙",
                "mimeType": "application/json"
            }
        ]
    })
}

/// resources/read 요청 처리
pub fn handle_resource_read(uri: &str, config: &AppConfig) -> Result<Value, String> {
    if uri != "housekeeper://rules" {
        return Err(format!("알 수 없는 리소스 URI입니다: {uri}"));
    }
    let rules = RuleEngine::new(
        config.excludes.clone(),
        config.custom_safe_rules.clone(),
        config.custom_protected_rules.clone(),
    );
    let json_text = serde_json::to_string_pretty(&rules.summary()).map_err(|e| e.to_string())?;
    Ok(json!({
        "contents": [
            {
                "uri": uri,
                "mimeType": "application/json",
                "text": json_text
            }
        ]
    }))
}

/// tools/call 요청 라우팅
pub fn handle_tool_call(
    tool_name: &str,
    args: &Value,
    server_cfg: McpServerConfig,
    app_cfg: &AppConfig,
    plan_store: &mut PlanStore,
) -> Value {
    let result = match tool_name {
        "scan_leaf_dirs" => tool_scan_leaf_dirs(args, app_cfg),
        "inspect_dir" => tool_inspect_dir(args, app_cfg),
        "plan_delete" | "execute_delete" if !server_cfg.allow_delete => {
            Err("삭제 도구는 --allow-delete로 서버를 기동해야 사용할 수 있습니다.".to_string())
        }
        "plan_delete" => tool_plan_delete(args, server_cfg, app_cfg, plan_store),
        "execute_delete" => tool_execute_delete(args, server_cfg, app_cfg, plan_store),
        _ => Err(format!("지원하지 않는 도구입니다: {tool_name}")),
    };

    match result {
        Ok(payload) => tool_ok(payload),
        Err(msg) => tool_error(msg),
    }
}

fn tool_ok(payload: Value) -> Value {
    let text = serde_json::to_string_pretty(&payload).unwrap_or_else(|_| "{}".to_string());
    json!({
        "content": [
            { "type": "text", "text": text }
        ],
        "structuredContent": payload,
        "isError": false
    })
}

fn tool_error(message: String) -> Value {
    json!({
        "content": [
            { "type": "text", "text": message }
        ],
        "isError": true
    })
}

fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~"
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home);
    }
    if let Some(rest) = raw.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(raw)
}

fn tool_scan_leaf_dirs(args: &Value, app_cfg: &AppConfig) -> Result<Value, String> {
    let path_str = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| "필수 파라미터 'path'가 누락되었습니다.".to_string())?;
    let root_path = expand_tilde(path_str);
    if !root_path.exists() {
        return Err(format!("경로가 존재하지 않습니다: {}", root_path.display()));
    }

    let mode = match args.get("mode").and_then(Value::as_str).unwrap_or("smart") {
        "strict" => LeafMode::Strict,
        "bundle" => LeafMode::Bundle,
        "smart" => LeafMode::Smart,
        other => return Err(format!("지원하지 않는 mode입니다: {other}")),
    };

    let min_allocated_bytes = match args.get("min_size").and_then(Value::as_str) {
        Some(s) => parse_size(s)?,
        None => app_cfg.resolved_min_size(),
    };

    let top_n = args
        .get("top_n")
        .and_then(Value::as_u64)
        .unwrap_or(50)
        .clamp(1, 500) as usize;

    let risk_filter = args
        .get("risk_filter")
        .and_then(Value::as_str)
        .unwrap_or("all");

    let mut excluded_patterns = app_cfg.excludes.clone();
    if let Some(arr) = args.get("exclude").and_then(Value::as_array) {
        for item in arr {
            if let Some(s) = item.as_str() {
                excluded_patterns.push(s.to_string());
            }
        }
    }

    let opts = ScanOptions {
        root_path,
        mode,
        min_allocated_bytes,
        top_n_limit: top_n,
        max_workers: default_worker_count(),
        excluded_patterns,
        custom_safe_patterns: app_cfg.custom_safe_rules.clone(),
        custom_protected_patterns: app_cfg.custom_protected_rules.clone(),
    };

    let progress = scan_blocking(opts);
    let entries: Vec<_> = progress
        .top_entries
        .into_iter()
        .filter(|e| match risk_filter {
            "safe" => e.risk_level == RiskLevel::Safe,
            "caution" => e.risk_level == RiskLevel::Caution,
            "protected" => e.risk_level == RiskLevel::Protected,
            _ => true,
        })
        .collect();

    Ok(json!({
        "backend": progress.backend,
        "mode": mode.as_str(),
        "visited_dirs": progress.visited_dirs,
        "visited_files": progress.visited_files,
        "skipped_dirs": progress.skipped_dirs,
        "elapsed_ms": progress.elapsed.as_millis() as u64,
        "entries": entries
    }))
}

fn tool_inspect_dir(args: &Value, app_cfg: &AppConfig) -> Result<Value, String> {
    let path_str = args
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| "필수 파라미터 'path'가 누락되었습니다.".to_string())?;
    let raw_path = expand_tilde(path_str);
    let canonical = std::fs::canonicalize(&raw_path)
        .map_err(|err| format!("경로를 확인할 수 없습니다: {err}"))?;
    let top_files = args
        .get("top_files")
        .and_then(Value::as_u64)
        .unwrap_or(10)
        .clamp(1, 50) as usize;

    let rules = RuleEngine::new(
        app_cfg.excludes.clone(),
        app_cfg.custom_safe_rules.clone(),
        app_cfg.custom_protected_rules.clone(),
    );
    let (risk, reason) = rules.classify(&canonical);
    let entries = inspect_top_entries(&canonical, top_files).map_err(|e| e.to_string())?;

    Ok(json!({
        "path": canonical,
        "risk_level": risk.as_str(),
        "rule_reason": reason,
        "top_entries": entries
    }))
}

fn tool_plan_delete(
    args: &Value,
    server_cfg: McpServerConfig,
    app_cfg: &AppConfig,
    plan_store: &mut PlanStore,
) -> Result<Value, String> {
    let paths_arr = args
        .get("paths")
        .and_then(Value::as_array)
        .ok_or_else(|| "필수 파라미터 'paths' 배열이 누락되었습니다.".to_string())?;
    if !(1..=MAX_DELETE_PATHS).contains(&paths_arr.len()) {
        return Err(format!(
            "paths 배열은 1개 이상 {MAX_DELETE_PATHS}개 이하여야 합니다."
        ));
    }

    let method = match args
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("trash")
    {
        "trash" => DeleteMethod::Trash,
        "permanent" => DeleteMethod::Permanent,
        other => return Err(format!("지원하지 않는 method입니다: {other}")),
    };

    // 서버 기동 플래그 하드 락: --allow-permanent 없이는 영구 삭제 계획 발급 거부
    if method == DeleteMethod::Permanent && !server_cfg.allow_permanent {
        return Err(
            "영구 삭제는 서버 기동 플래그(--allow-permanent)가 없어 차단되었습니다.".to_string(),
        );
    }

    let requested_protected = args
        .get("allow_protected")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    // 서버 기동 플래그 하드 락: --allow-protected 없이는 보호 경로 해제 거부
    if requested_protected && !server_cfg.allow_protected {
        return Err(
            "보호(LOCK) 경로 삭제 허용은 서버 기동 플래그(--allow-protected)가 없어 차단되었습니다."
                .to_string(),
        );
    }

    let raw_paths: Vec<PathBuf> = paths_arr
        .iter()
        .map(|path| {
            path.as_str()
                .filter(|path| !path.is_empty())
                .map(expand_tilde)
                .ok_or_else(|| "paths의 항목은 비어 있지 않은 문자열이어야 합니다.".to_string())
        })
        .collect::<Result<_, _>>()?;

    let rules = RuleEngine::new(
        app_cfg.excludes.clone(),
        app_cfg.custom_safe_rules.clone(),
        app_cfg.custom_protected_rules.clone(),
    );
    let validation = validate_targets(&raw_paths, &rules, requested_protected, None);

    let (estimated_bytes, estimated_bytes_incomplete) = estimate_paths_size(&validation.approved);

    let plan_id = if validation.approved_targets.is_empty() {
        None
    } else {
        Some(
            plan_store
                .create_plan(
                    validation.approved_targets.clone(),
                    method,
                    requested_protected,
                    estimated_bytes,
                )
                .map_err(|err| format!("삭제 계획 ID를 생성할 수 없습니다: {err}"))?
                .plan_id,
        )
    };

    Ok(json!({
        "plan_id": plan_id,
        "ttl_seconds": super::plan_store::PLAN_TTL_SECS,
        "method": method.as_str(),
        "approved": validation.approved,
        "approved_identities": validation.approved_targets,
        "rejected": validation.rejected,
        "estimated_bytes": estimated_bytes,
        "estimated_bytes_incomplete": estimated_bytes_incomplete
    }))
}

fn tool_execute_delete(
    args: &Value,
    server_cfg: McpServerConfig,
    app_cfg: &AppConfig,
    plan_store: &mut PlanStore,
) -> Result<Value, String> {
    let plan_id = args
        .get("plan_id")
        .and_then(Value::as_str)
        .ok_or_else(|| "필수 파라미터 'plan_id'가 누락되었습니다.".to_string())?;
    let confirm = args
        .get("confirm")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if !confirm {
        return Err("execute_delete는 사용자 확인 후 confirm: true로 호출해야 합니다.".to_string());
    }

    // 1회용 plan_id 소진 (재전송 차단)
    let plan = plan_store.take_valid_plan(plan_id)?;

    // 이중 방어: 기동 플래그 재확인
    if plan.method == DeleteMethod::Permanent && !server_cfg.allow_permanent {
        return Err("영구 삭제 권한이 비활성화되어 있습니다.".to_string());
    }

    let rules = RuleEngine::new(
        app_cfg.excludes.clone(),
        app_cfg.custom_safe_rules.clone(),
        app_cfg.custom_protected_rules.clone(),
    );

    let report = execute_delete_with_identities(
        &plan.approved_targets,
        plan.method,
        &rules,
        plan.allow_protected && server_cfg.allow_protected,
        None,
        false,
    );

    serde_json::to_value(report).map_err(|e| e.to_string())
}

/// Estimate allocated bytes with one traversal budget for the entire plan.
fn estimate_paths_size(paths: &[PathBuf]) -> (u64, bool) {
    const MAX_ESTIMATE_ENTRIES: usize = 50_000;
    let mut pending = paths.to_vec();
    let mut remaining = MAX_ESTIMATE_ENTRIES - pending.len();
    let mut estimated = 0u64;
    let mut incomplete = false;
    let hardlinks = HardlinkTracker::default();

    while let Some(path) = pending.pop() {
        let Ok(metadata) = fs::symlink_metadata(&path) else {
            incomplete = true;
            continue;
        };
        #[cfg(target_os = "macos")]
        if std::os::darwin::fs::MetadataExt::st_flags(&metadata) & crate::scanner::SF_DATALESS != 0
        {
            incomplete = true;
            continue;
        }
        if metadata.is_file() {
            if metadata.nlink() == 1 || hardlinks.record_if_new(metadata.dev(), metadata.ino()) {
                estimated = estimated.saturating_add(metadata.blocks().saturating_mul(512));
            }
        } else if metadata.is_dir() {
            if remaining == 0 {
                incomplete = true;
                continue;
            }
            let Ok(entries) = fs::read_dir(path) else {
                incomplete = true;
                continue;
            };
            for entry in entries {
                if remaining == 0 {
                    incomplete = true;
                    break;
                }
                remaining -= 1;
                match entry {
                    Ok(entry) => pending.push(entry.path()),
                    Err(_) => incomplete = true,
                }
            }
        }
    }
    (estimated, incomplete)
}
