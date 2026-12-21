<div align="center">

# `@bitefoundry/notion`

**Read and edit Notion pages, work with database records, and search a synced workspace from the terminal.**

[![npm version](https://img.shields.io/npm/v/%40bitefoundry%2Fnotion?style=flat-square&color=191919)](https://www.npmjs.com/package/@bitefoundry/notion)
[![platforms](https://img.shields.io/badge/platform-Windows%20%7C%20macOS%20%7C%20Linux-24292F?style=flat-square)](https://github.com/BiteFoundry/notion/blob/master/docs/NPM.md)
[![Rust & Ratatui](https://img.shields.io/badge/built%20with-Rust%20%2B%20Ratatui-DEA584?style=flat-square&logo=rust)](https://github.com/BiteFoundry/notion/blob/master/Cargo.toml)
[![License: MIT](https://img.shields.io/badge/license-MIT-00875A?style=flat-square)](https://github.com/BiteFoundry/notion/blob/master/LICENSE)
[![BiteFoundry/notion MCP server](https://glama.ai/mcp/servers/BiteFoundry/notion/badges/score.svg)](https://glama.ai/mcp/servers/BiteFoundry/notion)

[BiteFoundry](https://bitefoundry.dev/#app-notion) · [Engineering Design](https://github.com/BiteFoundry/notion/blob/master/docs/design.md) · [Latest release notes](https://github.com/BiteFoundry/notion/releases/latest)

<br />

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://bitefoundry.dev/assets/demos/notion-dark.avif?v=20261221-4" type="image/avif">
  <source media="(prefers-color-scheme: light)" srcset="https://bitefoundry.dev/assets/demos/notion-light.avif?v=20261221-4" type="image/avif">
  <img alt="Notion TUI Demo" src="https://bitefoundry.dev/assets/demos/notion.gif?v=20261221-4">
</picture>

</div>

---

## Highlights

| Pillar | Capabilities |
| :--- | :--- |
| **Minimal-Chrome TUI** | Authentic Notion editorial aesthetic (`notion`): 1-line **Breadcrumb Bar**, collapsible **Workspace Sidebar (`[`)** with Favorites & nested tree, **Centered (~88 col) / Full Width (`w`) Page Canvas**, 10 canonical Notion pill colors, live interactive **`to_do` checkboxes (`Space`/`x`)** & **`toggle` blocks**, **Database Table (`1`) / Board Kanban (`2`) / List (`3`) views**, **Comments Peek Drawer (`C`)**, **Quick Find (`Ctrl+K`)**, **Multi-Workspace Switcher (`Ctrl+S`)**, and a **Live-Preview Theme Picker (`Ctrl+T` / `T`)** across **14 built-in themes** (including Terminal Inherit `default`) plus drop-in custom `.toml` themes. |
| **High-Res Terminal Images** | Native inline image previews for Notion-hosted & external media via **Kitty Graphics**, **iTerm2**, **Sixel**, and **24-bit Truecolor Half-Block (`▀`)** fallback (`v` HD modal & `notion download`). |
| **Local SQLite FTS5 + IPC Daemon** | Workspace-scoped SQLite WAL + FTS5 cache (`pages`, `databases`, `blocks`, `comments`, `pages_fts`) with automatic `<3`-char Korean/CJK `LIKE` fallback, plus single-instance background sync IPC daemon (`notion daemon start`). |
| **4-in-1 Agent Interface** | Same binary powers the **Interactive TUI**, scriptable **`--json` CLI**, local **HTTP JSON API** (`notion serve`, `:8791`, with MCP at `POST /mcp`), and **stdio MCP server** (`notion mcp`, **22 typed tools**; archive, page body replace and block delete need `confirm: true`). |

---

## Quick Start

Upgrading from 0.1.x? Change `nt` to `notion` in shell scripts and set the MCP server’s `command` to `notion`.

### Install

Install the native `notion` binary via Homebrew, a zero-Node installer, or npm (see [bitefoundry.dev/notion](https://bitefoundry.dev/notion) for all install options):

```bash
# Homebrew (macOS / Linux)
brew install bitefoundry/tap/notion

# Zero-Node installer (macOS / Linux)
curl -fsSL https://bitefoundry.dev/i | sh -s notion

# npm (Windows / macOS / Linux)
npm i -g @bitefoundry/notion
```

```powershell
# Zero-Node installer (Windows PowerShell)
& ([scriptblock]::Create((irm https://bitefoundry.dev/w))) notion
```

### Authenticate & Launch

```bash
# 1. Authenticate — Internal Integration Token (30-second setup) or Public OAuth 2.0
notion login --token ntn_...
# Or Public OAuth 2.0 loopback:
notion login --oauth --client-id "$NOTION_CLIENT_ID" --client-secret "$NOTION_CLIENT_SECRET"

# 2. Sync your workspace & launch the Notion-native TUI
notion sync
notion
```

```sh
notion pages get PAGE_ID --json
```

Read page Markdown and see which blocks or comments were loaded. A compact read skips the comments request. Use `notion comments list PAGE_ID --json` to fetch comments separately. For full detail, add `--full` in the CLI or pass `compact: false` to `get_page` in MCP.

---

## Keybindings Cheat Sheet

All TUI shortcuts are driven by a single `NOTION_ACTIONS` registry (press `?` in-app for the live overlay, or press `g` / `y` to open interactive `which-key` leader popups):

| Key | Action | Context |
| :--- | :--- | :--- |
| `[` / `Ctrl+B` | Toggle collapsible Workspace Sidebar | Global |
| `z` | Toggle Pane Zoom (expand focused pane to full canvas) | Global |
| `Tab` / `Shift+Tab` | Cycle focus across Sidebar, Canvas, and Comments Drawer | Global |
| `j` `k` / `↑` `↓` | Move across sidebar tree, page blocks, or database rows | Global |
| `J` / `K` | Scroll right-hand Page/Database preview down / up 3 lines | Sidebar |
| `Ctrl+D` / `Ctrl+U` | Scroll right-hand Page/Database preview half-page down / up | Sidebar |
| `g s` / `g c` / `g d` | `which-key` Go leader: jump to Sidebar / Page Canvas / Database view | Global |
| `g g` / `G` / `Bksp` | Jump to top / Jump to bottom / Navigate back up breadcrumb stack | Global |
| `y m` / `y y` / `y l` / `y i` | `which-key` Yank leader: copy Markdown (`y m`, `y y`) / Notion URL (`y l`) / Page or Block ID (`y i`) | Global |
| `Space` / `x` | Check/uncheck live `to_do` block or expand/collapse `toggle` block | Page Canvas |
| `w` / `f` / `h` | Toggle Centered vs Full Width / Favorite star / Inline Link URLs (`href`) | Page Canvas |
| `a` / `n` / `e` / `Ctrl+E` | Slash Quick Append (`/h1`, `/todo`, `/callout`) / New Page / In-Terminal Markdown Editor / External `$EDITOR` | Page / Database |
| `C` / `u` / `v` / `A` / `o` | Comments Peek Drawer / Link Extractor / HD Image Preview / Media & Files Tray / Open in Browser | Page Canvas |
| `D` | Archive active Page or Database item (guarded by `Shift+Y` destructive confirmation modal) | Page / Database |
| `1` / `2` / `3` | Switch Database views: **Table** / **Board (Kanban)** / **List** | Database |
| `f` / `s` / `m` | Filter rows / Cycle sort / Move Kanban card to next Status column | Database |
| `/` / `Ctrl+K` / `Ctrl+P` | Search Workspace / Quick Find & Command Palette (FTS5 search + workspace commands) | Global |
| `Ctrl+F` / `Ctrl+R` | File Picker (`zoxide`) / Sync Workspace Now | Global |
| `Ctrl+T` / `T` | **Live-Preview Theme Picker** (14 built-in + custom `.toml` themes, `/` filter, `Esc` revert) | Global |
| `Ctrl+S` / `, Ctrl+,` / `?` / `Ctrl+Q` | Switch Workspace / Settings / Keyboard Shortcuts Help / Quit Notion | Global |

### Themes, ASCII Icons & Customization

Press `Ctrl+T` or `T` inside the TUI to browse **14 built-in themes** with live preview (`default` Terminal Inherit, `midnight-dark`, `obsidian-dark`, `daylight-light`, `warm-paper`, `catppuccin-mocha`, `catppuccin-latte`, `tokyo-night`, `gruvbox-dark`, `gruvbox-light`, `nord`, `dracula`, `everforest-dark`, `rose-pine`), plus `ANSI 256/16` and `NO_COLOR`.

```bash
# Override theme, workspace profile, or pure 7-bit ASCII icons for a single session
notion --theme warm-paper
notion --theme default              # inherit terminal background & foreground
notion --workspace work tui         # launch TUI on a specific workspace profile
notion --no-nerd-fonts              # pure 7-bit ASCII icons (also BITEFOUNDRY_ASCII=1 or TERM=dumb)
```

Drop custom `.toml` theme files into `~/.config/notion-cli/themes/*.toml` (or `~/.config/bitefoundry/themes/*.toml` to share across all BiteFoundry apps) — they appear automatically in the Theme Picker with a `[User]` badge.

---

## CLI, HTTP API & MCP

### CLI (`--json`, `-p` / `--print`, `--pager`)

Global flags available on every command: `--workspace <name>` (`-w`), `--theme <name>`, and `--no-nerd-fonts`.

```bash
# Auth, diagnostics & self-update
notion whoami --json
notion doctor --online
notion update --check
notion logout

# Search, read, styled terminal print (`-p` / `--print` / `--pager`), append & export Notion pages
notion search "Q4 Roadmap" --json
notion pages list --json
notion pages get "Q4 Launch Plan"
notion pages get "Q4 Launch Plan" -p               # styled ANSI print (also --print, respects NO_COLOR=1)
notion pages get "Q4 Launch Plan" --pager          # pipe styled ANSI output through $PAGER
notion pages get "Q4 Launch Plan" --json
notion pages get "Q4 Launch Plan" --json --full
notion pages edit "Q4 Launch Plan" --editor
cat plan.md | notion pages edit "Q4 Launch Plan" --file -   # replace the body from stdin
notion pages append "Q4 Launch Plan" "/todo Tag v1.0 release"
notion pages export "Q4 Launch Plan" --out launch-plan.md
notion blocks edit <block-id> --text "Release **verified**" --json
notion blocks toggle <block-id>

# Query & create Notion database items, list workspace users
notion db list --json
notion db query "Q4 Roadmap" --json
notion db query "Q4 Roadmap" --print
notion db create-item "Q4 Roadmap" --title "Ship v1.0" --status "In Progress"
notion users list --json
notion comments list "Q4 Launch Plan" --json --limit 50 --cursor <next_cursor>
notion comments add "Q4 Launch Plan" "Green light for launch!"
notion download <url-or-block-id> --json

# Multi-workspace profiles, background sync daemon & TUI
notion workspaces list
notion workspaces add work --token ntn_...
notion workspaces add client --token ntn_... --no-activate   # keep the current workspace active
notion workspaces use work
notion daemon start
notion tui
```

Long text can come from a file instead of an argument, and a path of `-` reads stdin: `--file` on `pages create`, `pages append`, `pages edit`, `blocks append` and `comments add`, `blocks edit --text-file`, `db create-item --properties-file` / `--body-file`, and `db update-item --properties-file`.

**Identifier resolution & `--json` exit contract:** UUIDs and Notion URLs pass through directly with zero extra lookups. Read commands accept exact or partial titles (preferring active pages), while write commands require a single exact title match among active pages (use `--unarchive` with a page ID or URL if an archived page is not in the local cache; pass a page ID or URL whenever duplicate or newly-created external titles may exist). Runtime failures under `--json` exit `1` and print `{"ok":false,"error":{"code":"...","message":"..."}}` to stdout (with `details.candidates` for ambiguous/missing titles); argument usage errors exit `2` with stderr usage text and empty stdout. On `--json`, treat exit `0` (and not `ok: false`) as success—some commands omit a top-level `ok` field, and `doctor --online --json` reports probe failures inside `online_probe.ok`.

### Corporate proxies and custom root certificates

HTTPS connections trust the bundled Mozilla roots and the operating system's trust store. On a network that inspects HTTPS, also trust the proxy's root CA by pointing `NOTION_EXTRA_CA_PEM` at a PEM file (one certificate or a chain), or by setting it to the PEM text itself:

```bash
export NOTION_EXTRA_CA_PEM=/etc/ssl/corp-root-ca.pem
notion doctor --online   # lists each CA source and how many certificates it added
```

`SSL_CERT_FILE` and `NODE_EXTRA_CA_CERTS` are read as well, as PEM file paths. Every variable that is set is loaded. A `NOTION_EXTRA_CA_PEM` that cannot be loaded is an error; a bad `SSL_CERT_FILE` or `NODE_EXTRA_CA_CERTS` is skipped with a warning on stderr. Certificate verification cannot be turned off.

### Local HTTP JSON API (`notion serve`)

```bash
notion serve --host 127.0.0.1 --port 8791 --api-key "$API_TOKEN"
curl -H "Authorization: Bearer $API_TOKEN" "http://127.0.0.1:8791/api/v1/search?q=Roadmap"
```

`/api/v1/*` always needs a key: pass `--api-key` or set `NOTION_SERVE_API_KEY`, otherwise a random key is generated for the run and printed once to stderr (`--allow-keyless` turns it off on loopback binds). Browsers are locked out by default: there are no CORS headers unless you pass `--cors-origin <origin>`, and requests with a foreign `Host` header are rejected (`--allowed-host <name>` adds one).

`POST /mcp` serves the MCP tools over HTTP behind the same key. It lists and runs only read-only tools unless you pass `--mcp-allow-write`, and `--mcp-max-output-chars` sets the size budget of one tool result (default 32,000). Over HTTP, `download_media` saves into the configured download directory and returns only the file name.

Full endpoint catalog and OpenAPI schema: **[docs/API.md](https://github.com/BiteFoundry/notion/blob/master/docs/API.md)** · **[docs/openapi.yaml](https://github.com/BiteFoundry/notion/blob/master/docs/openapi.yaml)**.

### MCP Server (`notion mcp` — 22 Tools)

Exposes 22 Notion tools: `whoami`, `list_workspaces`, `list_users`, `search_pages`, `get_page`, `get_page_blocks`, `create_page`, `update_page`, `append_blocks`, `update_block`, `toggle_todo`, `replace_page_markdown`, `delete_block`, `archive_page`, `list_databases`, `query_database`, `create_database_item`, `update_database_item`, `list_comments`, `add_comment`, `download_media`, `sync_now`.

```json
{
  "mcpServers": {
    "notion": {
      "command": "notion",
      "args": ["mcp", "--read-only"]
    }
  }
}
```

Full tool catalog and argument schemas: **[docs/MCP.md](https://github.com/BiteFoundry/notion/blob/master/docs/MCP.md)** · Engineering design: **[docs/design.md](https://github.com/BiteFoundry/notion/blob/master/docs/design.md)** · npm packaging details: **[docs/NPM.md](https://github.com/BiteFoundry/notion/blob/master/docs/NPM.md)**.

---

## Security & Privacy

- Notion credentials use the OS keyring when available. In headless environments, the fallback is a local `credentials.json` file with owner-only permissions on Unix. Keep that file private.
- Synced workspace content lives in a local SQLite cache under the Notion data directory. Keep the cache and downloaded attachments private.
- Run `notion mcp --read-only` to hide write tools and reject calls to them. Tool output uses a 120,000-character truncation budget by default. Set `--max-output-chars <usize>` to change it.
- The HTTP API binds to loopback by default and requires an API key for `/api/v1/*`. Pass `--allow-keyless` only for trusted local clients.

### Verifying Release Binaries

Download the asset and its matching `SHA256SUMS.txt` from the same GitHub Release. Current releases provide GitHub build-provenance attestations for the archives (`.tar.gz` and `.zip`), the standalone Windows x64 executable `notion.exe`, and `SHA256SUMS.txt`. npm packages publish with `--provenance`.

```sh
# For an archive, replace notion.exe with the downloaded archive filename.
gh attestation verify notion.exe --repo BiteFoundry/notion
gh attestation verify SHA256SUMS.txt --repo BiteFoundry/notion

# Run in the download directory and confirm the asset filename prints OK.
sha256sum -c SHA256SUMS.txt --ignore-missing
```

The Windows executable ships without an Authenticode signature. Verify it before running.

## `@bitefoundry` Enterprise Terminal Suite

| Package | Commands | Workspace | Interfaces |
| :--- | :--- | :--- | :--- |
| [`@bitefoundry/teams`](https://github.com/BiteFoundry/teams) | `teams` | Microsoft Teams (Chats, Channels, Meetings & Threads) | TUI · CLI · HTTP · MCP |
| [`@bitefoundry/outlook`](https://github.com/BiteFoundry/outlook) | `outlook` | Microsoft Outlook (Mail, Calendar & Contacts) | TUI · CLI · HTTP · MCP |
| [`@bitefoundry/onenote`](https://github.com/BiteFoundry/onenote) | `onenote` | Microsoft OneNote (Notebooks, Sections & Pages) | TUI · CLI · HTTP · MCP |
| [`@bitefoundry/sharepoint`](https://github.com/BiteFoundry/sharepoint) | `sharepoint`, `bitefoundry-onedrive` | Microsoft SharePoint & OneDrive (Sites, Libraries & Lists) | TUI · CLI · HTTP · MCP |
| [`@bitefoundry/atlassian`](https://github.com/BiteFoundry/atlassian) | `atlassian`, `confluence`, `conf` | Atlassian Jira (Kanban, Sprints, JQL) & Confluence Wiki | TUI · CLI · HTTP · MCP |
| [`@bitefoundry/gdocs`](https://github.com/BiteFoundry/google) | `gdocs` | Google Docs (Documents) | TUI · CLI · HTTP · MCP |
| [`@bitefoundry/linear`](https://github.com/BiteFoundry/linear) | `linear` | Linear (Issues, Cycles & Projects) | TUI · CLI · HTTP · MCP |
| **`@bitefoundry/notion`** *(this repo)* | `notion` | Notion (Editorial Pages, Interactive Blocks & Databases) | TUI · CLI · HTTP · MCP |
| [`@bitefoundry/obsidian`](https://github.com/BiteFoundry/obsidian) | `bitefoundry-obsidian` | Obsidian (Local Vaults, Backlinks & Interactive Knowledge Graph) | TUI · CLI · HTTP · MCP |

---

> **Disclaimer:** Unofficial terminal client for Notion. Not affiliated with, endorsed by, or sponsored by Notion Labs, Inc.
