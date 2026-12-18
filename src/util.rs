//! Shared helpers: verbosity, subprocess capture (stdout of child processes
//! must never leak onto rpx's stdout, which belongs to the MCP server).

use std::io::Write;
use std::process::{Command, Output};

pub fn is_verbose() -> bool {
    std::env::var("RPX_VERBOSE").is_ok_and(|v| v == "1")
}

pub fn verbose_log(verbose: bool, msg: &str) {
    if verbose {
        eprintln!("rpx: {msg}");
    }
}

pub fn user_agent() -> String {
    format!("rpx/{} (rust; local)", env!("CARGO_PKG_VERSION"))
}

pub fn tail_lossy(bytes: &[u8], max: usize) -> String {
    let s = String::from_utf8_lossy(bytes);
    let s = s.trim();
    if s.len() > max {
        let start = s.len() - max;
        // Avoid slicing mid-char.
        let mut idx = start;
        while idx < s.len() && !s.is_char_boundary(idx) {
            idx += 1;
        }
        format!("...{}", &s[idx..])
    } else {
        s.to_string()
    }
}

fn program_name(cmd: &Command) -> String {
    cmd.get_program().to_string_lossy().into_owned()
}

/// Run a command capturing its output. If `verbose`, everything the child
/// printed is replayed to *our stderr* (never stdout).
pub fn run_capture(cmd: &mut Command, verbose: bool) -> Result<Output, String> {
    let what = program_name(cmd);
    let out = cmd
        .output()
        .map_err(|e| format!("failed to run `{what}`: {e} (is it installed and on PATH?)"))?;
    if verbose {
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(&out.stdout);
        let _ = err.write_all(&out.stderr);
    }
    Ok(out)
}

/// Like `run_capture`, but turns a non-zero exit into an error carrying the
/// child's stderr (tail), which is the useful diagnostic.
pub fn run_checked(cmd: &mut Command, verbose: bool, what: &str) -> Result<Output, String> {
    let out = run_capture(cmd, verbose)?;
    if !out.status.success() {
        let detail = tail_lossy(&out.stderr, 4000);
        let detail_out = tail_lossy(&out.stdout, 1000);
        let mut msg = format!("{what} failed with {}", out.status);
        if !detail.is_empty() {
            msg.push_str(&format!(":\n{detail}"));
        }
        if !detail_out.is_empty() {
            msg.push_str(&format!("\n(child stdout)\n{detail_out}"));
        }
        return Err(msg);
    }
    Ok(out)
}
