# rpx — Rust MCP Server Runner (like npx/bunx)

`rpx` runs a Rust MCP server from crates.io or a git repo link with a single command — like `npx`/`bunx`, but for Rust servers. The binary is downloaded/cloned once into a local cache, built once (`cargo build --release`), and the artifact is then spawned with inherited stdio. Later runs go straight from the cache, without invoking cargo.

Prerequisites: `cargo`/`rustc` and `git` on `PATH`.

## Install

From crates.io:

```sh
cargo install rpx
```

From this repo's source (development):

```sh
cargo install --path .
```

or build manually and copy the binary to a directory on your `PATH`:

```sh
cargo build --release
# Windows: copy target\release\rpx.exe to a folder on PATH
# Linux/macOS: copy target/release/rpx to a folder on PATH
```

## Usage

```
rpx <spec> [--bin <name>] [--package <name>] [-- <server args>...]
```

Supported `<spec>` forms:

```sh
rpx mcp-server-filesystem@0.1.0                                     # crates.io crate, exact version
rpx mcp-server-filesystem@latest                                  # newest stable version on crates.io
rpx https://github.com/owner/mcp-server-x@v0.2.0                  # git repo + tag
rpx https://github.com/owner/repo@<branch|sha>                    # branch / SHA (always resolved to a definite commit SHA)
rpx git@github.com:owner/repo.git@v0.2.0                          # SSH (uses the user's key/agent)
rpx owner/mcp-server-x@main                                       # shorthand -> github.com/owner/mcp-server-x
rpx https://github.com/owner/repo --package mcp-x --bin mcp-x     # multi-binary workspace
rpx <spec> -- <server args>                                       # the rest is forwarded to the server
```

Notes:

- Without `@rev`, git uses the remote's default `HEAD`. `@rev` may be a tag, branch, or SHA; it is always resolved to a definite commit SHA before clone + detached checkout.
- Without `@version`, a bare crate name means `@latest`.
- Only exact versions (`0.1.0`) or `@latest` — version-requirement ranges (`^1`, `~1.2`) are deliberately unsupported in the MVP so MCP configs stay deterministic.
- When there is more than one bin and no selector matches (package name == bin name), `rpx` stops with an error listing the `package:bin` candidates. Use `--bin`/`--package` to choose.
- For local `file://` URLs whose path contains spaces, percent-encode the spaces (e.g. `My%20User`).

### stdio contract (important for MCP)

- **stdout belongs to the server only** (JSON-RPC). All `rpx` diagnostics go to stderr.
- Silent by default. Set `RPX_VERBOSE=1` for resolve/fetch/build logs on stderr.
- stdin, the environment, and the args after `--` are passed through as-is; the server's exit code becomes `rpx`'s exit code.

### MCP config example

Point it at a Rust MCP server, here `systemone-mcp` from its GitHub repo (pinned to a tag):

```json
{
  "mcpServers": {
    "systemone": {
      "command": "rpx",
      "args": ["https://github.com/es11225599/systemone-mcp@v0.1.1"]
    }
  }
}
```

The same spec works with any other source form above, e.g. a crates.io package (`"args": ["some-mcp-crate@0.1.0", "--", "mcp"]`) or a local path (`"args": ["file:///path/to/repo@<sha>"]`).

## Cache

- Root: the `RPX_CACHE_DIR` env var when set; otherwise the standard OS cache dir + `rpx` (via the `dirs` crate: `%LOCALAPPDATA%\rpx` on Windows, `~/.cache/rpx` on Linux).
- Artifact:
  - crates: `crates/<name>/<version>/<target-triple>/<bin>[.exe]`
  - git: `git/<slug-host-path>/<sha>/<target-triple>/<bin>[.exe]` (for `file://`, the slug is compacted to `file/<dir-name>-<hash>` so Windows paths stay under the MAX_PATH limit)
- Source snapshots live in `src/` (next to the artifact directory) so artifacts can stand alone on a cache hit.
- Each entry has a `meta.json`: original spec, resolved version/SHA, selected package & bin, target triple, build time.
- Per-entry locking (an atomic lock directory) so two MCP clients spawning at once on the first build don't race; waiters exec as soon as the build finishes. The lock is released **before** the server is spawned.
- The cargo build directory lives at `<version|sha>/target`, not inside the snapshot.

> **Windows / MAX_PATH:** `link.exe` (MSVC) is not long-path aware. If you hit `LNK1104: cannot open file ...` on a deeply nested repo path, set `RPX_CACHE_DIR` to a short directory (e.g. `C:\rpx-cache`) and retry.

## Security — read this

Running a foreign repo/package means running a foreign `build.rs` — just like `cargo install`/`npx`, foreign code executes on your machine during the build. `rpx`'s mitigations are limited to: no shell invocation (all subprocesses via arg arrays), and no `PATH` mutation.

**So always pin an exact version/tag/SHA in MCP configs.** Avoid `@latest` and `@<branch>` for servers you don't fully trust: both are mutable — what gets built can change between runs without a config change. Safe examples: `legume-mcp@0.7.3`, `.../repo@v0.5.1`, `.../repo@<40-char-sha>`.

The cache is local per machine and unsigned; don't share cache directories between people.

## MVP limitations

- Only exact versions / `@latest` (crates) and tag/branch/SHA (git); no version-requirement ranges.
- The target triple is always the host's (`rustc -vV`), never a user argument. No prebuilt binaries (cargo-binstall style) — everything is built from source.
- The only extra selectors are `--bin` and `--package`; no subdirectory `--manifest-path`.
- No cache `prune`/`list` commands and no persistent daemon (phase 2).
- On a cache hit with an exact version/SHA, cargo (and for a full SHA also git) is not invoked at all. For `@latest`/branch/tag, one resolve call (crates.io API / `git ls-remote`) is still needed to know which version/SHA to look up in the cache — after that, no cargo.

## Development

```sh
cargo test                                        # unit + integration tests against a local file:// git fixture
cargo test --test crates_io -- --ignored --nocapture   # manual: real crates.io demo (needs network)
```

Full design: [`docs/superpowers/specs/2026-12-19-rpx-design.md`](docs/superpowers/specs/2026-12-19-rpx-design.md).

## Releasing

Releases are automated by [`.github/workflows/publish.yml`](.github/workflows/publish.yml).

One-time setup: create a crates.io API token and add it as the `CARGO_REGISTRY_TOKEN`
secret under *Settings → Secrets and variables → Actions* in the GitHub repository.
The workflow also uses the built-in `GITHUB_TOKEN` (with `contents: write`) to push the
version bump, the tag, and the GitHub Release.

To release, go to *Actions → publish → Run workflow* on `main` and choose:

- `bump`: `none`, `patch`, `minor`, or `major` (default `none`).
- `dry_run`: keep it enabled (the default) for a first check.

A dry run runs the tests, `cargo publish --dry-run`, and prints the version that would
be released, but changes nothing: no commit, push, tag, release, or publish.

With `dry_run` disabled the workflow:

1. Checks out `main` with full history (cloned with plain git: the repository uses the SHA-256 object format, which `actions/checkout` does not support yet — [actions/checkout#1843](https://github.com/actions/checkout/issues/1843)).
2. If `bump` is not `none`, installs `cargo-edit`, runs `cargo set-version --bump <bump>`
   (updating `Cargo.toml` and `Cargo.lock`), commits as `github-actions[bot]` with
   `chore: release vX.Y.Z`, and pushes the commit to `main`.
3. Runs `cargo test --locked` and `cargo publish --locked --dry-run`.
4. Publishes to crates.io with `cargo publish --locked`.
5. Only after a successful publish: creates and pushes the `vX.Y.Z` tag if it does not
   exist, then creates a GitHub Release with generated notes (skipped if it already
   exists).

Because the bump commit is pushed before publishing and the tag/release are created
after it, a failed publish never leaves a tag or release for an unpublished version.

Pushing a `v*` tag directly still works as the "publish an existing tag" path: it skips
the bump and publishes that tag's version (the workflow fails if the tag does not match
`v<crate version>`), creating the GitHub Release only if it is missing. Note that a tag
pushed by the workflow with `GITHUB_TOKEN` does not trigger other workflows; the publish
and release happen in the same job.

`v0.1.0` is the first release: run the workflow with `bump = none` to publish the
current version. The `CARGO_REGISTRY_TOKEN` secret is required for any real publish;
dry runs work without it.
