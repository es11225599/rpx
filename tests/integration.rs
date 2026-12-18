use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn unique_temp_dir(label: &str) -> PathBuf {
    // Keep names short: deep cache paths under here must stay below
    // Windows MAX_PATH (cargo target dirs get long).
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("rpx-t-{label}-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run git");
    assert!(
        out.status.success(),
        "git {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn path_to_file_url(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    if s.len() >= 2 && &s[1..2] == ":" {
        format!("file:///{s}")
    } else if s.starts_with('/') {
        format!("file://{s}")
    } else {
        format!("file:///{s}")
    }
}

/// Create a local git repo holding the fixture crate; return (url_with_sha_rev, sha, repo_dir).
fn make_fixture_repo(base: &Path) -> (String, String, PathBuf) {
    let repo = base.join("fixture-repo");
    std::fs::create_dir_all(repo.join("src")).unwrap();
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/echo-server");
    std::fs::copy(fixture.join("Cargo.toml"), repo.join("Cargo.toml")).unwrap();
    std::fs::copy(fixture.join("src/main.rs"), repo.join("src/main.rs")).unwrap();
    run_git(&repo, &["init", "-q"]);
    run_git(&repo, &["config", "user.email", "rpx-test@example.invalid"]);
    run_git(&repo, &["config", "user.name", "rpx-test"]);
    run_git(&repo, &["add", "."]);
    run_git(&repo, &["commit", "-qm", "fixture"]);
    let out = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&repo)
        .output()
        .unwrap();
    let sha = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert_eq!(sha.len(), 40, "expected full sha, got {sha}");
    let url = path_to_file_url(&repo);
    (format!("{url}@{sha}"), sha, repo)
}

fn spawn_rpx(cache: &Path, spec: &str, server_args: &[&str]) -> Child {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rpx"));
    cmd.arg(spec)
        .env("RPX_CACHE_DIR", cache)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if !server_args.is_empty() {
        cmd.arg("--");
        cmd.args(server_args);
    }
    cmd.spawn().expect("spawn rpx")
}

fn run_rpx(cache: &Path, spec: &str, input: &str, server_args: &[&str]) -> Output {
    let mut child = spawn_rpx(cache, spec, server_args);
    if let Some(mut stdin) = child.stdin.take() {
        if !input.is_empty() {
            stdin.write_all(input.as_bytes()).unwrap();
        }
        drop(stdin);
    }
    child.wait_with_output().expect("wait rpx")
}

fn remove_dirs_named(root: &Path, name: &str) {
    let mut stack = vec![root.to_path_buf()];
    let mut found = Vec::new();
    while let Some(d) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                if e.file_name() == name {
                    found.push(p);
                } else {
                    stack.push(p);
                }
            }
        }
    }
    for d in found {
        std::fs::remove_dir_all(&d).ok();
    }
}

#[test]
fn version_flag_prints_crate_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_rpx"))
        .arg("--version")
        .output()
        .expect("run rpx --version");
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("rpx {}", env!("CARGO_PKG_VERSION"))
    );
}

#[test]
fn git_file_fixture_stdio_cache_hit_and_exit_code() {
    let base = unique_temp_dir("main");
    let cache = base.join("cache");
    let (spec, _sha, _repo) = make_fixture_repo(&base);

    // First run: cold cache, builds the fixture via a file:// git repo pinned by SHA.
    let out = run_rpx(&cache, &spec, "hello\nquit\n", &[]);
    assert!(
        out.status.success(),
        "first run failed status={:?} stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "echo:hello\n",
        "stdout must belong only to the server"
    );

    // Cache layout: artifact + meta.json somewhere under cache/git, snapshot under src/.
    let mut found_meta = false;
    let mut found_src = false;
    let mut stack = vec![cache.clone()];
    let mut exe_found = false;
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap().flatten() {
            let p = e.path();
            if e.file_name() == "meta.json" {
                found_meta = true;
            }
            if e.file_name() == "rpx-fixture-echo.exe" || e.file_name() == "rpx-fixture-echo" {
                if p.is_dir() {
                    // a target dir named like the bin shouldn't count; files only
                } else {
                    exe_found = true;
                }
            }
            if p.is_dir() {
                if e.file_name() == "src" && p.join("Cargo.toml").exists() {
                    found_src = true;
                }
                stack.push(p);
            }
        }
    }
    assert!(found_meta, "meta.json missing under cache");
    assert!(exe_found, "cached artifact binary missing");
    assert!(found_src, "snapshot src/ with Cargo.toml missing");

    // Prove a cache hit does not need cargo at all: remove the snapshot source.
    // cargo metadata/build would fail without it; a hit must still run.
    remove_dirs_named(&cache, "src");
    let out2 = run_rpx(
        &cache,
        &spec,
        "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\"}\nquit\n",
        &[],
    );
    assert!(
        out2.status.success(),
        "cache-hit run failed: {}",
        String::from_utf8_lossy(&out2.stderr)
    );
    let stdout2 = String::from_utf8_lossy(&out2.stdout).to_string();
    assert!(
        stdout2.contains("\"initialize\"") || stdout2.contains("rpx-fixture-echo"),
        "expected MCP initialize-ish response on stdout, got: {stdout2}"
    );
    assert!(
        stdout2.contains("\"jsonrpc\":\"2.0\""),
        "stdout must be clean JSON-RPC: {stdout2}"
    );

    // Server exit code is propagated, args after -- reach the server.
    let out3 = run_rpx(&cache, &spec, "", &["--exit-code=7"]);
    assert_eq!(
        out3.status.code(),
        Some(7),
        "stderr: {}",
        String::from_utf8_lossy(&out3.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out3.stdout), "exiting:7\n");

    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn git_file_fixture_short_sha_rev() {
    // A short SHA cannot be named by `git ls-remote`; rpx resolves it
    // inside a fresh clone (`rev-parse <rev>^{commit}`) and then uses the
    // full SHA for the cache entry.
    let base = unique_temp_dir("shortsha");
    let cache = base.join("cache");
    let (spec, sha, _repo) = make_fixture_repo(&base);
    let url = spec.rsplit_once('@').unwrap().0;
    let short_spec = format!("{url}@{}", &sha[..7]);
    let out = run_rpx(&cache, &short_spec, "short\nquit\n", &[]);
    assert!(
        out.status.success(),
        "short-sha run failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "echo:short\n");
    std::fs::remove_dir_all(&base).ok();
}

#[test]
fn git_file_fixture_parallel_cold_cache() {
    let base = unique_temp_dir("parallel");
    let cache = base.join("cache");
    let (spec, _sha, _repo) = make_fixture_repo(&base);

    let mut children = Vec::new();
    let mut stdins = Vec::new();
    for i in 0..2 {
        let mut child = spawn_rpx(&cache, &spec, &[]);
        let input = format!("parallel-{i}\nquit\n");
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(input.as_bytes()).unwrap();
        stdins.push(stdin);
        children.push(child);
    }
    drop(stdins);
    for (i, child) in children.into_iter().enumerate() {
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "parallel child {i} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("echo:parallel-{i}\n")
        );
    }
    std::fs::remove_dir_all(&base).ok();
}
