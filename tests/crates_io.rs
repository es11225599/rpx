//! Manual integration test against the real crates.io.
//!
//! Ignored by default because it needs network access and builds a real
//! crate. Run explicitly:
//!
//! ```sh
//! cargo test --test crates_io -- --ignored --nocapture
//! ```
//!
//! Demo recorded 2026-12-19 (Windows, rustc 1.94.0): `legume-mcp@0.7.3`
//! built from crates.io in ~34s and answered MCP `initialize` + `ping`
//! over stdio (`serverInfo.name == "legume"`, version `0.7.3`), exit 0.

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
#[ignore = "manual: requires network and builds a real crates.io crate; run with --ignored"]
fn crates_io_legume_mcp_initialize() {
    let cache = std::env::temp_dir().join(format!("rpx-t-crates-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    std::fs::create_dir_all(&cache).unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_rpx"))
        .args(["legume-mcp@0.7.3", "--", "mcp"])
        .env("RPX_CACHE_DIR", &cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rpx");

    let input = concat!(
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":",
        "{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{},",
        "\"clientInfo\":{\"name\":\"rpx-test\",\"version\":\"0.1.0\"}}}\n",
        "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
        "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\",\"params\":{}}\n",
    );
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    drop(stdin);

    let out = child.wait_with_output().expect("wait rpx");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        out.status.success(),
        "rpx failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        stdout.contains("\"serverInfo\"") && stdout.contains("\"legume\""),
        "expected MCP initialize response from legume, got stdout: {stdout}"
    );
    let _ = std::fs::remove_dir_all(&cache);
}
