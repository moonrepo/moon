//! `moon mcp` is a stdio MCP server, so it must exit once its client closes
//! stdin, which is how a client shuts down the server, even a client that
//! was killed and never sent a signal. Before the fix the server kept running
//! until it received a signal.
//!
//! It must also serve both modern clients (protocol `2026-07-28`), which send
//! `_meta` on every request, and legacy clients (protocol `2025-11-25` and
//! earlier, like VS Code), which open with an `initialize` handshake. Before
//! the fix legacy clients failed with "No handler is implemented for custom
//! requests".

use moon_test_utils::{MoonSandbox, create_empty_moon_sandbox};
use starbase_utils::json::serde_json::{self, Value, json};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(60);

fn create_workspace() -> MoonSandbox {
    let sandbox = create_empty_moon_sandbox();
    sandbox.create_file(".moon/workspace.yml", "projects:\n  - \"app\"\n");
    sandbox.create_file(
        "app/moon.yml",
        "tasks:\n  build:\n    command: \"echo build\"\n",
    );
    sandbox.enable_git();
    sandbox
}

/// Write stderr to a file instead of a pipe, so that reading it can't
/// block on a process that inherited the pipe and is still running.
fn log_path(sandbox: &MoonSandbox) -> PathBuf {
    sandbox.path().join("mcp.log")
}

fn read_log(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

fn spawn_mcp(sandbox: &MoonSandbox, stdin: Stdio, stdout: Stdio) -> Child {
    let log = File::create(log_path(sandbox)).expect("create log file");

    let mut cmd = Command::new(env!("CARGO_BIN_EXE_moon"));
    cmd.arg("mcp")
        .current_dir(sandbox.path())
        .stdin(stdin)
        .stdout(stdout)
        .stderr(Stdio::from(log));

    for (key, value) in &sandbox.settings.env {
        cmd.env(key, value);
    }

    cmd.spawn().expect("spawn moon mcp")
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn wait_for_exit(child: &mut Child, log: &Path, reason: &str) -> ExitStatus {
    let deadline = Instant::now() + TIMEOUT;

    loop {
        if let Some(status) = child.try_wait().expect("wait for moon mcp") {
            return status;
        }

        if Instant::now() > deadline {
            kill(child);

            panic!(
                "moon mcp did not exit within {}s after {reason}:\n{}",
                TIMEOUT.as_secs(),
                read_log(log)
            );
        }

        thread::sleep(Duration::from_millis(100));
    }
}

/// Send a `tools/list` request and wait for its response, which proves the
/// server is up and serving requests. Returns stdin, which is still open.
fn list_tools(child: &mut Child, log: &Path) -> ChildStdin {
    let mut stdin = child.stdin.take().expect("stdin");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

    stdin
        .write_all(
            concat!(
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":{"#,
                r#""io.modelcontextprotocol/protocolVersion":"2026-07-28","#,
                r#""io.modelcontextprotocol/clientCapabilities":{}}}}"#,
                "\n"
            )
            .as_bytes(),
        )
        .expect("write request");
    stdin.flush().expect("flush request");

    // Read in a thread, so that a server that never responds fails the test
    // instead of hanging it
    let (tx, rx) = mpsc::channel();

    thread::spawn(move || {
        let mut line = String::new();
        let _ = stdout.read_line(&mut line);
        let _ = tx.send(line);
    });

    let Ok(response) = rx.recv_timeout(TIMEOUT) else {
        kill(child);

        panic!(
            "moon mcp did not respond to tools/list within {}s:\n{}",
            TIMEOUT.as_secs(),
            read_log(log)
        );
    };

    assert!(
        response.contains(r#""result""#) && response.contains("get_projects"),
        "tools/list should list the tools, got: {response}\n{}",
        read_log(log)
    );

    stdin
}

#[test]
fn exits_when_stdin_is_already_closed() {
    let sandbox = create_workspace();
    let log = log_path(&sandbox);
    let mut child = spawn_mcp(&sandbox, Stdio::null(), Stdio::null());

    let status = wait_for_exit(&mut child, &log, "stdin was closed");

    assert!(
        status.success(),
        "moon mcp should exit 0 when stdin is closed, got {status:?}\n{}",
        read_log(&log)
    );
}

#[test]
fn exits_when_client_closes_stdin_after_a_request() {
    let sandbox = create_workspace();
    let log = log_path(&sandbox);
    let mut child = spawn_mcp(&sandbox, Stdio::piped(), Stdio::piped());

    let stdin = list_tools(&mut child, &log);

    // The client goes away
    drop(stdin);

    let status = wait_for_exit(&mut child, &log, "the client closed stdin");

    assert!(
        status.success(),
        "moon mcp should exit 0 when the client closes stdin, got {status:?}\n{}",
        read_log(&log)
    );
}

#[cfg(unix)]
#[test]
fn exits_on_signal_while_stdin_is_open() {
    let sandbox = create_workspace();
    let log = log_path(&sandbox);
    let mut child = spawn_mcp(&sandbox, Stdio::piped(), Stdio::piped());

    // Keep stdin open, so that only the signal can stop the server
    let _stdin = list_tools(&mut child, &log);

    let killed = Command::new("kill")
        .args(["-TERM", &child.id().to_string()])
        .status()
        .expect("kill");
    assert!(killed.success(), "failed to send SIGTERM to moon mcp");

    let status = wait_for_exit(&mut child, &log, "SIGTERM");

    assert!(
        status.success(),
        "moon mcp should exit 0 on SIGTERM, got {status:?}\n{}",
        read_log(&log)
    );
}

/// A client that sends JSON-RPC messages to `moon mcp` over stdio,
/// one per line, and reads its responses.
struct McpClient {
    child: Child,
    log: PathBuf,
    responses: Receiver<String>,
    stdin: ChildStdin,
}

impl McpClient {
    fn spawn(sandbox: &MoonSandbox) -> Self {
        let mut child = spawn_mcp(sandbox, Stdio::piped(), Stdio::piped());
        let stdin = child.stdin.take().expect("stdin");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));

        // Read in a thread, so that a server that never responds fails the
        // test instead of hanging it
        let (tx, responses) = mpsc::channel();

        thread::spawn(move || {
            loop {
                let mut line = String::new();

                if stdout.read_line(&mut line).unwrap_or(0) == 0 || tx.send(line).is_err() {
                    break;
                }
            }
        });

        Self {
            child,
            log: log_path(sandbox),
            responses,
            stdin,
        }
    }

    fn send(&mut self, message: Value) {
        writeln!(self.stdin, "{message}").expect("write message");
        self.stdin.flush().expect("flush message");
    }

    /// Send a request and return its response.
    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));

        let Ok(line) = self.responses.recv_timeout(TIMEOUT) else {
            kill(&mut self.child);

            panic!(
                "moon mcp did not respond to {method} within {}s:\n{}",
                TIMEOUT.as_secs(),
                read_log(&self.log)
            );
        };

        let response: Value = serde_json::from_str(&line).unwrap_or_else(|error| {
            panic!("invalid response to {method}: {error}\n{line}");
        });

        assert_eq!(response["id"], id, "response to {method} has the wrong id");

        response
    }

    /// Send a request and return its result, failing on an error.
    fn result(&mut self, id: u64, method: &str, params: Value) -> Value {
        let response = self.request(id, method, params);

        assert!(
            response.get("error").is_none(),
            "{method} should succeed, got: {response}\n{}",
            read_log(&self.log)
        );

        response["result"].clone()
    }

    /// Send a request and return its error, failing on a result.
    fn error(&mut self, id: u64, method: &str, params: Value) -> Value {
        let response = self.request(id, method, params);

        assert!(
            response.get("result").is_none(),
            "{method} should fail, got: {response}"
        );

        response["error"].clone()
    }

    fn initialize(&mut self, id: u64, protocol_version: &str) -> Value {
        self.result(
            id,
            "initialize",
            json!({
                "protocolVersion": protocol_version,
                "capabilities": {},
                "clientInfo": { "name": "test", "version": "1.0.0" }
            }),
        )
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        kill(&mut self.child);
    }
}

fn modern_meta() -> Value {
    json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    })
}

fn tool_names(result: &Value) -> Vec<&str> {
    result["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name"))
        .collect()
}

fn text_content(result: &Value) -> &str {
    result["content"][0]["text"].as_str().expect("text content")
}

fn supported_versions(error: &Value) -> Vec<&str> {
    error["data"]["supported"]
        .as_array()
        .expect("supported versions")
        .iter()
        .map(|version| version.as_str().expect("version"))
        .collect()
}

#[test]
fn serves_legacy_clients_that_initialize() {
    let sandbox = create_workspace();
    let mut client = McpClient::spawn(&sandbox);

    let result = client.initialize(1, "2025-11-25");

    assert_eq!(result["protocolVersion"], "2025-11-25");
    assert_eq!(result["serverInfo"]["name"], "moon_mcp_server");
    assert!(result["capabilities"]["tools"].is_object());

    client.send(json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));

    assert_eq!(
        client.result(2, "ping", json!({})),
        json!({ "resultType": "complete" })
    );

    let result = client.result(3, "tools/list", json!({}));

    assert!(tool_names(&result).contains(&"get_projects"));
    assert!(result.get("cacheScope").is_none());
    assert!(result.get("ttlMs").is_none());

    let result = client.result(
        4,
        "tools/call",
        json!({ "name": "get_project", "arguments": { "id": "app" } }),
    );

    assert!(!result["isError"].as_bool().unwrap_or_default());
    assert!(text_content(&result).contains(r#""id": "app""#));

    // Tool failures are results, like in the modern protocol
    let result = client.result(
        5,
        "tools/call",
        json!({ "name": "get_project", "arguments": { "id": "unknown" } }),
    );

    assert_eq!(result["isError"], true);

    // Without a name
    let error = client.error(6, "tools/call", json!({ "arguments": {} }));

    assert_eq!(error["code"], -32602);
}

#[test]
fn negotiates_legacy_protocol_versions() {
    let sandbox = create_workspace();
    let mut client = McpClient::spawn(&sandbox);

    for (id, requested, negotiated) in [
        (1, "2025-11-25", "2025-11-25"),
        (2, "2025-06-18", "2025-06-18"),
        (3, "2024-11-05", "2024-11-05"),
        // Unknown and modern versions fall back to the latest legacy version
        (4, "2099-01-01", "2025-11-25"),
        (5, "2026-07-28", "2025-11-25"),
    ] {
        assert_eq!(
            client.initialize(id, requested)["protocolVersion"],
            negotiated,
            "requested {requested}"
        );
    }
}

#[test]
fn serves_modern_clients_alongside_legacy_clients() {
    let sandbox = create_workspace();
    let mut client = McpClient::spawn(&sandbox);

    let result = client.result(1, "server/discover", json!({ "_meta": modern_meta() }));

    assert_eq!(result["supportedVersions"], json!(["2026-07-28"]));

    client.initialize(2, "2025-11-25");

    // Modern requests are still served after a legacy client initialized
    let result = client.result(3, "tools/list", json!({ "_meta": modern_meta() }));

    assert!(tool_names(&result).contains(&"get_projects"));
    assert_eq!(result["resultType"], "complete");
}

#[test]
fn rejects_requests_without_meta_before_initialize() {
    let sandbox = create_workspace();
    let mut client = McpClient::spawn(&sandbox);

    for (id, method) in [(1, "tools/list"), (2, "tools/call"), (3, "server/discover")] {
        let error = client.error(id, method, json!({}));

        assert_eq!(error["code"], -32602, "{method}");
        assert!(
            error["message"]
                .as_str()
                .unwrap()
                .contains("Missing required _meta"),
            "{method}: {error}"
        );
        assert_eq!(
            supported_versions(&error),
            [
                "2026-07-28",
                "2025-11-25",
                "2025-06-18",
                "2025-03-26",
                "2024-11-05"
            ],
            "{method}"
        );
    }

    // Initializing makes the server serve them as legacy requests
    client.initialize(4, "2025-11-25");

    assert!(tool_names(&client.result(5, "tools/list", json!({}))).contains(&"get_projects"));
}

#[test]
fn rejects_unknown_methods_with_supported_versions() {
    let sandbox = create_workspace();
    let mut client = McpClient::spawn(&sandbox);

    client.initialize(1, "2025-11-25");

    let error = client.error(2, "resources/list", json!({}));

    assert_eq!(error["code"], -32601);
    assert_eq!(
        error["message"],
        "Method 'resources/list' is not supported."
    );
    assert!(supported_versions(&error).contains(&"2025-11-25"));
}
