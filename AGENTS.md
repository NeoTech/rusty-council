# AGENTS.md

> **For developing `council` itself (this folder's `src/`).** If you are a member of a council room, or are working in some other project folder below this one, ignore this file. Claude Code loads it from parent folders, so you may be seeing it by accident.

## What this is

`council` is a Rust terminal app: a group chat between one human and several persistent AI agents. Each member is a headless CLI process (`claude`, also `codex` / `gemini`) with its own folder, persona, model and permissions. Local and other Anthropic-compatible servers run through the `claude` harness with `ANTHROPIC_BASE_URL`.

State on 2026-12-07: a side project, parked in working order. `README.md` is the user manual and is the place for behaviour details. `docs/research.md` is the background research.

## Build and check

```sh
cargo build --release     # binary: target/release/council
cargo test                # 20 unit tests
cargo clippy              # was clean
council [--dir ROOM] [--skip-permissions] [WORKFOLDER]
council run "LINE" ...    # headless: feeds input lines, prints replies
```

Used in practice on Linux only. Platform differences live in `src/os.rs`; CI (`.github/workflows/ci.yml`) builds and tests Linux, macOS and Windows. Threads and channels, no async runtime.

To release: bump `version` in `Cargo.toml`, commit, push a tag `vX.Y.Z`. `release.yml` builds five binaries and `SHA256SUMS`; `council update` depends on those names (`src/update.rs`).

## Where things are

| File | Holds |
| :- | :- |
| `src/engine.rs` | the room: messages, turn scheduling, modes (reply, plan, build, review, discuss, solve), rewind/clear, guest requests |
| `src/backend.rs` | building and running CLI processes, parsing their output, permissions, process cleanup |
| `src/config.rs` | room folder, settings, members, connections |
| `src/extras.rs` | user-defined command-line tools and MCP servers |
| `src/guests.rs` | invite links, the HTTP server, tunnels (rsrok, cloudflared), the browser chat page |
| `src/tui.rs` | screen and key handling |
| `src/form.rs`, `src/settings.rs` | pop-up forms and the settings screen |
| `src/templates.rs`, `src/teams/*.toml` | council templates: built in, saved, designed |
| `src/teams.rs` | the "add a team" pop-up |
| `src/os.rs` | everything that differs between Linux, macOS and Windows |
| `src/update.rs` | `council update` |
| `src/suggest.rs` | the command and argument popup above the input |
| `src/panels.rs` | panel definitions and the `/panel` list |
| `src/pane.rs` | a program on a pseudo-terminal beside the chat: input, query replies, cleanup |
| `src/hub.rs` | the local MCP server giving members the panel tools; the rights are checked in `tui.rs` |

User-level config is in `~/.config/council/` (`connections.toml`, `tools.toml`, `panels.toml`, `guests.toml`, `teams/`). Room data is in `./room/`.

## Rules to keep

These are deliberate. Changing one is a decision for the owner, not a cleanup.

- Anything that can redirect traffic or run a program (connections, tools, panels, guest access) lives in user config, never in a room, so a cloned project cannot add it.
- A `base_url` connection always gets a token and its own `CLAUDE_CONFIG_DIR`. Without a token, `claude` sends the claude.ai login to that URL.
- Only the **names** of environment variables are stored, never keys.
- Agents cannot edit their own definition or permissions, the shared skills, the room, or the work folder's `.git` / `.claude`. A member that can run commands can get around this; say so in the UI rather than imply a sandbox.
- Planning and discussion turns are look-only: no editing, commands or user-defined tools, and no permission skipping.
- Guest text is untrusted. It does not reach members that can act, and wakes nobody, unless the human types `/guests allow`.
- Quitting, a closed terminal or a signal must kill the whole process tree, including commands the agents started and tunnel programs.
- Members stay reachable while long work runs in the background.
- Members can read and type into open panels by default (the owner's choice); each panel can be set to see only or off. Look-only turns and members shown guest text cannot type, and nobody types while the human's typing is in the panel.

## How far it is verified

Tested live against `claude` 2.1.337 (2.1.339 was installed when parked): conversations, parallel building, mid-turn input, background tasks, user-defined command grants and a stdio MCP server.

**Not verified, treat as likely to need fixes:**

- `codex` and `gemini` adapters: written from documentation; neither CLI was installed.
- MCP servers at a URL.
- Guest access over cloudflared (tested with a stand-in only), Cloudflare Mesh/VPN, and a deployed rsrok worker (rsrok was tested against its self-hosted worker, release v1.0.1-1).
- The guest browser page has never run in a real browser.
- Invite links from a second machine.
- `--skip-permissions` was checked for the flags passed, not by letting an unrestricted agent loose.
- Panels on Windows (ConPTY) and macOS: only run on Linux, inside tmux.

## Testing without spending money

Put a fake `claude` first on `PATH` that reads one line from stdin and prints a result:

```sh
#!/usr/bin/env bash
read -r line
echo '{"type":"result","subtype":"success","is_error":false,"result":"ok","session_id":"s","total_cost_usd":0}'
```

Set `XDG_CONFIG_HOME` to a temporary folder so tests leave the real config alone, run from an empty folder, and drive the TUI with `tmux send-keys` / `capture-pane` on a private socket (`tmux -L counciltest`). For real-model checks use Haiku. Do not touch a `council` process the owner has running.

## Ideas not built

Offered or discussed, none approved:

- An rsrok client built into council (using the `protocol` crate from NeoTech/rsrok), so no `rsrok` CLI is needed.
- `council mcp <server> <tool>`: a bridge that exposes any MCP server as a command-line tool, for per-command grants.
- Warn when the saved work folder no longer exists; today it is silently ignored.
- Per-command grants and MCP servers for Codex and Gemini members.

Two bugs seen in **rsrok** (the owner's other project, not changed from here): `worker/docker-entrypoint.sh` writes the workerd config to `/tmp`, so its relative `dist/` paths fail; and `Settings::load` returns before applying `RS_ROK_ENDPOINT` / `RS_ROK_TOKEN` when `settings.json` does not exist.

## What the owner has asked for, repeatedly

- Pop-ups, checkboxes and arrow keys over remembering slash-command syntax. Where there is a command, the popup must show what to type.
- No clutter in the chat: tool activity belongs in the member's activity view.
- The whole council working at once, not one after another.
