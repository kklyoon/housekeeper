pub mod handlers;
pub mod plan_store;
pub mod protocol;

use crate::config::AppConfig;
use crate::model::McpServerConfig;
use plan_store::PlanStore;
use protocol::{
    ERR_INVALID_PARAMS, ERR_METHOD_NOT_FOUND, ERR_PARSE, JsonRpcRequest, JsonRpcResponse,
};
use serde_json::{Value, json};
use std::io::{self, BufRead, Read, Write};

/// 지원하는 MCP 프로토콜 버전
const SUPPORTED_VERSIONS: &[&str] = &["2025-03-26", "2024-11-05"];
const DEFAULT_VERSION: &str = "2024-11-05";
const MAX_FRAME_BYTES: usize = 1024 * 1024;

/// 동기 stdio JSON-RPC 2.0 MCP 서버 루프 실행
/// stdout은 JSON-RPC 프레임 전용이며 모든 진단은 stderr로만 출력
pub fn run_stdio_server(server_cfg: McpServerConfig, app_cfg: AppConfig) -> io::Result<()> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut reader = stdin.lock();
    let mut writer = io::BufWriter::new(stdout.lock());
    let mut plan_store = PlanStore::new();
    let mut frame = Vec::new();

    loop {
        frame.clear();
        let bytes = reader
            .by_ref()
            .take(MAX_FRAME_BYTES as u64 + 1)
            .read_until(b'\n', &mut frame)?;
        if bytes == 0 {
            break;
        }
        if bytes > MAX_FRAME_BYTES {
            let resp =
                JsonRpcResponse::err(Value::Null, ERR_PARSE, "MCP 프레임이 1 MiB를 초과합니다.");
            write_response(&mut writer, &resp)?;
            break;
        }
        if frame.iter().all(u8::is_ascii_whitespace) {
            continue;
        }

        let req: JsonRpcRequest = match serde_json::from_slice(&frame) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("housekeeper-mcp: JSON 파싱 오류: {err}");
                let resp =
                    JsonRpcResponse::err(Value::Null, ERR_PARSE, format!("Parse error: {err}"));
                write_response(&mut writer, &resp)?;
                continue;
            }
        };

        // 알림(id 없음)에는 응답하지 않음
        let Some(id) = req.id else {
            continue;
        };

        let resp = dispatch_request(
            id,
            &req.method,
            req.params,
            server_cfg,
            &app_cfg,
            &mut plan_store,
        );
        write_response(&mut writer, &resp)?;
    }

    Ok(())
}

fn dispatch_request(
    id: Value,
    method: &str,
    params: Option<Value>,
    server_cfg: McpServerConfig,
    app_cfg: &AppConfig,
    plan_store: &mut PlanStore,
) -> JsonRpcResponse {
    match method {
        "initialize" => {
            let client_ver = params
                .as_ref()
                .and_then(|p| p.get("protocolVersion"))
                .and_then(Value::as_str)
                .unwrap_or(DEFAULT_VERSION);
            let negotiated = if SUPPORTED_VERSIONS.contains(&client_ver) {
                client_ver
            } else {
                DEFAULT_VERSION
            };
            JsonRpcResponse::ok(
                id,
                json!({
                    "protocolVersion": negotiated,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "subscribe": false, "listChanged": false }
                    },
                    "serverInfo": {
                        "name": "housekeeper",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
            )
        }
        "ping" => JsonRpcResponse::ok(id, json!({})),
        "tools/list" => {
            JsonRpcResponse::ok(id, handlers::tools_list_value(server_cfg.allow_delete))
        }
        "tools/call" => {
            let Some(p) = params else {
                return JsonRpcResponse::err(id, ERR_INVALID_PARAMS, "params가 필요합니다.");
            };
            let Some(tool_name) = p.get("name").and_then(Value::as_str) else {
                return JsonRpcResponse::err(id, ERR_INVALID_PARAMS, "name 파라미터가 필요합니다.");
            };
            let args = p.get("arguments").cloned().unwrap_or_else(|| json!({}));
            let res = handlers::handle_tool_call(tool_name, &args, server_cfg, app_cfg, plan_store);
            JsonRpcResponse::ok(id, res)
        }
        "resources/list" => JsonRpcResponse::ok(id, handlers::resources_list_value()),
        "resources/read" => {
            let Some(uri) = params
                .as_ref()
                .and_then(|p| p.get("uri"))
                .and_then(Value::as_str)
            else {
                return JsonRpcResponse::err(id, ERR_INVALID_PARAMS, "uri 파라미터가 필요합니다.");
            };
            match handlers::handle_resource_read(uri, app_cfg) {
                Ok(val) => JsonRpcResponse::ok(id, val),
                Err(msg) => JsonRpcResponse::err(id, ERR_INVALID_PARAMS, msg),
            }
        }
        _ => JsonRpcResponse::err(
            id,
            ERR_METHOD_NOT_FOUND,
            format!("지원하지 않는 메서드입니다: {method}"),
        ),
    }
}

fn write_response(writer: &mut impl Write, response: &JsonRpcResponse) -> io::Result<()> {
    serde_json::to_writer(&mut *writer, response)?;
    writer.write_all(b"\n")?;
    writer.flush()
}
