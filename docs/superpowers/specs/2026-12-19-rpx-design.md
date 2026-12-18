# rpx — Rust MCP Server Runner (like npx/bunx)

Status: approved by the owner, 2026-12-19
Language/stack: Rust (binary crate `rpx`), a single binary, no database/daemon.

## Intent

MCP hosts (Claude Code, Cursor, etc.) run MCP servers over stdio. Today Rust
servers must be installed manually (`cargo install`) per machine. `rpx` makes
that a single command, like `npx`/`bunx`:

Rename note: this project was previously named `rsx`; the owner renamed it to
`rpx` (Rust Package eXecute) following the `npx`/`bunx` pattern.

```json
{ "mcpServers": { "x": { "command": "rpx", "args": ["https://github.com/owner/mcp-server-x@v0.2.0"] } } }
```

## Supported input forms (owner decision)

```
rpx mcp-server-filesystem@0.1.0                                     # crates.io package
rpx mcp-server-filesystem@latest                                  # newest (stable) version
rpx https://github.com/owner/mcp-server-x@v0.2.0                  # repo link + tag
rpx https://github.com/owner/repo@<branch|sha>                    # branch/SHA
rpx git@github.com:owner/repo.git@v0.2.0                          # SSH (uses the user's key)
rpx owner/mcp-server-x@main                                       # shorthand -> github.com/owner/repo
rpx https://github.com/owner/repo --package mcp-x --bin mcp-x     # multi-binary workspace
rpx <spec> -- <server args>                                       # the rest is forwarded to the server
```

Parsing rules:

- A bare name (no `/`, no scheme) → crates.io; an exact `@<version>` or `@latest`.
  Version-requirement ranges (`^1`, `~1.2`) are out of MVP scope — MCP configs must be deterministic.
- Contains `://` or starts with `git@` → the git URL as-is.
- The `owner/repo[@rev]` form → rewritten to `https://github.com/owner/repo`.
- A git `@rev` may be a tag, branch, or SHA; it is always resolved to a definite commit SHA.
  Without `@rev` → the remote's default HEAD.
- `--bin <name>` and `--package <name>` are the only extra selectors in the MVP.

## Flow (one path for both sources)

1. **Parse the spec** → `Crates { name, version }` or `Git { url, rev }`.
2. **Resolve** — crates: the crates.io API (`max_stable_version` for `@latest`; a
   User-Agent header is required by crates.io policy). Git: `git ls-remote` to turn the rev into a SHA.
3. **Fetch a snapshot into the cache** — crates: download the `.crate` (tar.gz) from
   crates.io's download endpoint for the resolved version. Git: `git clone` then a detached SHA checkout.
4. **Pick the binary** — `cargo metadata --no-deps` on the snapshot; candidates are
   `bin` targets. If `--bin` is given, validate it exists. If `--package` is given, restrict
   to that package. If there is a single candidate → use it. If the package/crate name equals a
   bin name → use that. Otherwise error to stderr listing the candidates.
5. **Build once** — `cargo build --release` in the snapshot with `CARGO_TARGET_DIR` pointed
   at a per-entry build directory so the snapshot stays clean; add `--locked` only when
   the snapshot has a `Cargo.lock`. The resulting binary is copied out as the cache artifact.
6. **Execute** — spawn the artifact with stdin/stdout/stderr inherited; wait; propagate
   the exit code. On a cache hit, steps 2–5 are skipped entirely (no cargo).

## Cache

- Root: the `RPX_CACHE_DIR` env var when set; otherwise the standard OS cache dir + `rpx`
  (via the `dirs` crate: `%LOCALAPPDATA%\rpx` on Windows, `~/.cache/rpx` on Linux).
- Artifact entries:
  - crates: `crates/<name>/<version>/<target-triple>/<bin>[.exe]`
  - git: `git/<slug-host-path>/<sha>/<target-triple>/<bin>[.exe]`
- Each entry has a `meta.json`: original input spec, resolved version/SHA, bin name,
  target triple, build time.
- Source snapshots live in `src/`, separate from artifacts, so artifacts can stand alone.
- Per-entry locking (an atomic lock directory) so two MCP clients spawning at once
  on the first build don't race. An entry being built is waited on, then executed directly.
- The target triple is detected from the toolchain (`rustc -vV` host) — not a user argument in the MVP.

## stdio contract (critical for MCP)

- stdout belongs to the server **only** (JSON-RPC). All `rpx` diagnostics go to stderr.
- Silent by default on a cache hit. `RPX_VERBOSE=1` enables resolve/build logs on stderr.
- stdin, the environment, and the args after `--` are passed through as-is; the server's
  exit code becomes `rpx`'s exit code.

## Security (deliberate, documented)

Running a foreign repo/package means running a foreign `build.rs` — just like
`cargo install`/`npx`. The mitigations: no shell invocation (everything via arg arrays),
no PATH mutation, and the README recommends always pinning a version/tag/SHA in MCP configs.

## Module structure (suggested; the builder may adjust with a reason)

- `main` — CLI (clap), wiring
- `spec` — parse user input → source enum
- `resolve` — crates.io API + `git ls-remote`
- `fetch` — download/extract `.crate`, clone git
- `select` — `cargo metadata`, bin/package selection
- `cache` — path layout, meta.json, per-entry lock
- `build` — `cargo build --release`, copy the artifact
- `exec` — spawn stdio, propagate the exit code

Dependencies kept minimal where possible: `clap` (derive), `serde`/`serde_json`,
`ureq` (blocking, rustls), `flate2` + `tar`, `dirs`. System `git` and `cargo` are assumed
present (both are prerequisites for running a Rust server anyway).

## MVP non-goals

cargo-binstall-style prebuilt binaries (phase 2), non-Rust packages, a persistent daemon/server,
global PATH install, version-requirement ranges, subdirectory `--manifest-path`,
cache `prune`/`list` commands (phase 2).

## Testing

- Unit: parsing of all the spec forms above; clear parse failures; cache paths
  for crates vs git; bin selection from fixture metadata JSON
  (single bin, multiple bins + `--bin`, multiple bins with no valid selector → error).
- Integration: a small bin-crate fixture in a local git repo (`file://`) that performs a
  simple stdio exchange and a non-zero exit code; run through the built `rpx`
  binary, verify clean stdout, a second run from cache is faster/without cargo,
  and two parallel spawns on a cold cache don't corrupt each other.
- Real crates.io integration: marked ignore/manual in the suite, demonstrated once
  with a real small crate and recorded in the report.

## Definition of done (MVP)

1. `cargo test` green.
2. Recorded demos: (a) from crates.io, (b) from a local `file://` git repo,
   (c) from a small public GitHub repo — each running a fixture/real server
   until ready on stdio, proven by an MCP `initialize` message
   or equivalent fixture output.
3. README: installing `rpx`, MCP config examples for both sources, pinning security notes.
4. Changes to this spec only with a written reason in the report/PR.
