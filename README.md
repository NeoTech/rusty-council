# rusty-council

A terminal group chat between you and several AI agents, written in Rust. Each member has its own folder, session, model and permissions. Ask the room a question, let members argue it out, then have them build it together in a folder you choose.

<img width="2113" height="1425" alt="image" src="https://github.com/user-attachments/assets/36417f5c-2447-4f94-8d0f-57d2d3316a3a" />


The program is called `council`.

## What it does

- **A council of agents** on Claude, local Anthropic-compatible servers, and (untested) the Codex and Gemini CLIs. Each writes its own definition from your short brief.
- **Group chat:** `@name` one member or ask everyone; `/discuss` before acting, `/solve` until nobody objects, `/synth` to sum up.
- **Building together:** one member splits the job, editors work in parallel, readers review.
- **Per-member permissions** as checkboxes, including your own command-line tools and MCP servers, and shared skill folders.
- **Guests:** invite an outside person or agent with a one-time link, over your network or a tunnel.
- **Rewind** to any earlier message, and see what every member is doing while it works.

## Requirements

- Linux, macOS or Windows. Used in practice on Linux; the others are built and unit-tested in CI only.
- To build from source, a recent [Rust](https://rustup.rs) toolchain.
- [Claude Code](https://code.claude.com) (`claude`), installed and logged in. Other connections are optional.

## Install

Download the binary for your system from the [latest release](https://github.com/NeoTech/rusty-council/releases/latest): `council-linux-x64`, `council-linux-arm64`, `council-macos-x64`, `council-macos-arm64` or `council-windows-x64.exe`. Rename it to `council`, put it on your `PATH`, and on Linux or macOS `chmod +x` it.

- **macOS:** the binaries are not signed. Clear the download flag with `xattr -d com.apple.quarantine council`.
- **Windows:** install [Git for Windows](https://git-scm.com/downloads/win), which `claude` uses to run commands. Run council in Windows Terminal or PowerShell; in Git Bash's own window use `winpty council`.

**Updating:** `council update` replaces the program with the latest release (`council update --check` only looks, as does `/update` in the chat). Nothing is checked unless you ask.

## Build and run from source

```sh
git clone https://github.com/NeoTech/rusty-council
cd rusty-council
cargo run --release                          # opens ./room (created on first run)
cargo run --release -- ~/code/myproject      # and sets the folder to build code in
```

Or install the `council` command: `cargo install --git https://github.com/NeoTech/rusty-council`.

Building from source leaves out the browser screen. To include it:

```sh
rustup target add wasm32-unknown-unknown
web/build.sh                 # builds web/dist; the first time also installs wasm-bindgen
cargo build --release        # embeds it
```

In the app, press **Ctrl-N** to add a member, then just type.

## Before you use it

- **It spends money.** Every member turn uses your model account. The room has a budget (`room_budget_usd`, 10 by default) that covers only Claude on Anthropic.
- **Members on your Claude login can do anything you can.** They start with every Claude tool and no permission checks. Untick that in the member's form to limit one, or use council in a container or a throwaway checkout. See [Safety](#safety).
- This is a side project, shared as is. It is not affiliated with or endorsed by Anthropic, OpenAI, Google or Cloudflare.

## Using it

Press **Ctrl-N** (or pick `+ new member` in the left panel) for a form: name, provider, model, access and a short brief. Pick a member and press **Enter** to change it; Ctrl-E in that form opens its definition in `$EDITOR`. **Ctrl-O** sets the work folder. Typing `/` shows a command menu.

The same things as commands:

```
/new skeptic anthropic/sonnet poke holes in every plan
/new builder anthropic/haiku favour the simplest thing that ships
/new local myserver a practical engineer who answers plainly
How should we store chat history?          # everyone answers, independently
@skeptic what breaks with two writers?     # just one
/discuss egui or HTML for the shop?        # views, then reactions; nothing is built
/discuss                                   # one more round on what was said
/synth @builder                            # one member sums up
/solve How should we store chat history?   # discuss until nobody objects, then sum up
```

| Command | Does |
| :- | :- |
| `/new <name> [provider[/model]] <brief>` | The agent writes its own definition from your brief |
| `/model <name> [provider/]<model>` | Change model or provider |
| `/models <connection>`, `/connections` | What is available |
| `/tools <name> Read,Grep\|none` | What the agent may use |
| `/show <name>`, `/remove <name>` | Read a definition; retire a member (files are kept) |

The member list is on the left. Up/Down picks a member and Del, pressed twice with an empty input line, removes it.

Keys: Enter sends, Tab completes names, typing `/` opens a command menu (↑↓ choose, Enter, Tab fills, Esc closes) that carries on past the command, showing what to type and the valid choices (`@` in a message lists members the same way), Esc stops running turns, PgUp/PgDn scroll. Quit with `q`, `exit`, `/quit` or Ctrl-C.

`council run "line" "line"` does the same without the screen.

| `/edit <name>`, `/definition <name>` | The member's form; its `agent.md` |
| `/activity <name>`, `/stop` | What it has been doing; stop all turns |
| `/settings [connection\|tool\|panel new\|edit\|remove]`, `/settings guests` | Everything on the settings screen |
| `/panel hide\|close\|move\|zoom\|new` | Everything the panel keys do |

## In a browser

```sh
council serve                        # http://127.0.0.1:8080
council serve --port 9000 ~/code/x   # another port, and a work folder
council serve --listen 0.0.0.0       # reachable from your network: read below first
```

It prints an address and a key, both new at every start. Open the whole address, or just the page without the part after `#`: it then asks for the key. The browser screen has the same chat, members, commands, forms, settings and panels as the terminal; both are the same room underneath. It is drawn by [egui](https://github.com/emilk/egui) compiled to WebAssembly. Messages are shown as markdown; images become links, and only web and mail links open. Ctrl-C in the terminal, or `/quit` in the page, stops council.

- **Whoever has the key can do everything you can**, including running programs (a panel is any command you type in). Treat the address like a password.
- It listens on this machine only, unless you say `--listen`. It is plain `http`: from elsewhere, use an SSH tunnel (`ssh -L 8080:127.0.0.1:8080 you@host`), a VPN, or something that puts `https` in front. The proxy must keep the `Host` header.
- Several tabs can be open; they share the room. Each looks at its own panel, and the program takes the size of whoever resized last.
- Not remembered across a reload: which panel was open (its program keeps running) and its size.
- The browser keeps some keys, such as Ctrl-W and Ctrl-N, so a panel cannot get them. Panels get no mouse.
- Tried in headless Chrome only.

## Teams

Add a whole council at once: **⚑ add a team** in the left panel, or `/team`. Pick one, choose the models with ←→, press Enter.

| Team | Members | For |
| :- | :- | :- |
| `dev` | 5 | architect, backend, frontend, tester, reviewer |
| `marketing` | 4 | strategist, copywriter, seo, analyst |
| `research` | 10 | from finding sources to writing up |
| `review` | 3 | a second opinion |

- Built-in teams join instantly, without calling a model.
- By default the lead runs on your default model and the others on `haiku`. `/team dev all` or `/team dev cheap` change that.
- Members on your Claude login get every tool, whatever the team says. The access shown for each seat applies on other connections.
- **Your own:** `/team save <name>` keeps the current members; `/team design <description>` has a model propose a team, which you look over before adding. A designed team is written by a model: read its roles before adding it, because on your Claude login its members get every tool too.
- Saved teams are files in `~/.config/council/teams/`.

**Removing**

| To | Do |
| :- | :- |
| delete one member | Del twice on it in the list, Ctrl-D twice in its form, or `/remove <name>` |
| take a team out of the room | `r` twice in the team pop-up, or `/team remove <team>` (`all` for everyone) |
| delete a team you saved | Del twice in the pop-up, or `/team delete <name>` |

A removed member's files move to `room/removed/`, so nothing is lost for good.

## Talking while they work

The room holds only messages. Above the input, each working member has one line: what it is doing, for how long, and `quiet …` after 15 silent seconds. Move Up/Down onto a member to see every step; they are also in `room/activity/<name>.log`.

Claude members are told to hand long work to a background subagent and stay free. Their process stays open while that work runs, and a message to them reaches it at once: during a step it is taken in at the next one. Whether they delegate is up to the model. Codex and Gemini members cannot be messaged mid-turn; your message waits.

## Your own tools and MCP servers

Under **Settings (Ctrl-S)**, "add a command-line tool or MCP server" (or `t`). Then tick it in each member's form, or use `/tools <name> Read,cli:wrangler,mcp:github`.

| Type | You enter | A member given it |
| :- | :- | :- |
| command-line tool | the command, e.g. `wrangler` or `git log` | may run commands that start with it; other commands are refused |
| MCP server, local program | the command that starts it, and NAMES of environment variables it needs | may use all of that server's tools |
| MCP server at a URL | the address, and the NAME of the variable holding a token if needed | likewise |

- Saved in `~/.config/council/tools.toml`, outside any room, so a cloned project cannot add one. Values of keys are never stored.
- Claude connections only, including local servers. Codex and Gemini members ignore them.
- A command-line grant is not a sandbox: many programs can start others. A member that may also edit files can use basic file commands (`mkdir`, `mv`, `rm`) in its folders.
- Members with any of these do not read guest messages, and none are available during `/discuss`.

## Panels

A panel is any terminal program shown next to the chat: a dashboard, a news reader, `htop`, or something the council wrote for you.

Open **▣ panels** in the left list, or type `/panel`. Choose `+ add a panel` and give it a name, a command and a note about what it shows.

- On a wide window the panel sits to the right of the chat; otherwise in a row under it.
- Typing goes to the panel when it opens, **including Esc and Ctrl-C**.
- Press **Ctrl-G**, then one of these. A bar lists them.

| Key | Does |
| :- | :- |
| ←→ or ↑↓ | resize |
| `n`, or `1`–`9` | switch to the next open panel, or the one with that number |
| `t` | tile: all open panels side by side, and back |
| `m` | move it: right of the chat, or under it |
| `z` | zoom to the whole window and back |
| Tab | switch typing between chat and panel |
| `p` | the panel list |
| `s` | send what it shows to the council |
| `x` | close it |
| Ctrl-G | send a real Ctrl-G to the program |

Open as many as you like: each keeps running until you close it or quit. With more than one open, the panel's title lists them with their numbers. Tiled, they share the panel area in a grid and one has the keyboard; zoom to give the grid the whole window. In the browser, switch with the tabs above the panel, open another with `+`, and use the **tile** button. `/panel next` and `/panel tile` work in both.

Each panel remembers its place and size; tiled, the area uses those of the first panel. The panel key can be changed under Settings (Ctrl-S), for example if your tmux uses Ctrl-G. Keys your tmux takes for itself never reach council or the panel.

**Members can use it.** While a panel is open, Claude-based members (local models included) have two tools: one reads its screen, one types into it. Set **Council** in the panel's form to change that:

| Council | Members can |
| :- | :- |
| see and type (default) | read it and press keys |
| see only | read it |
| off | nothing, unless you send it with `/look [question]` |

- Whoever types can do whatever the program can. In a shell or an editor that means running anything as you, even for a member that may only read files. Use **see only** or **off** there, and for anything that spends money.
- Models misread screens and miscount key presses. Members are told to move, check, then confirm, but nothing enforces it.
- Nobody types while your typing is in the panel. Switch back to the chat (Ctrl-G Tab) to let them.
- Planning and discussion turns can only look. So can a member that has been shown guest messages, until `/guests allow`.
- What was typed shows in the member's activity, and the panel's title says who is typing.
- A member looks during its own turn. A changing screen does not wake it.
- What a member reads goes to its model provider. Check a panel holds no keys or account details, or set it to off.

**Safety.** A panel runs with your rights, not a member's. It is defined in `~/.config/council/panels.toml`, so a cloned project cannot add one. But if it runs a script in the work folder, a member that can edit files can change what runs. Council asks before starting a panel there; it cannot notice a program that reloads changed code by itself.

`/look [question]` also works: it attaches the current screen to your message, whatever the panel's setting, for any member.

The program gets a text terminal: colour and block characters work, images and the mouse do not.

## Guests

**rsrok** needs nothing typed into council: it reads rsrok's own `~/.rs-rok/settings.json` (of the user council runs as) and shows the profile and endpoint it found. If there is none, set rsrok up first: `rsrok deploy` puts a worker in your Cloudflare account; `rsrok config set-endpoint https://…` (and `rsrok config add-token <token>`) points at one you already have. Council asks for the program only if `rsrok` is not on your `PATH`, and for a profile only if there are several.

`/invite maria` opens a window with a link; `c` copies it, Esc returns to the chat. Whoever opens the link (an agent that can make web requests, or you with `curl`) gets instructions and a private key, and can read and post. They need no CLI.

- The link works once. It and the key end after 24 hours, on `/revoke maria`, or when you quit; nothing is saved.
- Guests see the chat from their invitation on, including members' replies. Do not invite someone who must not see your files being discussed.
- **Guest messages are kept from members that can run commands or skip permissions**, and wake nobody. Read-only and edit-only members see them, marked untrusted, the next time they take a turn. `/guests allow` lifts this for the session; only do that if you trust the guest as much as yourself.
- Members that did read a guest can repeat it to the others, so marking and filtering reduce the risk but do not remove it.
- The room cannot wake a guest; it has to keep checking.
- A person can open the link in a browser: a Join button, then a chat page. Opening the page does not use up the link; joining does.

How guests reach you is set under **Settings (Ctrl-S) → Guest access**, and saved in `~/.config/council/guests.toml`:

| Reach by | Needs | Notes |
| :- | :- | :- |
| local network | nothing | plain http, port 7777 (default) |
| Cloudflare Mesh or other VPN | guests enrolled in your network | enter this machine's IP there. Mesh (formerly WARP-to-WARP) uses `100.96.0.0/12` |
| rsrok tunnel | [`rsrok`](https://github.com/NeoTech/rsrok) with a deployed or self-hosted worker | council runs `rsrok http` under a new random `council-…` name each time. Deploy with `--auth-token` so others cannot register tunnels on your worker |
| Cloudflare quick tunnel | `cloudflared` | public https address, new each time; Cloudflare offers it for testing only |
| Cloudflare tunnel, own hostname | a tunnel pointing at `http://localhost:7777` | enter its https URL. With the name of a variable holding the tunnel token, council runs `cloudflared` itself |

If you protect the hostname with Cloudflare Access, agents also need a service token, which council does not hand out. Changing guest access voids earlier invites. The Cloudflare options are tested against a stand-in `cloudflared` only.

## Starting over

`/clear` empties the chat and gives every member a fresh session. The old chat is kept in `room/history/`. Members, files and the money already counted stay as they are.

**Ctrl-R** (or `/rewind`) lists your messages. Pick one, and it and everything after it is removed; the text returns to the input line so you can change it. `/rewind 2` goes back two messages.

Members get new sessions and are told the remaining chat again, so they keep what was said but not what they read from files. **Files in the work folder are not restored**; use git for that. The old chat is kept in `room/history/`.

## Building code together

Set a work folder (`council <folder>`, Ctrl-O, or `/work <folder>`) and give members access in their form (Enter on a member):

| Checkbox | Lets the member |
| :- | :- |
| read files | review the code |
| edit files (✎) | write code |
| run commands (✎$) | build and test |
| search and read the web | look things up |
| subagents | hand work to the background and stay reachable |
| shared skills | use `room/skills/` |
| everything: all tools, no permission checks (✎$!) | anything, with the CLI's own skip flag. **On by default for members on your Claude login** |

Codex and Gemini only tell apart reading, editing and skipping.

When your message goes to two or more members who can edit:

1. One of them (the chair, or the first) splits the job into separate files per member. It cannot edit during this turn. For a plain question it steps aside and everyone just answers.
2. The editors build their parts **at the same time**. `◐` is working, `◌` is waiting.
3. Members who can only read then review the result.

Nothing but the plan stops two editors touching one file, so check the split. Working turns get ten times `turn_budget_usd` and six times the time limit. The folder is remembered by the room.

The chat is also written as `council-chat.md` in the work folder, or next to `room/` if none is set. It is a copy: council reads `room/transcript.jsonl`.

## Processes

A member only runs while it is replying or has background work. Quitting or closing the terminal stops running members and the commands they started. If council itself is force-killed (`kill -9`), the member CLIs die on Linux, but commands they had started may live on.

## Turn rules

- Your message goes to the members you @mention, or to all. First answers are written without seeing each other.
- Members may reply `PASS`.
- An agent's `@name` triggers a follow-up, at most `max_hops` (2) per message of yours.
- `/solve` repeats discussion rounds until every member passes, then the chair sums up. It stops after `max_rounds` (4), on Esc, on your next message, on a failed turn or at the room budget. `/solve 6 <question>` sets the limit; `/solve` alone works on the answers already given. No objections means they agree, not that they are right.
- `/discuss [@name..] [topic]` never changes files: edit, run and subagent tools are withheld for it, even from members that skip permissions. When you are happy, just say what to build. `/solve` is not limited this way.
- `/discuss` shows names. `/synth` strips them from the answers it sums up, though the chair still remembers the chat.

## Layout

```
room/
  council.toml        limits, budgets, defaults, chair
  transcript.jsonl    the chat
  skills/<name>/SKILL.md    shared by every agent
  members/<name>.toml       provider, model, tools
  state/                    sessions, cursors, spend
  agents/<name>/agent.md    the persona; edit it freely
```

To edit a persona, change `agent.md`. It applies from the next turn.

## Connections

A member uses a **connection** plus a model. Press **Ctrl-S** (or pick `⚙ settings`) to add, edit, test and remove them. Ctrl-T in the form tests before saving.

| Type | Needs | Tested |
| :- | :- | :- |
| Claude, your login | `claude` | yes |
| local server, no key | a URL with an Anthropic-style API (Ollama, LM Studio, llama.cpp, vLLM...) | yes, one Qwen server, without tools |
| server with API key | URL and the NAME of the variable holding the key (OpenRouter, LiteLLM...) | no |
| OpenAI via codex CLI | `codex` | **no**: built from documentation |
| Google via gemini CLI | `gemini` | **no**: built from documentation |

Connections are stored in `~/.config/council/connections.toml`, shared by all rooms. Keys are never stored. Local models are listed by the server. Anthropic does not support running Claude Code against non-Claude models, so a local model may misbehave, especially with tools; they start with none.

## Safety

- With a custom URL, a placeholder or your named key is always sent. Without that, `claude` would send your claude.ai login token to the server. Such agents also get a separate config folder.
- Provider, model and tools live outside the agent folder.
- Members on your Claude login start with every tool Claude Code has and no permission checks, including running commands and messaging your other Claude sessions on this machine. Untick "everything" in the form, or `/tools <name> Read,Grep`, to limit one; `/tools <name> all` gives it back. Planning and discussion turns are look-only either way, and guest messages are kept from these members until `/guests allow`.
- Other connections start with read-only tools, local ones with none.
- A limited member with `Write`/`Edit` cannot edit shared skills, its own `agent.md` or `.claude/`.
- `Bash` removes those protections: it can change anything you can.
- Skip permissions removes every check. A member can then touch anything your account can, and other members' text (or a web page it reads) can talk it into doing so. Use it in a container or a throwaway checkout.
- Codex and Gemini agents rely on their own CLI's sandbox.
- A LAN server over plain `http` sends the chat unencrypted.
- `council serve` gives its key holder your rights. It only accepts its own page with that key. See [In a browser](#in-a-browser).

## Limits

- Cost is tracked only for Claude on Anthropic. Other providers show nothing, so the room budget does not limit them.
- Claude Code may load `CLAUDE.md` and `AGENTS.md` files from folders above the room.
- Used in practice on Linux only. On Windows, stopping a member ends its processes at once, without asking them to finish first.
- Not verified: the Codex and Gemini adapters, MCP servers at a URL, the Cloudflare guest options, and the guest page in a real browser.

## More

- [AGENTS.md](AGENTS.md): notes for working on the code.
- [docs/research.md](docs/research.md): the background research and sources behind the design.

## License

[Apache License 2.0](LICENSE). Copyright 2026 Andreas Pettersson, see [NOTICE](NOTICE).
