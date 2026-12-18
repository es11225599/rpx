//! Host triple detection and the one-time `cargo build --release`.

use crate::cache;
use crate::util;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn parse_host_triple(rustc_vv: &str) -> Option<String> {
    for line in rustc_vv.lines() {
        if let Some(rest) = line.strip_prefix("host:") {
            let t = rest.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    None
}

pub fn host_triple() -> Result<String, String> {
    let mut cmd = Command::new("rustc");
    cmd.arg("-vV");
    let out = util::run_capture(&mut cmd, false)
        .map_err(|e| format!("detecting target triple via rustc -vV: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "rustc -vV failed: {}",
            util::tail_lossy(&out.stderr, 2000)
        ));
    }
    parse_host_triple(&String::from_utf8_lossy(&out.stdout))
        .ok_or_else(|| "rustc -vV output contained no `host:` line".to_string())
}

/// `CARGO_TARGET_DIR` for an entry: `<version|sha>/target`, i.e. next to
/// the snapshot `src/` and *outside* the per-triple artifact directory.
/// Putting it inside `<triple>/` pushes deep Windows paths past MAX_PATH
/// (260) where `link.exe` fails with LNK1104 on build-script binaries;
/// the version/sha directory is still per-entry and keeps the snapshot clean.
pub fn cargo_target_dir(entry_dir: &Path) -> PathBuf {
    match entry_dir.parent() {
        Some(parent) => parent.join("target"),
        None => entry_dir.join("target"),
    }
}

pub fn build_artifact(
    snapshot: &Path,
    entry_dir: &Path,
    package: &str,
    bin: &str,
    verbose: bool,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(entry_dir)
        .map_err(|e| format!("cannot create entry dir {}: {e}", entry_dir.display()))?;
    let target_dir = cargo_target_dir(entry_dir);
    if let Some(parent) = target_dir.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let mut cmd = Command::new("cargo");
    cmd.arg("build")
        .arg("--release")
        .arg("--package")
        .arg(package)
        .arg("--bin")
        .arg(bin);
    if snapshot.join("Cargo.lock").is_file() {
        cmd.arg("--locked");
    }
    cmd.current_dir(snapshot)
        .env("CARGO_TARGET_DIR", &target_dir);
    util::run_checked(&mut cmd, verbose, "cargo build --release")
        .map_err(|e| format!("{e} (in {})", snapshot.display()))?;

    let file_name = cache::artifact_file_name(bin, cfg!(windows));
    let built = target_dir.join("release").join(&file_name);
    if !built.is_file() {
        return Err(format!(
            "cargo build succeeded but artifact not found at {}",
            built.display()
        ));
    }
    let dest = entry_dir.join(&file_name);
    let tmp = entry_dir.join(format!(".tmp-{file_name}-{}", std::process::id()));
    std::fs::copy(&built, &tmp).map_err(|e| {
        format!(
            "copying built artifact {} -> {} failed: {e}",
            built.display(),
            tmp.display()
        )
    })?;
    std::fs::rename(&tmp, &dest)
        .map_err(|e| format!("installing built artifact {} failed: {e}", dest.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755));
    }
    if verbose {
        eprintln!("rpx: built {package}:{bin} -> {}", dest.display());
    }
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cargo_target_dir_is_per_version_entry_not_per_triple() {
        assert_eq!(
            cargo_target_dir(Path::new(
                "/cache/git/github.com/o/r/abc123/x86_64-pc-windows-msvc"
            )),
            Path::new("/cache/git/github.com/o/r/abc123/target")
        );
    }

    #[test]
    fn parse_host_line() {
        let out = "rustc 1.94.0 (abc 2026-01-15)\nbinary: rustc\ncommit-hash: x\nhost: x86_64-pc-windows-msvc\nrelease: 1.94.0\n";
        assert_eq!(parse_host_triple(out).unwrap(), "x86_64-pc-windows-msvc");
        assert!(parse_host_triple("rustc 1.0\n").is_none());
    }
}
