//! Fetching a source snapshot into the cache (`.crate` download or git clone).

use crate::util;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

fn staging_path(dest: &Path) -> PathBuf {
    // Keep the name short: on Windows every extra character counts toward
    // MAX_PATH once git appends `.git/objects/pack/pack-<sha>.keep`.
    // Per-process uniqueness suffices — callers remove leftovers first and
    // the per-entry lock serialises builders for the same dest.
    let name = format!(
        ".tmp-{}-{}",
        dest.file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "src".to_string()),
        std::process::id()
    );
    dest.with_file_name(name)
}

fn remove_if_exists(p: &Path) {
    if p.is_dir() {
        let _ = std::fs::remove_dir_all(p);
    } else if p.exists() {
        let _ = std::fs::remove_file(p);
    }
}

/// Move `src` to `dest` (same filesystem in our layouts), replacing `dest`.
pub fn move_dir(src: &Path, dest: &Path) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    remove_if_exists(dest);
    std::fs::rename(src, dest).map_err(|e| {
        format!(
            "cannot move fetched snapshot {} -> {}: {e}",
            src.display(),
            dest.display()
        )
    })
}

pub fn fetch_crates_snapshot(
    name: &str,
    version: &str,
    dest: &Path,
    verbose: bool,
) -> Result<(), String> {
    let url = format!("https://crates.io/api/v1/crates/{name}/{version}/download");
    let mut resp = ureq::get(&url)
        .header("User-Agent", util::user_agent())
        .call()
        .map_err(|e| format!("downloading {name} {version} from crates.io failed ({url}): {e}"))?;
    let bytes = resp
        .body_mut()
        .read_to_vec()
        .map_err(|e| format!("reading {name}-{version}.crate download failed: {e}"))?;

    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create cache dir {}: {e}", parent.display()))?;
    }
    let staging = staging_path(dest);
    remove_if_exists(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|e| format!("cannot create staging dir {}: {e}", staging.display()))?;

    let result = (|| -> Result<(), String> {
        let gz = flate2::read::GzDecoder::new(Cursor::new(bytes));
        let mut archive = tar::Archive::new(gz);
        archive
            .unpack(&staging)
            .map_err(|e| format!("extracting {name}-{version}.crate failed: {e}"))?;
        let expected = staging.join(format!("{name}-{version}"));
        let root = if expected.join("Cargo.toml").is_file() {
            expected
        } else if staging.join("Cargo.toml").is_file() {
            staging.clone()
        } else {
            return Err(format!(
                "unexpected .crate layout for {name}-{version}: no Cargo.toml at {} or {}",
                expected.display(),
                staging.display()
            ));
        };
        if verbose {
            eprintln!("rpx: fetched {name} {version} from crates.io");
        }
        move_dir(&root, dest)
    })();
    // On success the crate root was moved out of staging; remove leftovers.
    // On failure, clean the partial extraction too.
    remove_if_exists(&staging);
    result
}

fn git_clone(url: &str, dest: &Path, verbose: bool) -> Result<(), String> {
    let mut cmd = Command::new("git");
    cmd.arg("clone").arg(url).arg(dest);
    util::run_checked(&mut cmd, verbose, &format!("git clone {url}"))
        .map_err(|e| format!("{e} (cloning into {})", dest.display()))?;
    Ok(())
}

fn git_checkout_detached(dir: &Path, sha: &str, verbose: bool) -> Result<String, String> {
    let mut cmd = Command::new("git");
    cmd.arg("-C")
        .arg(dir)
        .arg("checkout")
        .arg("--detach")
        .arg(sha);
    util::run_checked(&mut cmd, verbose, &format!("git checkout {sha}"))
        .map_err(|e| format!("{e} (in {})", dir.display()))?;
    let mut cmd = Command::new("git");
    cmd.arg("-C").arg(dir).arg("rev-parse").arg("HEAD");
    let out = util::run_checked(&mut cmd, verbose, "git rev-parse")?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub fn fetch_git_snapshot(url: &str, sha: &str, dest: &Path, verbose: bool) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create cache dir {}: {e}", parent.display()))?;
    }
    let staging = staging_path(dest);
    remove_if_exists(&staging);
    let result = (|| -> Result<(), String> {
        git_clone(url, &staging, verbose)?;
        let head = git_checkout_detached(&staging, sha, verbose)?;
        if !head.eq_ignore_ascii_case(sha) {
            return Err(format!(
                "git checkout produced HEAD {head}, expected {sha} (in {})",
                staging.display()
            ));
        }
        move_dir(&staging, dest)
    })();
    if result.is_err() {
        remove_if_exists(&staging);
    }
    result
}

/// Clone `url` into a fresh staging dir under `staging_parent`, resolve
/// `rev` inside it (`rev-parse rev^{commit}`), and check that commit out.
/// Returns (full_sha, staging_dir); the caller moves/discards staging_dir.
pub fn clone_git_resolve_in(
    url: &str,
    rev: &str,
    staging_parent: &Path,
    verbose: bool,
) -> Result<(String, PathBuf), String> {
    std::fs::create_dir_all(staging_parent)
        .map_err(|e| format!("cannot create cache dir {}: {e}", staging_parent.display()))?;
    let dummy_dest = staging_parent.join("src");
    let staging = staging_path(&dummy_dest);
    remove_if_exists(&staging);
    let work = (|| -> Result<(String, PathBuf), String> {
        git_clone(url, &staging, verbose)?;
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&staging)
            .arg("rev-parse")
            .arg("--verify")
            .arg(format!("{rev}^{{commit}}"));
        let out =
            util::run_checked(&mut cmd, verbose, &format!("git rev-parse {rev}")).map_err(|e| {
                format!(
                    "{e} (resolving rev {rev:?} of {url} in a fresh clone; no such ref/short SHA?)"
                )
            })?;
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let head = git_checkout_detached(&staging, &sha, verbose)?;
        if !head.eq_ignore_ascii_case(&sha) {
            return Err(format!("checkout HEAD {head} != resolved {sha}"));
        }
        Ok((sha.to_lowercase(), staging.clone()))
    })();
    if work.is_err() {
        remove_if_exists(&staging);
    }
    work
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn staging_path_is_sibling_with_unique_suffix() {
        let s = staging_path(Path::new("/cache/git/x/abc/src"));
        assert!(s.starts_with("/cache/git/x/abc"), "{s:?}");
        assert!(s.to_string_lossy().contains(".tmp-"), "{s:?}");
    }
}
