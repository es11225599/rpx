//! Parsing of the user-supplied spec string into a source.

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionSpec {
    Latest,
    Exact(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceSpec {
    Crates { name: String, version: VersionSpec },
    Git { url: String, rev: Option<String> },
}

fn valid_crate_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_exact_version(v: &str) -> bool {
    // Exact versions only: no range operators (^ ~ > < = * ,), no spaces.
    !v.is_empty()
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+' | '_'))
        && v.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
}

fn valid_rev(rev: &str) -> bool {
    !rev.is_empty()
        && !rev.starts_with('-')
        && !rev.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn split_git_rev(s: &str) -> (&str, Option<String>) {
    // Find where the path portion starts; the first '@' at/after it separates
    // the rev. This skips userinfo ('https://user@host/...', 'git@host:...').
    let search_start = if let Some(stripped) = s.strip_prefix("git@") {
        // byte offset of ':' in the remainder, +1
        match stripped.find(':') {
            Some(i) => "git@".len() + i + 1,
            None => s.len(),
        }
    } else if let Some(scheme_end) = s.find("://") {
        let after_scheme = scheme_end + 3;
        match s[after_scheme..].find('/') {
            Some(i) => after_scheme + i,
            None => s.len(),
        }
    } else {
        0
    };
    match s[search_start..].find('@') {
        Some(i) => {
            let at = search_start + i;
            (&s[..at], Some(s[at + 1..].to_string()))
        }
        None => (s, None),
    }
}

pub fn parse_spec(input: &str) -> Result<SourceSpec, String> {
    let s = input.trim();
    if s.is_empty() {
        return Err("empty spec: expected a crates.io crate name or a git URL".to_string());
    }
    if s.chars().any(|c| c.is_whitespace()) {
        return Err(format!(
            "invalid spec {s:?}: whitespace is not allowed (quote/encode the spec, server arguments go after --)"
        ));
    }
    if s.starts_with('-') {
        return Err(format!("invalid spec {s:?}: must not start with '-'"));
    }

    let is_git_url = s.contains("://") || s.starts_with("git@");
    if is_git_url {
        let (url, rev) = split_git_rev(s);
        if url.is_empty() {
            return Err(format!("invalid git spec {s:?}: empty repository URL"));
        }
        if let Some(r) = &rev {
            if !valid_rev(r) {
                return Err(format!(
                    "invalid git revision {r:?} in {s:?}: empty or unsafe revision"
                ));
            }
        }
        return Ok(SourceSpec::Git {
            url: url.to_string(),
            rev,
        });
    }

    if let Some(slash) = s.find('/') {
        // Shorthand owner/repo[@rev] -> https://github.com/owner/repo
        let owner = &s[..slash];
        let rest = &s[slash + 1..];
        let (repo, rev) = match rest.find('@') {
            Some(at) => (&rest[..at], Some(rest[at + 1..].to_string())),
            None => (rest, None),
        };
        let valid_owner = !owner.is_empty()
            && owner
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
            && owner
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());
        let valid_repo = !repo.is_empty()
            && repo != "."
            && repo != ".."
            && !repo.contains('/')
            && repo
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_'));
        if !valid_owner || !valid_repo {
            return Err(format!(
                "invalid shorthand {s:?}: expected owner/repo[@rev] for github.com, \
                 a crates.io name without '/', or a full git URL"
            ));
        }
        if let Some(r) = &rev {
            if !valid_rev(r) {
                return Err(format!(
                    "invalid git revision {r:?} in {s:?}: empty or unsafe revision"
                ));
            }
        }
        return Ok(SourceSpec::Git {
            url: format!("https://github.com/{owner}/{repo}"),
            rev,
        });
    }

    // Plain crates.io name, optionally @version / @latest.
    let (name, version) = match s.find('@') {
        Some(at) => {
            let v = &s[at + 1..];
            if v.is_empty() {
                return Err(format!("invalid spec {s:?}: empty version after '@'"));
            }
            if v == "latest" {
                (&s[..at], VersionSpec::Latest)
            } else if valid_exact_version(v) {
                (&s[..at], VersionSpec::Exact(v.to_string()))
            } else {
                return Err(format!(
                    "invalid version {v:?} in {s:?}: only an exact version (e.g. 0.1.0) \
                     or @latest is supported; version ranges (^, ~, *, ...) are not supported in rpx MVP"
                ));
            }
        }
        None => (s, VersionSpec::Latest),
    };
    if !valid_crate_name(name) {
        return Err(format!(
            "invalid crates.io name {name:?}: expected [A-Za-z0-9_-]+ (a name containing '/' is treated as a git shorthand)"
        ));
    }
    Ok(SourceSpec::Crates {
        name: name.to_string(),
        version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crates_exact_version() {
        assert_eq!(
            parse_spec("mcp-server-filesystem@0.1.0").unwrap(),
            SourceSpec::Crates {
                name: "mcp-server-filesystem".into(),
                version: VersionSpec::Exact("0.1.0".into()),
            }
        );
    }

    #[test]
    fn crates_latest_and_bare_name() {
        let want = SourceSpec::Crates {
            name: "mcp-server-filesystem".into(),
            version: VersionSpec::Latest,
        };
        assert_eq!(parse_spec("mcp-server-filesystem@latest").unwrap(), want);
        assert_eq!(parse_spec("mcp-server-filesystem").unwrap(), want);
    }

    #[test]
    fn git_https_with_tag() {
        assert_eq!(
            parse_spec("https://github.com/owner/mcp-server-x@v0.2.0").unwrap(),
            SourceSpec::Git {
                url: "https://github.com/owner/mcp-server-x".into(),
                rev: Some("v0.2.0".into()),
            }
        );
    }

    #[test]
    fn git_https_with_branch_and_no_rev() {
        assert_eq!(
            parse_spec("https://github.com/owner/repo@main").unwrap(),
            SourceSpec::Git {
                url: "https://github.com/owner/repo".into(),
                rev: Some("main".into()),
            }
        );
        assert_eq!(
            parse_spec("https://github.com/owner/repo").unwrap(),
            SourceSpec::Git {
                url: "https://github.com/owner/repo".into(),
                rev: None,
            }
        );
    }

    #[test]
    fn git_ssh_with_tag() {
        assert_eq!(
            parse_spec("git@github.com:owner/repo.git@v0.2.0").unwrap(),
            SourceSpec::Git {
                url: "git@github.com:owner/repo.git".into(),
                rev: Some("v0.2.0".into()),
            }
        );
    }

    #[test]
    fn git_https_with_userinfo_does_not_split_rev_at_userinfo() {
        assert_eq!(
            parse_spec("https://user@github.com/owner/repo@main").unwrap(),
            SourceSpec::Git {
                url: "https://user@github.com/owner/repo".into(),
                rev: Some("main".into()),
            }
        );
    }

    #[test]
    fn git_file_url_with_sha() {
        let sha = "a".repeat(40);
        assert_eq!(
            parse_spec(&format!("file:///tmp/fixture-repo@{sha}")).unwrap(),
            SourceSpec::Git {
                url: "file:///tmp/fixture-repo".into(),
                rev: Some(sha),
            }
        );
    }

    #[test]
    fn shorthand_owner_repo_and_rev() {
        assert_eq!(
            parse_spec("owner/mcp-server-x@main").unwrap(),
            SourceSpec::Git {
                url: "https://github.com/owner/mcp-server-x".into(),
                rev: Some("main".into()),
            }
        );
        assert_eq!(
            parse_spec("owner/mcp-server-x").unwrap(),
            SourceSpec::Git {
                url: "https://github.com/owner/mcp-server-x".into(),
                rev: None,
            }
        );
    }

    #[test]
    fn shorthand_rev_may_contain_slash() {
        assert_eq!(
            parse_spec("owner/repo@feature/readme").unwrap(),
            SourceSpec::Git {
                url: "https://github.com/owner/repo".into(),
                rev: Some("feature/readme".into()),
            }
        );
    }

    #[test]
    fn parse_errors_are_clear() {
        for bad in [
            "",
            "   ",
            "@0.1.0",
            "crate@",
            "crate@^1.0",
            "crate@~1.2",
            "crate@*",
            "crate with space",
            "owner/",
            "/repo",
            "a/b/c",
            "https://github.com/owner/repo@",
            "owner/repo@",
            "-owner/repo",
            "owner/repo@-evil",
            "./local/path",
        ] {
            assert!(
                parse_spec(bad).is_err(),
                "expected error for {bad:?}, got {:?}",
                parse_spec(bad)
            );
        }
    }
}
