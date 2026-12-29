#[cfg(feature = "mcp")]
mod mcp_tests {
    use serde_json::{Value, json};
    use std::fs;
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::fs::MetadataExt;
    use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
    use tempfile::TempDir;

    struct McpClient {
        child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
        next_id: u64,
    }

    impl McpClient {
        fn spawn(extra_args: &[&str]) -> Self {
            let bin = env!("CARGO_BIN_EXE_housekeeper");
            let mut cmd = Command::new(bin);
            cmd.arg("mcp")
                .args(extra_args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            let mut child = cmd.spawn().expect("housekeeper mcp 실행 실패");
            let stdin = child.stdin.take().unwrap();
            let stdout = BufReader::new(child.stdout.take().unwrap());
            Self {
                child,
                stdin,
                stdout,
                next_id: 1,
            }
        }

        fn request(&mut self, method: &str, params: Value) -> Value {
            let id = self.next_id;
            self.next_id += 1;
            let payload = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params
            });
            writeln!(self.stdin, "{payload}").unwrap();
            self.stdin.flush().unwrap();

            let mut line = String::new();
            let bytes = self.stdout.read_line(&mut line).unwrap();
            assert!(bytes > 0, "MCP 서버로부터 응답이 없습니다");
            let val: Value = serde_json::from_str(line.trim())
                .expect("stdout에 순수 JSON-RPC 프레임만 출력되어야 합니다");
            assert_eq!(val["jsonrpc"], "2.0");
            assert_eq!(val["id"], id);
            val
        }

        fn notify(&mut self, method: &str) {
            let payload = json!({
                "jsonrpc": "2.0",
                "method": method
            });
            writeln!(self.stdin, "{payload}").unwrap();
            self.stdin.flush().unwrap();
        }
    }

    impl Drop for McpClient {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[test]
    fn mcp_lifecycle_scan_inspect_and_hard_locks() {
        let tmp = TempDir::new().unwrap();
        let nm = tmp.path().join("app/node_modules");
        fs::create_dir_all(&nm).unwrap();
        fs::write(tmp.path().join("app/package-lock.json"), b"{}").unwrap();
        fs::write(nm.join("bundle.js"), vec![1u8; 8192]).unwrap();

        let mut client = McpClient::spawn(&[]);

        // 1. initialize
        let init = client.request(
            "initialize",
            json!({ "protocolVersion": "2025-03-26", "capabilities": {}, "clientInfo": { "name": "test", "version": "1.0" } }),
        );
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "housekeeper");
        client.notify("notifications/initialized");

        // 2. tools/list
        let tools = client.request("tools/list", json!({}));
        let names: Vec<&str> = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, vec!["scan_leaf_dirs", "inspect_dir"]);

        // 3. resources/read
        let res = client.request("resources/read", json!({ "uri": "housekeeper://rules" }));
        assert_eq!(res["result"]["contents"][0]["mimeType"], "application/json");

        // 4. scan_leaf_dirs
        let scan = client.request(
            "tools/call",
            json!({
                "name": "scan_leaf_dirs",
                "arguments": {
                    "path": tmp.path(),
                    "mode": "smart",
                    "min_size": "0"
                }
            }),
        );
        assert_eq!(scan["result"]["isError"], false);
        let entries = scan["result"]["structuredContent"]["entries"]
            .as_array()
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0]["risk_level"], "safe");

        // 5. inspect_dir
        let inspect = client.request(
            "tools/call",
            json!({
                "name": "inspect_dir",
                "arguments": { "path": nm, "top_files": 5 }
            }),
        );
        assert_eq!(inspect["result"]["isError"], false);
        assert_eq!(
            inspect["result"]["structuredContent"]["top_entries"][0]["name"],
            "bundle.js"
        );

        let denied_delete = client.request(
            "tools/call",
            json!({
                "name": "plan_delete",
                "arguments": { "paths": [nm] }
            }),
        );
        assert_eq!(denied_delete["result"]["isError"], true);
        assert!(nm.exists());

        let denied_execute = client.request(
            "tools/call",
            json!({
                "name": "execute_delete",
                "arguments": { "plan_id": "unissued", "confirm": true }
            }),
        );
        assert_eq!(denied_execute["result"]["isError"], true);
        assert!(
            denied_execute["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("--allow-delete")
        );

        let mut client = McpClient::spawn(&["--allow-delete"]);
        let tools = client.request("tools/list", json!({}));
        assert_eq!(tools["result"]["tools"][2]["name"], "plan_delete");
        assert_eq!(tools["result"]["tools"][3]["name"], "execute_delete");

        // 6. 삭제 기동에서도 별도 플래그가 없으면 permanent 삭제 계획은 거부된다.
        let denied_perm = client.request(
            "tools/call",
            json!({
                "name": "plan_delete",
                "arguments": { "paths": [nm], "method": "permanent" }
            }),
        );
        assert_eq!(denied_perm["result"]["isError"], true);

        // 7. 별도 플래그가 없으면 allow_protected 요청은 거부된다.
        let denied_prot = client.request(
            "tools/call",
            json!({
                "name": "plan_delete",
                "arguments": { "paths": [nm], "allow_protected": true }
            }),
        );
        assert_eq!(denied_prot["result"]["isError"], true);
    }

    #[test]
    fn mcp_two_phase_permanent_delete_and_replay_block() {
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("node_modules");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("a.bin"), vec![0u8; 4096]).unwrap();

        let mut client = McpClient::spawn(&["--allow-delete", "--allow-permanent"]);
        let _ = client.request("initialize", json!({ "protocolVersion": "2024-11-05" }));

        // 1단계: plan_delete
        let plan = client.request(
            "tools/call",
            json!({
                "name": "plan_delete",
                "arguments": { "paths": [target], "method": "permanent" }
            }),
        );
        assert_eq!(plan["result"]["isError"], false);
        let allocated_bytes = fs::metadata(target.join("a.bin")).unwrap().blocks() * 512;
        assert_eq!(
            plan["result"]["structuredContent"]["estimated_bytes"],
            allocated_bytes
        );
        assert_eq!(
            plan["result"]["structuredContent"]["estimated_bytes_incomplete"],
            false
        );
        let plan_id = plan["result"]["structuredContent"]["plan_id"]
            .as_str()
            .expect("plan_id 발급 필요")
            .to_string();
        // 계획 단계에서는 삭제되면 안 됨
        assert!(target.exists());

        // confirm: false인 경우 거부
        let no_confirm = client.request(
            "tools/call",
            json!({
                "name": "execute_delete",
                "arguments": { "plan_id": plan_id, "confirm": false }
            }),
        );
        assert_eq!(no_confirm["result"]["isError"], true);
        assert!(target.exists());

        // 2단계: execute_delete (confirm: true)
        let exec = client.request(
            "tools/call",
            json!({
                "name": "execute_delete",
                "arguments": { "plan_id": plan_id, "confirm": true }
            }),
        );
        assert_eq!(exec["result"]["isError"], false);
        assert_eq!(exec["result"]["structuredContent"]["succeeded"], 1);
        assert!(!target.exists());

        // 재전송(Replay) 차단: 같은 plan_id는 2번째 호출에서 반드시 거부
        let replay = client.request(
            "tools/call",
            json!({
                "name": "execute_delete",
                "arguments": { "plan_id": plan_id, "confirm": true }
            }),
        );
        assert_eq!(replay["result"]["isError"], true);
    }

    #[test]
    fn mcp_rejects_toctou_replacement_and_protected_ancestors() {
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("ephemeral_cache");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("old.bin"), b"old").unwrap();

        let mut client = McpClient::spawn(&["--allow-delete", "--allow-permanent"]);
        let _ = client.request("initialize", json!({ "protocolVersion": "2024-11-05" }));

        // 1. plan_delete 발급 후 대상 디렉토리를 새로 생성(inode 변경)
        let plan = client.request(
            "tools/call",
            json!({
                "name": "plan_delete",
                "arguments": { "paths": [target], "method": "permanent" }
            }),
        );
        let plan_id = plan["result"]["structuredContent"]["plan_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(
            plan["result"]["structuredContent"]["approved_identities"]
                .as_array()
                .unwrap()
                .len()
                == 1
        );

        fs::remove_dir_all(&target).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("new.bin"), b"keep").unwrap();

        // 2. execute_delete는 inode 불일치를 감지하고 거부해야 함
        let exec = client.request(
            "tools/call",
            json!({
                "name": "execute_delete",
                "arguments": { "plan_id": plan_id, "confirm": true }
            }),
        );
        assert_eq!(exec["result"]["isError"], false);
        assert_eq!(exec["result"]["structuredContent"]["succeeded"], 0);
        assert_eq!(exec["result"]["structuredContent"]["failed"], 1);
        assert!(target.join("new.bin").exists());

        // 3. $HOME의 상위 경로(/Users) 또는 홈 디렉토리는 무조건 거부
        if let Ok(home) = std::env::var("HOME") {
            let plan_home = client.request(
                "tools/call",
                json!({
                    "name": "plan_delete",
                    "arguments": { "paths": [home], "method": "permanent" }
                }),
            );
            assert!(plan_home["result"]["structuredContent"]["plan_id"].is_null());
            assert_eq!(
                plan_home["result"]["structuredContent"]["rejected"]
                    .as_array()
                    .unwrap()
                    .len(),
                1
            );
        }
    }
}
