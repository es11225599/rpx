use std::io::{BufRead, Write};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for a in &args {
        if let Some(code) = a.strip_prefix("--exit-code=") {
            let code: i32 = code.parse().unwrap_or(1);
            println!("exiting:{code}");
            let _ = std::io::stdout().flush();
            std::process::exit(code);
        }
    }
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => break,
        };
        if line == "quit" {
            break;
        }
        if line.contains("\"initialize\"") {
            // Canned-ish MCP initialize response with id 1 (demo input uses id 1).
            println!("{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":\"2024-11-05\",\"capabilities\":{{}},\"serverInfo\":{{\"name\":\"rpx-fixture-echo\",\"version\":\"0.1.0\"}}}}}}");
        } else if let Some(code) = line.strip_prefix("exit:") {
            let code: i32 = code.trim().parse().unwrap_or(1);
            println!("exiting:{code}");
            let _ = stdout.flush();
            std::process::exit(code);
        } else {
            println!("echo:{line}");
        }
        let _ = stdout.flush();
    }
}
