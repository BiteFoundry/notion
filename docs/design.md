# `notion` Engineering Design

This document describes the architecture, verified runtime invariants, core design tradeoffs, explicit non-goals, security and privacy model, and terminal compatibility contract of `@bitefoundry/notion` (`BiteFoundry/notion`).

---

## 1. Architecture Overview

`notion` compiles into a single native binary (`notion-cli`) that shares one authentication layer, one Notion API v1 client, one workspace-scoped SQLite WAL + FTS5 local cache, and one background sync engine (in-process or via an optional single-instance IPC daemon) across four user and agent interfaces: interactive TUI, scriptable CLI, local Axum HTTP JSON API (`127.0.0.1:8791`), and stdio JSON-RPC 2.0 MCP server.

```mermaid
flowchart LR
    subgraph Auth["Auth & Profiles (src/auth.rs, src/config.rs)"]
        KR["OS Keychain (keyring)<br/>Windows / macOS / Linux"]
        TOK["Internal Integration Token<br/>(ntn_... / secret_...)"]
        OAUTH["Public OAuth 2.0<br/>Loopback (--oauth)"]
        WS["Multi-Workspace Profiles<br/>(config.toml / --workspace)"]
    end

    subgraph Cloud["Notion Cloud"]
        API_UP["Notion REST API v1<br/>(2022-06-28: Search, Pages,<br/>Blocks, Databases, Comments, Users)"]
        MEDIA["Notion-Hosted & External Media<br/>(Images, Files, PDFs)"]
    end

    subgraph Core["Local Core (Single Binary)"]
        HTTP["reqwest + rustls<br/>(Mozilla + OS Roots /<br/>NOTION_EXTRA_CA_PEM)"]
        SYNC["Sync Engine & Optional IPC Daemon<br/>(src/sync.rs, src/daemon.rs)<br/>Incremental Search + FocusTarget Polling"]
        DB[("SQLite WAL + FTS5 (cache.db)<br/>trigram / unicode61 + Korean LIKE fallback<br/>pages, databases, blocks, comments")]
    end

    subgraph Surfaces["4-in-1 Interfaces"]
        TUI["Interactive TUI (src/tui.rs, src/ui/)<br/>Ratatui 0.30 + bitefoundry-tui-chrome"]
        CLI["Scriptable CLI (src/cli/)<br/>--json / -p --print / --pager"]
        API["Local HTTP API (src/serve.rs)<br/>Axum 0.8 on 127.0.0.1:8791"]
        MCP["MCP Server (src/mcp.rs)<br/>stdio JSON-RPC 2.0 (20 tools)"]
    end

    TOK --> KR
    OAUTH --> KR
    WS --> KR
    KR --> HTTP
    HTTP <--> API_UP
    HTTP <--> MEDIA
    HTTP <--> SYNC
    SYNC <--> DB
    DB <--> TUI
    DB <--> CLI
    DB <--> API
    DB <--> MCP
    SYNC --> TUI
    SYNC --> API
```

---

## 2. Measured Footprint & Performance Characteristics

All claims below separate **code-verified invariants** (enforced in unit tests) from **reproducible local measurements** (no fabricated benchmark numbers).

### Verified Runtime & Rendering Invariants

- **Zero-wakeup idle loop (`0.0%` steady-state idle UI CPU)**:
  - Terminal input is read on a dedicated OS-blocking `EventReader` (`bitefoundry_tui_chrome::EventReader`, `src/tui.rs`) rather than polling crossterm on a fixed timer.
  - `next_ui_deadline(app, ui, now)` returns `None` whenever no transient spinner (`app.syncing`, `ui.poll_retrying`, running tasks, or in-flight inline-editor sync), toast expiry, or `which-key` leader timeout is active, allowing `tokio::select!` to block indefinitely until the next terminal or sync event. Verified by `tui::tests::next_ui_deadline_returns_none_when_idle_and_earliest_when_active`.
- **Incremental per-block render cache (`FxHashMap` + `prefix_sums` + `SmallVec`)**:
  - `src/ui/notion_view/cache.rs` maintains a thread-local `BlockRenderCache` backed by `FxHashMap<BlockRenderKey, (u64, u64, RenderedBlock)>` (`BLOCK_RENDER_CACHE_MAX = 2048` with LRU half-eviction to `1024`).
  - Assembled page canvases are stored as `PageCanvasScene { segments: Arc<[CanvasSegment]>, prefix_sums: Arc<[usize]>, block_ranges: Arc<[Option<(usize, usize)>]>, ... }`. Visible viewport slicing and block-layout collection run in `O(log S + view_h)` via `prefix_sums.partition_point(...)` without flattening the page, and per-line inline click targets and hyperlinks use `SmallVec<[(u16, u16, HitTarget); 2]>` and `SmallVec<[(u16, u16, String); 2]>`.
  - Unit tests in `src/ui/notion_view/tests.rs` verify: mutating one block re-renders only that single block (reusing all sibling blocks from `BLOCK_RENDER_CACHE`); hovering, scrolling, or opening the Search overlay triggers **0** block re-renders and keeps the `Arc<PageCanvasScene>` pointer identical; and moving selection renders only the single visible selected block overlay (`incremental_block_cache_reuses_siblings_and_survives_hover_scroll_search_and_selection` and `block_render_cache_evicts_half_when_exceeding_bound`).
- **Bounded frame pacing & allocation-free layout invalidation**:
  - `FramePacer` (`bitefoundry_tui_chrome::FramePacer`) paces redraws while draining input bursts under dual bounds (`BATCH_EVENT_CAP = 4096`, `BATCH_TIME_CAP = 16ms`) with scroll/resize/move coalescing (`coalesce_pushed_event`).
  - `LayoutSnapshot` is `Copy` (statically checked via `assert_copy::<LayoutSnapshot>()` in `tui::tests::layout_snapshot_is_copy_and_tracks_active_item_epoch`), so hitmap invalidation checks perform zero heap allocations.
- **Minimal CLI runtime overhead**:
  - `try_fast_help_or_version()` (`src/cli/args.rs`) handles `-V` / `--version` before constructing a Tokio runtime or TLS provider.
  - `needs_multi_thread_runtime()` (`src/main.rs`) selects `tokio::runtime::Builder::new_current_thread()` for one-shot CLI subcommands and spawns a multi-thread runtime only for long-lived interactive/server modes (`tui`, `serve`, `mcp`, `daemon run`).

### Reproducible Local Measurement Commands

```sh
# 1. Verify zero-wakeup idle deadline, Copy LayoutSnapshot, and incremental per-block cache invariants
cargo nextest run --all-targets -E 'test(next_ui_deadline) | test(layout_snapshot) | test(incremental_block_cache) | test(block_render_cache_evicts_half)'

# 2. Measure stripped release binary size (opt-level="s", lto="fat", codegen-units=1, panic="abort")
cargo build --release --locked
ls -lh target/release/notion   # or: (Get-Item target\release\notion.exe).Length

# 3. Observe steady-state idle CPU & RSS of the TUI vs Electron desktop / browser Notion
# Launch `notion`, wait for initial sync to settle, then inspect with `ps -o pid,%cpu,rss,comm` or `Get-Process notion`.
```

Qualitatively, `notion` eliminates the Chromium/V8/Electron runtime, DOM/React layout engine, and multi-process webview overhead of the official Notion desktop and browser clients by running directly on native Rust, Ratatui cell diffs, and bundled SQLite.

---

## 3. Core Design Tradeoffs

| Decision | Chosen Design | Alternative Rejected | Rationale |
| --- | --- | --- | --- |
| **Local search & offline cache** | Workspace-scoped bundled SQLite WAL (`PRAGMA journal_mode = WAL`, `synchronous = NORMAL`, `mmap_size = 64 MiB`, `cache_size = -8000`) + FTS5 `trigram` (fallback `unicode61`) + `<3`-char Korean/CJK `LIKE` fallback (`src/storage/db.rs`, `src/storage/notion.rs`) | External search sidecar or remote-only Notion search | Single zero-dependency binary, instant offline search across titles and block bodies, accurate short Korean/CJK matching, and strict per-workspace isolation. |
| **Per-block canvas scene cache** | Thread-local `BlockRenderCache` (`FxHashMap`, `2048 → 1024` half-eviction) + `PageCanvasScene` (`Arc<[CanvasSegment]>` + `prefix_sums` binary search) in `src/ui/notion_view/cache.rs` | Full-page `Vec<Line>` rebuild on every frame or unbounded cache | Keeps scroll, hover, selection, and single-block edits fast on long pages with tables and nested toggles while bounding memory usage. |
| **Compact-by-default agent reads** | `notion pages get --json` and MCP `get_page` default to compact output (skipping `/v1/comments` unless `--full` / `compact: false` / `fields` requests them), while incremental workspace sync stops at the `last_edited_time` watermark (`src/sync.rs`) | Always fetching full block trees + all comments on every read | Cuts Notion API request count and token overhead for AI agents and scripts while exposing explicit `--full` / `compact: false` and `sync --full` escape hatches. |
| **Crash & binary size profile** | Release profile `panic = "abort"` + `opt-level = "s"` + `lto = "fat"` + `strip = "symbols"`, paired with `TerminalGuard` + `install_panic_hook` calling `restore_terminal_best_effort()` and Kitty cleanup (`src/tui.rs`) | Unwinding panics (`panic = "unwind"`) with large unwind tables | Keeps binaries compact without leaving the user's terminal stuck in raw mode, alternate screen, Kitty graphics, or mouse-capture mode on panic. |
| **Single action registry** | Static `NOTION_ACTIONS` (`ActionRegistry` in `src/ui/action/registry.rs`) feeds `?` Help (`build_help_columns`), `which-key` leader popups (`g`, `y`), scoped footer hints, and Command Palette; cross-checked against `README.md` by `tests/docs_sync.rs` | Hand-maintained parallel keymaps, help tables, and README lists | Eliminates keybinding drift between TUI behavior, help overlay, and documentation. |

---

## 4. Explicit Non-Goals

- **No real-time multiplayer presence or CRDT co-editing**: `notion` syncs via the official Notion REST API (`2022-06-28`) with incremental polling and explicit saves rather than reverse-engineering private WebSocket/CRDT protocols.
- **No Electron or full browser DOM replication**: Notion pages, tables, math equations, callouts, and databases render into terminal-native Ratatui views (with `v` HD media preview and an interactive HTML/Markdown attachment preview overlay), not an embedded browser engine.
- **No silent background auto-updater**: `notion` never self-updates in the background; updates occur only when the user explicitly runs `notion update` or upgrades via Homebrew, npm, or `cargo-binstall`.
- **No telemetry, analytics, or crash reporting**: Zero analytics SDKs, usage beacons, or remote crash uploads exist anywhere in the codebase.

---

## 5. Security & Privacy Model

- **Zero telemetry**: Outbound network requests go exclusively to the Notion REST API (`api.notion.com`), Notion-hosted/referenced media URLs requested by the user, and GitHub Releases only when the user explicitly runs `notion update`.
- **Credential storage & corporate TLS**:
  - Integration tokens and OAuth tokens are stored in the native OS keychain via `keyring` (`KEYRING_SERVICE_NAME = "notion-cli"` — Windows Credential Manager, macOS Keychain, Linux Secret Service).
  - TLS trusts bundled Mozilla roots plus OS native root certificates and supports corporate HTTPS-inspecting proxies via `NOTION_EXTRA_CA_PEM`, `SSL_CERT_FILE`, and `NODE_EXTRA_CA_CERTS`. Certificate verification cannot be disabled.
- **Hardened local HTTP API (`notion serve`, default `127.0.0.1:8791`)**:
  - Binds to loopback `127.0.0.1:8791` (`config::DEFAULT_SERVE_PORT`) by default. Non-loopback binds refuse to start unless `--api-key` or `NOTION_SERVE_API_KEY` is supplied (`--allow-keyless` is restricted to loopback binds).
  - Every `/api/v1/*` route requires `Authorization: Bearer <key>` or `x-api-key: <key>` (`GET /health` is unauthenticated); when no key is passed on a loopback bind, a 32-byte random hex key is generated per run and printed once to `stderr`.
  - Loopback binds enforce a `Host` header DNS-rebinding allowlist (`403 Forbidden host`, extendable via `--allowed-host`) and reject foreign `Origin` or `Sec-Fetch-Site: cross-site` / `same-site` browser requests (`403 Forbidden origin`) with no wildcard CORS (`--cors-origin` matches exact origins only).
- **Destructive action friction & safe agent boundaries**:
  - Archiving a page or database item from the TUI (`D`) requires `ConfirmFriction::DestructiveUppercaseY` (`Shift+Y` or Korean `Shift+ㅛ`, ignoring `Enter` and lowercase `y`) with a structured blast-radius summary (`src/ui/overlays/confirm.rs`).
  - MCP `archive_page` requires literal `"confirm": true` before calling Notion, and write commands/tools require a single exact title match when resolving titles (failing with candidate IDs on ambiguity instead of guessing).
  - Offline/cache-only reads (`--offline`, `offline: true`) and MCP `readOnlyHint` annotations support zero-network inspection workflows.
- **Supply-chain & CI hardening**:
  - Release binaries are built with `cargo auditable` to embed dependency SBOM metadata (Linux targets built with `cargo auditable zigbuild` against GLIBC `<= 2.28` and smoke-tested on AlmaLinux 8), attested via GitHub SLSA Build Provenance (`actions/attest-build-provenance`) alongside `SHA256SUMS.txt`, and published to npm with OIDC `--provenance`.
  - Dependencies are verified with `cargo deny` (`deny.toml`) and pruned with `cargo machete`.
  - All GitHub Actions in `.github/workflows/` are pinned to full 40-character commit SHAs with minimal `permissions`, enforced by `actionlint`, `pinact`, and `zizmor` (`persona: "pedantic"`).

---

## 6. Terminal Compatibility Contract

- **Theme resolution, OSC 11 detection & 4-tier color degradation**:
  - Resolution precedence (`src/ui/theme.rs`): `NO_COLOR` (non-empty) > `--theme <name>` > persisted `config.theme_name` > `ThemePreset::Auto` (auto-detecting terminal color tier and OSC 11 background luminance via `bitefoundry-theme` across 14 built-in themes including `default` Terminal Inherit plus drop-in `.toml` themes).
  - Degrades cleanly across **TrueColor (24-bit)** → **ANSI 256** → **ANSI 16** → **`NO_COLOR`**, overlaying Notion Warm Amber `NOTION_BRAND` (`#D9730D` light / `#F59E0B` dark) onto neutral presets while preserving 10 canonical Notion property/callout colors.
- **Synchronized frames (DEC Mode 2026)**:
  - Every TUI frame wraps terminal writes in `SyncGuard::begin()` (`CSI ? 2026 h` … `CSI ? 2026 l`) in `src/tui.rs` to eliminate partial-frame tearing on supporting emulators while degrading harmlessly on terminals that ignore the mode.
- **Pure 7-bit ASCII icons & non-interactive ANSI print modes**:
  - `--no-nerd-fonts`, `BITEFOUNDRY_ASCII=1`, or `TERM=dumb` switches TUI chrome and CLI output to pure 7-bit ASCII glyphs (`IconSet::is_ascii()`).
  - `notion pages get <page> -p` / `--print`, `notion db query <db> -p` / `--print`, and `--pager` reuse the TUI renderer (`src/ui/notion_view/print.rs`) to emit styled ANSI output outside alternate-screen raw mode, respecting `NO_COLOR=1`.
- **Inline terminal graphics**:
  - Probes and degrades across **Kitty Graphics** → **iTerm2 (`OSC 1337`)** → **Sixel (`DCS q`)** → **24-bit Half-Blocks (`▀`)**, using `PixelLayerTracker` and Ratatui 0.30's `CellDiffOption::AlwaysUpdate` (`mark_rects_always_update`, including adjacent wide CJK cells) to erase stale pixels cleanly and gating pixel layers strictly to `ImagePreview` and `HtmlPreview` overlays.
- **Windows ConPTY & mouse reporting**:
  - `ChromeTerminalGuard` snapshots and restores the original Windows console mode (preventing QuickEdit corruption) before probing graphics capabilities or enabling mouse capture.
  - `is_actionable_key` filters duplicate `KeyEventKind::Release` events emitted by Windows ConPTY, and `printable_text_char` preserves AltGr symbol input.
  - VT SGR mouse reporting (`bitefoundry-tui-mouse`) delivers consistent hover, drag-selection, pane-divider resizing, scrollbar dragging, and wheel scrolling on Windows Terminal, ConPTY, xterm.js, and Unix terminals.
- **Korean 2-beolsik IME normalization**:
  - In non-text command modes, `which-key` leader chords (`g`, `y`), and destructive confirmation modals (`Shift+ㅛ` → `Shift+Y`), `normalize_ime_key` maps Hangul 2-beolsik jamo to their corresponding ASCII keystrokes (`src/ui/event.rs`, `src/ui/overlays/confirm.rs`), while text-input contexts (inline page/block editor, search, comments, forms) pass native Hangul through unmodified.
