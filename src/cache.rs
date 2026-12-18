//! Cache layout, meta.json, and the per-entry lock.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub fn cache_root() -> PathBuf {
    let env_val = std::env::var("RPX_CACHE_DIR").ok();
    cache_root_from(env_val.as_deref(), dirs::cache_dir())
}

pub fn cache_root_from(env_val: Option<&str>, os_cache: Option<PathBuf>) -> PathBuf {
    if let Some(v) = env_val {
        if !v.trim().is_empty() {
            return PathBuf::from(v);
        }
    }
    match os_cache {
        Some(base) => base.join("rpx"),
        None => PathBuf::from(".cache").join("rpx"),
    }
}

/// FNV-1a 64-bit hash as 16 lowercase hex chars (stable across runs/platforms).
pub fn fnv1a64_hex(s: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn sanitize_component(c: &str) -> String {
    let mut out = String::with_capacity(c.len());
    for ch in c.chars() {
        if matches!(ch, '<' | '>' | '"' | ':' | '|' | '?' | '*') || ch.is_control() {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    if out == "." || out == ".." || out.is_empty() {
        out = "_".to_string();
    }
    out
}

/// Map a git URL to a `host/path` slug usable as cache directories, e.g.
/// `https://github.com/owner/repo.git` and `git@github.com:owner/repo.git`
/// both become `github.com/owner/repo`. `file://` URLs keep a `file` first
/// component so local paths cannot collide with remote hosts.
pub fn slugify_git_url(url: &str) -> PathBuf {
    let mut components: Vec<String> = Vec::new();
    let s = url.trim().trim_end_matches('/');
    if let Some(rest) = s.strip_prefix("git@") {
        let rest = match rest.find(':') {
            Some(i) => format!("{}/{}", &rest[..i], &rest[i + 1..]),
            None => rest.to_string(),
        };
        components = rest
            .split('/')
            .filter(|c| !c.is_empty())
            .map(sanitize_component)
            .collect();
    } else if let Some(scheme_end) = s.find("://") {
        let scheme = &s[..scheme_end];
        let rest = &s[scheme_end + 3..];
        // Strip userinfo from the authority component.
        let rest_owned: String = match rest.find('/') {
            Some(slash) => {
                let authority = &rest[..slash];
                let authority = match authority.rfind('@') {
                    Some(at) => &authority[at + 1..],
                    None => authority,
                };
                format!("{authority}{}", &rest[slash..])
            }
            None => match rest.rfind('@') {
                Some(at) => rest[at + 1..].to_string(),
                None => rest.to_string(),
            },
        };
        if scheme == "file" {
            // A file:// URL embeds an absolute local path; spelling it out
            // in the cache layout blows past Windows MAX_PATH and duplicates
            // the prefix. Use `file/<last-component>-<hash16(url)>` instead:
            // short, deterministic, and collision-safe for practical purposes.
            let leaf = rest_owned
                .split('/')
                .filter(|c| !c.is_empty())
                .map(sanitize_component)
                .next_back()
                .unwrap_or_else(|| "root".to_string());
            let leaf = leaf.strip_suffix(".git").unwrap_or(&leaf).to_string();
            let canon = s.strip_suffix(".git").unwrap_or(s);
            components.push("file".to_string());
            components.push(format!("{leaf}-{}", fnv1a64_hex(canon)));
            let mut out: PathBuf = components.iter().collect();
            // Strip a trailing .git already handled above; return directly
            // to avoid the generic .git stripping below mangling the hash.
            let _ = &mut out;
            return out;
        }
        components.extend(
            rest_owned
                .split('/')
                .filter(|c| !c.is_empty())
                .map(sanitize_component),
        );
    } else {
        components = s
            .split('/')
            .filter(|c| !c.is_empty())
            .map(sanitize_component)
            .collect();
    }
    if components.is_empty() {
        components.push("unknown".to_string());
    }
    if let Some(last) = components.last_mut() {
        if let Some(stripped) = last.strip_suffix(".git") {
            if !stripped.is_empty() {
                *last = stripped.to_string();
            }
        }
    }
    components.iter().collect()
}

pub fn artifact_file_name(bin: &str, is_windows: bool) -> String {
    if is_windows {
        format!("{bin}.exe")
    } else {
        bin.to_string()
    }
}

pub fn crates_entry_dir(root: &Path, name: &str, version: &str, triple: &str) -> PathBuf {
    root.join("crates").join(name).join(version).join(triple)
}

pub fn git_slug_dir(root: &Path, url: &str) -> PathBuf {
    let mut p = root.join("git");
    p.push(slugify_git_url(url));
    p
}

pub fn git_entry_dir(root: &Path, url: &str, sha: &str, triple: &str) -> PathBuf {
    git_slug_dir(root, url).join(sha).join(triple)
}

/// Snapshot source lives at `<version|sha>/src`, next to the per-triple
/// artifact directory, so artifacts can outlive the snapshot.
pub fn snapshot_dir_for_entry(entry_dir: &Path) -> PathBuf {
    match entry_dir.parent() {
        Some(parent) => parent.join("src"),
        None => entry_dir.join("src"),
    }
}

pub fn meta_path(entry_dir: &Path) -> PathBuf {
    entry_dir.join("meta.json")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CacheMeta {
    pub spec: String,
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_sha: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package: Option<String>,
    pub bin: String,
    pub target_triple: String,
    pub built_at: String,
}

pub fn read_meta(entry_dir: &Path) -> Option<CacheMeta> {
    let text = std::fs::read_to_string(meta_path(entry_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

pub fn write_meta(entry_dir: &Path, meta: &CacheMeta) -> Result<(), String> {
    std::fs::create_dir_all(entry_dir)
        .map_err(|e| format!("cannot create cache entry dir {}: {e}", entry_dir.display()))?;
    let text = serde_json::to_string_pretty(meta)
        .map_err(|e| format!("cannot serialize cache meta: {e}"))?;
    let tmp = entry_dir.join(format!("meta.json.tmp-{}", std::process::id()));
    std::fs::write(&tmp, text)
        .map_err(|e| format!("cannot write cache meta {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, meta_path(entry_dir)).map_err(|e| {
        format!(
            "cannot install cache meta {}: {e}",
            meta_path(entry_dir).display()
        )
    })
}

/// Returns the cached artifact if this entry is a valid hit for the requested
/// selectors. A hit requires meta.json + the artifact file; it never touches
/// cargo metadata or the snapshot source.
pub fn cached_artifact(
    entry_dir: &Path,
    requested_bin: Option<&str>,
    requested_package: Option<&str>,
) -> Option<PathBuf> {
    let meta = read_meta(entry_dir)?;
    if let Some(b) = requested_bin {
        if meta.bin != b {
            return None;
        }
    }
    if let Some(p) = requested_package {
        if meta.package.as_deref() != Some(p) {
            return None;
        }
    }
    let artifact = entry_dir.join(artifact_file_name(&meta.bin, cfg!(windows)));
    if artifact.is_file() {
        Some(artifact)
    } else {
        None
    }
}

pub fn format_rfc3339_utc(secs_since_epoch: u64) -> String {
    let days = (secs_since_epoch / 86_400) as i64;
    let rem = secs_since_epoch % 86_400;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Civil date from days (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

pub fn now_rfc3339_utc() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format_rfc3339_utc(secs)
}

pub struct EntryLock {
    path: PathBuf,
}

impl Drop for EntryLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Acquire the per-entry lock by atomically creating a lock directory.
/// Concurrent spinners wait (polling) until the holder releases it after
/// writing artifact + meta, then see a cache hit.
pub fn acquire_entry_lock(entry_dir: &Path, verbose: bool) -> Result<EntryLock, String> {
    let parent = entry_dir
        .parent()
        .ok_or_else(|| format!("cache entry dir {} has no parent", entry_dir.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("cannot create cache dir {}: {e}", parent.display()))?;
    let triple = entry_dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "entry".to_string());
    let lock_path = parent.join(format!("{triple}.lock"));
    let start = Instant::now();
    let timeout = Duration::from_secs(1800);
    let mut announced = false;
    loop {
        match std::fs::create_dir(&lock_path) {
            Ok(()) => return Ok(EntryLock { path: lock_path }),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                if !announced {
                    if verbose {
                        eprintln!(
                            "rpx: waiting for another rpx process building {} ({})",
                            parent.display(),
                            lock_path.display()
                        );
                    }
                    announced = true;
                }
                if start.elapsed() > timeout {
                    return Err(format!(
                        "timed out after {}s waiting for cache lock {} \
                         (a previous rpx may have been killed mid-build; remove that directory if so)",
                        timeout.as_secs(),
                        lock_path.display()
                    ));
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => {
                return Err(format!(
                    "cannot create cache lock {}: {e}",
                    lock_path.display()
                ))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_root_env_wins_and_os_fallback_appends_rpx() {
        assert_eq!(
            cache_root_from(Some("/tmp/my-cache"), Some(PathBuf::from("/os/cache"))),
            PathBuf::from("/tmp/my-cache")
        );
        assert_eq!(
            cache_root_from(None, Some(PathBuf::from("/os/cache"))),
            PathBuf::from("/os/cache/rpx")
        );
        assert_eq!(
            cache_root_from(Some(""), Some(PathBuf::from("/os/cache"))),
            PathBuf::from("/os/cache/rpx")
        );
        assert_eq!(cache_root_from(None, None), PathBuf::from(".cache/rpx"));
    }

    #[test]
    fn entry_paths_crates_vs_git() {
        let root = Path::new("/cache");
        assert_eq!(
            crates_entry_dir(root, "mcp-x", "0.1.0", "x86_64-unknown-linux-gnu"),
            Path::new("/cache/crates/mcp-x/0.1.0/x86_64-unknown-linux-gnu")
        );
        assert_eq!(
            git_entry_dir(
                root,
                "https://github.com/owner/repo.git",
                "abc123",
                "aarch64-apple-darwin"
            ),
            Path::new("/cache/git/github.com/owner/repo/abc123/aarch64-apple-darwin")
        );
    }

    #[test]
    fn slugify_git_urls() {
        let cases = [
            ("https://github.com/owner/repo.git", "github.com/owner/repo"),
            ("https://github.com/owner/repo", "github.com/owner/repo"),
            ("git@github.com:owner/repo.git", "github.com/owner/repo"),
            (
                "ssh://git@github.com/owner/repo.git",
                "github.com/owner/repo",
            ),
            (
                "https://user@github.com/owner/repo",
                "github.com/owner/repo",
            ),
        ];
        for (url, want) in cases {
            assert_eq!(slugify_git_url(url), PathBuf::from(want), "slug for {url}");
        }
    }

    #[test]
    fn slugify_file_urls_are_short_and_deterministic() {
        let a = slugify_git_url("file:///C:/Users/x/fixture-repo");
        let b = slugify_git_url("file:///C:/Users/x/fixture-repo");
        assert_eq!(a, b);
        let parts: Vec<&std::ffi::OsStr> = a.components().map(|c| c.as_os_str()).collect();
        assert_eq!(parts.len(), 2, "file slug must stay short: {a:?}");
        assert_eq!(parts[0], "file");
        let leaf = parts[1].to_string_lossy().into_owned();
        assert!(leaf.starts_with("fixture-repo-"), "leaf={leaf}");
        assert_eq!(leaf.len(), "fixture-repo-".len() + 16, "leaf={leaf}");
        // Different absolute paths with the same leaf must not collide.
        let c = slugify_git_url("file:///C:/Users/y/fixture-repo");
        assert_ne!(a, c);
        // Trailing .git / slash do not change identity of the repo leaf.
        assert_eq!(
            slugify_git_url("file:///tmp/fixture-repo.git/"),
            slugify_git_url("file:///tmp/fixture-repo")
        );
    }

    #[test]
    fn artifact_file_names() {
        assert_eq!(artifact_file_name("mcp-x", true), "mcp-x.exe");
        assert_eq!(artifact_file_name("mcp-x", false), "mcp-x");
    }

    #[test]
    fn snapshot_dir_is_sibling_src_of_entry() {
        assert_eq!(
            snapshot_dir_for_entry(Path::new(
                "/cache/crates/mcp-x/0.1.0/x86_64-unknown-linux-gnu"
            )),
            Path::new("/cache/crates/mcp-x/0.1.0/src")
        );
    }

    #[test]
    fn rfc3339_formatting() {
        assert_eq!(format_rfc3339_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(format_rfc3339_utc(1_735_689_600), "2025-01-01T00:00:00Z");
        assert_eq!(
            format_rfc3339_utc(1_735_689_600 + 3661),
            "2025-01-01T01:01:01Z"
        );
    }
}
