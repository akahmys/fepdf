//! The binary a client starts, driven over stdio as a client drives it (AE-8a).
//!
//! **Every other test here calls the server in-process, and the binary answered nothing
//! past `initialize`.** `run_server` dropped the running service as soon as the handshake
//! returned, so the process exited; it served `tool_router()` alone, ten tools short of
//! `all_tools()`; and it wrote its greeting to stdout, which is the protocol. Nothing that
//! called `FepdfServer` directly could see any of the three.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use fepdf_mcp::FepdfServer;
use serde_json::{Value, json};

/// A running server and the lines it writes.
struct Client {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

impl Client {
    /// Starts the binary with `args` and completes the handshake.
    fn start(args: &[&str]) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_fepdf-mcp"))
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("the server starts");
        let stdin = child.stdin.take().expect("a stdin");
        let stdout = child.stdout.take().expect("a stdout");
        let (send, lines) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let mut client = Self { child, stdin, lines };
        client.request(
            1,
            "initialize",
            json!({"protocolVersion": "2025-06-18", "capabilities": {},
                   "clientInfo": {"name": "stdio_test", "version": "0"}}),
        );
        client.send(&json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        client
    }

    fn send(&mut self, message: &Value) {
        writeln!(self.stdin, "{message}").expect("the server reads");
        self.stdin.flush().expect("the server reads");
    }

    /// Sends request `id` and waits for its answer; every line before it must be JSON.
    fn request(&mut self, id: u64, method: &str, params: Value) -> Value {
        self.send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let line = self
                .lines
                .recv_timeout(Duration::from_secs(60))
                .unwrap_or_else(|_| panic!("no answer to {method}: the server stopped answering"));
            let message: Value = serde_json::from_str(&line)
                .unwrap_or_else(|_| panic!("stdout carried something not JSON-RPC: {line:?}"));
            if message["id"] == id {
                return message;
            }
        }
    }

    /// Calls `tool` and answers whether the call came back marked as an error.
    fn call(&mut self, id: u64, tool: &str, arguments: Value) -> bool {
        let answer = self.request(id, "tools/call", json!({"name": tool, "arguments": arguments}));
        answer["result"]["isError"] == true
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A root and a directory beside it, both empty, under the temporary directory.
fn scratch(name: &str) -> (PathBuf, PathBuf) {
    let base = std::env::temp_dir().join(format!("fepdf_stdio_{}_{name}", std::process::id()));
    let (root, outside) = (base.join("root"), base.join("outside"));
    for dir in [&root, &outside] {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).expect("a scratch directory");
    }
    (root, outside)
}

fn one_page() -> Vec<u8> {
    fepdf_fixtures::assemble(&[
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_string(),
    ])
}

fn rotation(input: &Path, output: &Path) -> Value {
    json!({"input_path": input, "output_path": output, "selection": "all", "angle": 90})
}

#[test]
fn the_binary_keeps_answering_and_serves_every_tool() {
    let (root, _) = scratch("serves");
    let mut client = Client::start(&["--root", root.to_str().expect("utf-8")]);
    let listed = client.request(2, "tools/list", json!({}));
    let served = listed["result"]["tools"].as_array().map_or(0, Vec::len);
    assert_eq!(served, FepdfServer::all_tools().list_all().len(), "{listed}");
}

#[test]
fn a_call_reaching_outside_the_root_is_refused_before_it_runs() {
    let (root, outside) = scratch("outside");
    let input = outside.join("in.pdf");
    std::fs::write(&input, one_page()).expect("written");
    let mut client = Client::start(&["--root", root.to_str().expect("utf-8")]);

    assert!(client.call(2, "rotate_pages", rotation(&input, &root.join("out.pdf"))));
    assert!(!root.join("out.pdf").exists(), "a refused call wrote its output");

    let inside = root.join("in.pdf");
    std::fs::write(&inside, one_page()).expect("written");
    assert!(client.call(3, "rotate_pages", rotation(&inside, &outside.join("out.pdf"))));
    assert!(!outside.join("out.pdf").exists(), "a refused call wrote outside the root");

    assert!(!client.call(4, "rotate_pages", rotation(&inside, &root.join("out.pdf"))));
    assert!(root.join("out.pdf").exists(), "an allowed call wrote nothing");
}

#[test]
fn an_existing_output_is_replaced_only_when_the_server_was_told_it_may() {
    let (root, _) = scratch("overwrite");
    let (input, output) = (root.join("in.pdf"), root.join("out.pdf"));
    std::fs::write(&input, one_page()).expect("written");
    std::fs::write(&output, b"kept").expect("written");
    let root_arg = root.to_str().expect("utf-8");

    let mut cautious = Client::start(&["--root", root_arg]);
    assert!(cautious.call(2, "rotate_pages", rotation(&input, &output)));
    assert_eq!(std::fs::read(&output).expect("read"), b"kept");

    let mut allowed = Client::start(&["--root", root_arg, "--overwrite"]);
    assert!(!allowed.call(2, "rotate_pages", rotation(&input, &output)));
    assert_ne!(std::fs::read(&output).expect("read"), b"kept");
}

#[test]
fn a_resource_outside_the_root_is_refused() {
    let (root, outside) = scratch("resource");
    let input = outside.join("in.pdf");
    std::fs::write(&input, one_page()).expect("written");
    let mut client = Client::start(&["--root", root.to_str().expect("utf-8")]);
    let uri = format!("pdf://local/{}/metadata", input.display());
    let answer = client.request(2, "resources/read", json!({"uri": uri}));
    assert!(answer.get("error").is_some(), "{answer}");
}
