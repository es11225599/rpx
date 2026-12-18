mod build;
mod cache;
mod exec;
mod fetch;
mod resolve;
mod select;
mod spec;
mod util;

use clap::Parser;
use std::path::{Path, PathBuf};

#[derive(Debug, Parser)]
#[command(
    name = "rpx",
    version,
    about = "Run a Rust MCP server from crates.io or a git repository (like npx/bunx for MCP servers). \
             stdout belongs to the server; all rpx diagnostics go to stderr. \
             Set RPX_VERBOSE=1 for resolve/build logs, RPX_CACHE_DIR to override the cache location."
)]
struct Cli {
    /// Crate name (crates.io, optional @version/@latest) or git URL / owner/repo shorthand (optional @rev)
    #[arg(value_name = "SPEC", required = true)]
    spec: String,

    /// Only build/run this binary target
    #[arg(long = "bin", value_name = "NAME")]
    bin: Option<String>,

    /// Only consider bin targets of this package (workspaces)
    #[arg(long = "package", value_name = "NAME")]
    package: Option<String>,

    /// Arguments forwarded to the server (after `--`)
    #[arg(last = true, value_name = "ARGS")]
    args: Vec<String>,
}

struct EnsureParams {
    original_spec: String,
    source: String,
    resolved_version: Option<String>,
    resolved_sha: Option<String>,
    triple: String,
    bin_sel: Option<String>,
    package_sel: Option<String>,
    verbose: bool,
}

/// Return the cached artifact, building it (under the per-entry lock) on a miss.
fn ensure_artifact(
    entry_dir: &Path,
    snapshot_dir: &Path,
    params: &EnsureParams,
    fetch_snapshot: &dyn Fn() -> Result<(), String>,
) -> Result<PathBuf, String> {
    if let Some(art) = cache::cached_artifact(
        entry_dir,
        params.bin_sel.as_deref(),
        params.package_sel.as_deref(),
    ) {
        util::verbose_log(params.verbose, &format!("cache hit: {}", art.display()));
        return Ok(art);
    }

    let _lock = cache::acquire_entry_lock(entry_dir, params.verbose)?;

    // Another process may have finished while we waited for the lock.
    if let Some(art) = cache::cached_artifact(
        entry_dir,
        params.bin_sel.as_deref(),
        params.package_sel.as_deref(),
    ) {
        util::verbose_log(
            params.verbose,
            &format!("cache hit (built by another rpx): {}", art.display()),
        );
        return Ok(art);
    }

    if !snapshot_dir.join("Cargo.toml").is_file() {
        util::verbose_log(
            params.verbose,
            &format!("fetching snapshot into {}", snapshot_dir.display()),
        );
        fetch_snapshot()?;
    }

    let metadata = select::load_metadata(snapshot_dir, params.verbose)?;
    let selected = select::select_bin(
        &metadata,
        params.bin_sel.as_deref(),
        params.package_sel.as_deref(),
    )?;
    util::verbose_log(
        params.verbose,
        &format!(
            "selected bin {}:{}{}",
            selected.package,
            selected.bin,
            params
                .resolved_sha
                .as_deref()
                .map(|s| format!(" @ {s}"))
                .unwrap_or_default()
        ),
    );

    let artifact = build::build_artifact(
        snapshot_dir,
        entry_dir,
        &selected.package,
        &selected.bin,
        params.verbose,
    )?;

    let meta = cache::CacheMeta {
        spec: params.original_spec.clone(),
        source: params.source.clone(),
        resolved_version: params.resolved_version.clone(),
        resolved_sha: params.resolved_sha.clone(),
        package: Some(selected.package.clone()),
        bin: selected.bin.clone(),
        target_triple: params.triple.clone(),
        built_at: cache::now_rfc3339_utc(),
    };
    cache::write_meta(entry_dir, &meta)?;
    // `_lock` is released here, *before* the long-running server is spawned.
    Ok(artifact)
}

fn run(cli: Cli) -> Result<i32, String> {
    let verbose = util::is_verbose();
    let parsed = spec::parse_spec(&cli.spec)?;
    let triple = build::host_triple().map_err(|e| format!("{e} (cargo/rustc are required)"))?;
    let root = cache::cache_root();
    util::verbose_log(
        verbose,
        &format!(
            "spec={:?} cache={} triple={triple}",
            cli.spec,
            root.display()
        ),
    );

    let artifact = match parsed {
        spec::SourceSpec::Crates { name, version } => {
            let resolved = match &version {
                spec::VersionSpec::Exact(v) => v.clone(),
                spec::VersionSpec::Latest => {
                    let v = resolve::resolve_crates_latest(&name)?;
                    util::verbose_log(verbose, &format!("resolved {name}@latest -> {v}"));
                    v
                }
            };
            let entry_dir = cache::crates_entry_dir(&root, &name, &resolved, &triple);
            let snapshot_dir = cache::snapshot_dir_for_entry(&entry_dir);
            let params = EnsureParams {
                original_spec: cli.spec.clone(),
                source: "crates".to_string(),
                resolved_version: Some(resolved.clone()),
                resolved_sha: None,
                triple: triple.clone(),
                bin_sel: cli.bin.clone(),
                package_sel: cli.package.clone(),
                verbose,
            };
            ensure_artifact(&entry_dir, &snapshot_dir, &params, &|| {
                fetch::fetch_crates_snapshot(&name, &resolved, &snapshot_dir, verbose)
            })?
        }
        spec::SourceSpec::Git { url, rev } => {
            let resolved = resolve::resolve_git_sha(&url, rev.as_deref())?;
            match resolved {
                Some(sha) => {
                    util::verbose_log(verbose, &format!("resolved {} @ {:?} -> {sha}", url, rev));
                    let entry_dir = cache::git_entry_dir(&root, &url, &sha, &triple);
                    let snapshot_dir = cache::snapshot_dir_for_entry(&entry_dir);
                    let params = EnsureParams {
                        original_spec: cli.spec.clone(),
                        source: "git".to_string(),
                        resolved_version: None,
                        resolved_sha: Some(sha.clone()),
                        triple: triple.clone(),
                        bin_sel: cli.bin.clone(),
                        package_sel: cli.package.clone(),
                        verbose,
                    };
                    ensure_artifact(&entry_dir, &snapshot_dir, &params, &|| {
                        fetch::fetch_git_snapshot(&url, &sha, &snapshot_dir, verbose)
                    })?
                }
                None => {
                    // ls-remote could not name the rev (short SHA etc.):
                    // clone once, resolve inside the clone, then proceed.
                    let rev_str = rev.clone().ok_or_else(|| {
                        format!("could not resolve HEAD of {url} via git ls-remote")
                    })?;
                    let slug_dir = cache::git_slug_dir(&root, &url);
                    let (sha, staging) =
                        fetch::clone_git_resolve_in(&url, &rev_str, &slug_dir, verbose)?;
                    util::verbose_log(
                        verbose,
                        &format!("resolved {url} @ {rev_str:?} in clone -> {sha}"),
                    );
                    let entry_dir = cache::git_entry_dir(&root, &url, &sha, &triple);
                    let snapshot_dir = cache::snapshot_dir_for_entry(&entry_dir);
                    let params = EnsureParams {
                        original_spec: cli.spec.clone(),
                        source: "git".to_string(),
                        resolved_version: None,
                        resolved_sha: Some(sha.clone()),
                        triple: triple.clone(),
                        bin_sel: cli.bin.clone(),
                        package_sel: cli.package.clone(),
                        verbose,
                    };
                    let staging_for_fetch = staging.clone();
                    let snapshot_for_fetch = snapshot_dir.clone();
                    let result = ensure_artifact(&entry_dir, &snapshot_dir, &params, &|| {
                        fetch::move_dir(&staging_for_fetch, &snapshot_for_fetch)
                    });
                    // If the snapshot was already present (or the fetch ran
                    // and moved it), this is a no-op / cleanup of leftovers.
                    if staging.exists() {
                        let _ = std::fs::remove_dir_all(&staging);
                    }
                    result?
                }
            }
        }
    };

    exec::exec_artifact(&artifact, &cli.args)
}

fn main() {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => std::process::exit(code),
        Err(e) => {
            eprintln!("rpx: error: {e}");
            std::process::exit(1);
        }
    }
}
