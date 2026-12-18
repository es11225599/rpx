//! Version/SHA resolution: crates.io API and `git ls-remote`.

use crate::util;
use std::process::Command;

pub fn parse_max_stable_version(json: &str) -> Result<String, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("invalid crates.io response: {e}"))?;
    // GET /api/v1/crates/<name> wraps the crate in {"crate": {...}}, while
    // the search endpoint returns flat crate objects. Accept both.
    let nested = v
        .get("crate")
        .and_then(|c| c.get("max_stable_version"))
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty());
    let flat = v
        .get("max_stable_version")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty());
    nested
        .or(flat)
        .map(|s| s.to_string())
        .ok_or_else(|| "crates.io returned no max_stable_version".to_string())
}

pub fn resolve_crates_latest(name: &str) -> Result<String, String> {
    let url = format!("https://crates.io/api/v1/crates/{name}");
    let mut resp = ureq::get(&url)
        .header("User-Agent", util::user_agent())
        .call()
        .map_err(|e| format!("crates.io lookup for {name:?} failed ({url}): {e}"))?;
    let bytes = resp
        .body_mut()
        .read_to_vec()
        .map_err(|e| format!("reading crates.io response for {name:?} failed: {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    parse_max_stable_version(&text).map_err(|e| format!("{e} for crate {name:?} ({url})"))
}

pub fn is_full_sha(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// Pick a SHA from `git ls-remote` output, preferring refs in the given
/// order (each entry is `"<sha>\t<ref>"`).
pub fn parse_ls_remote(output: &str, wanted_refs: &[impl AsRef<str>]) -> Option<String> {
    let mut found: Vec<(String, String)> = Vec::new();
    for line in output.lines() {
        let mut parts = line.split_whitespace();
        if let (Some(sha), Some(r)) = (parts.next(), parts.next()) {
            found.push((sha.to_string(), r.to_string()));
        }
    }
    for want in wanted_refs {
        for (sha, r) in &found {
            if r == want.as_ref() {
                return Some(sha.to_lowercase());
            }
        }
    }
    None
}

/// Resolve a git rev (tag/branch/`HEAD`, or a full SHA) to a definite commit
/// SHA. Returns `Ok(None)` when `ls-remote` cannot name it (e.g. a short
/// SHA); the caller then resolves inside a fresh clone.
pub fn resolve_git_sha(url: &str, rev: Option<&str>) -> Result<Option<String>, String> {
    if let Some(r) = rev {
        if is_full_sha(r) {
            return Ok(Some(r.to_lowercase()));
        }
    }
    let (patterns, wanted): (Vec<String>, Vec<String>) = match rev {
        None | Some("HEAD") => (vec!["HEAD".to_string()], vec!["HEAD".to_string()]),
        Some(r) => (
            vec![
                format!("refs/tags/{r}^{{}}"),
                format!("refs/tags/{r}"),
                format!("refs/heads/{r}"),
            ],
            vec![
                format!("refs/tags/{r}^{{}}"),
                format!("refs/tags/{r}"),
                format!("refs/heads/{r}"),
            ],
        ),
    };
    let mut cmd = Command::new("git");
    cmd.arg("ls-remote").arg(url).args(&patterns);
    let out =
        util::run_capture(&mut cmd, false).map_err(|e| format!("resolving rev for {url}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git ls-remote failed for {url}: {}",
            util::tail_lossy(&out.stderr, 2000)
        ));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(parse_ls_remote(&text, &wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn latest_parsing() {
        // Real GET /api/v1/crates/<name> shape: nested under "crate".
        let json = r#"{"crate":{"name":"x","max_stable_version":"1.2.3","max_version":"2.0.0-rc.1"},"versions":[]}"#;
        assert_eq!(parse_max_stable_version(json).unwrap(), "1.2.3");
        // Flat search-endpoint shape is also accepted.
        let flat = r#"{"name":"x","max_stable_version":"1.2.3","max_version":"2.0.0-rc.1"}"#;
        assert_eq!(parse_max_stable_version(flat).unwrap(), "1.2.3");
        assert!(parse_max_stable_version(r#"{"crate":{"max_stable_version":null}}"#).is_err());
        assert!(parse_max_stable_version(r#"{"max_stable_version":null}"#).is_err());
        assert!(parse_max_stable_version("not json").is_err());
    }

    #[test]
    fn full_sha_detection() {
        assert!(is_full_sha(&"a".repeat(40)));
        assert!(is_full_sha(&"0123456789abcdef".repeat(4)));
        assert!(!is_full_sha(&"a".repeat(39)));
        assert!(!is_full_sha("main"));
        assert!(!is_full_sha(&"g".repeat(40)));
    }

    #[test]
    fn ls_remote_prefers_peeled_tag_then_tag_then_branch() {
        let out = "1111\trefs/heads/main\n2222\trefs/tags/v1\n3333\trefs/tags/v1^{}\n";
        assert_eq!(
            parse_ls_remote(out, &["refs/tags/v1^{}", "refs/tags/v1", "refs/heads/v1"]).unwrap(),
            "3333"
        );
        let out2 = "1111\trefs/heads/main\n2222\trefs/tags/v1\n";
        assert_eq!(
            parse_ls_remote(out2, &["refs/tags/v1^{}", "refs/tags/v1", "refs/heads/v1"]).unwrap(),
            "2222"
        );
        assert_eq!(parse_ls_remote(out2, &["refs/heads/main"]).unwrap(), "1111");
        assert_eq!(parse_ls_remote("abc\tHEAD\n", &["HEAD"]).unwrap(), "abc");
        assert!(parse_ls_remote("", &["HEAD"]).is_none());
    }
}
