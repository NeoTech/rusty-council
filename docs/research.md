# Agent council: research for a Rust TUI over the `claude` CLI

Date: 2026-12-07. Machine: Linux, `claude` 2.1.337 (only agent CLI installed).

## How to read this report

Every claim carries one of these labels:

| Label | Meaning |
| :- | :- |
| **[V]** | Verified on this machine today, by running `claude` 2.1.337 in a scratch directory (about 20 Haiku calls, roughly $0.02 in total) or against a local stub HTTP server. |
| **[D]** | Stated in official documentation or a primary source fetched today. Not run here. |
| **[S]** | From a web search summary or third-party page fetched today. Lower confidence. |
| **[R]** | Recalled from memory, not re-fetched today. Check before relying on it. |
| **[I]** | My inference or design judgement. |

Nothing about `codex`, `gemini`, `opencode`, Ollama, LM Studio, vLLM, llama.cpp, LiteLLM or OpenRouter was run here: none are installed and no local server was listening. All of that is [D], [S] or [R].

---

## 1. Summary of recommendations

1. **Default to a moderated fan-out, not a free-for-all chat.** The human's message goes to the addressed agents (or all, if none addressed) in parallel, each answering independently without seeing the others' answers for that round. Agent-to-agent replies happen only in an explicit, bounded "discuss" round. The evidence says independent answers plus aggregation capture most of the gain, and that open debate adds cost and conformity. [I, from section 2]
2. **Make differences real.** Same-model agents with different names converge. Give agents different roles, tools, information (their own folder and notes) and, where available, different models or providers. [I, from section 2]
3. **Give every agent a way to say nothing.** A literal `PASS` reply, suppressed in the room view, is the cheapest loop-breaker. [I; a `PASS` instruction was sent in one test but the agent chose to answer, so adherence is untested]
4. **Hard limits in the TUI, not in prompts.** At most 1 discuss round by default (configurable to 2-3), an agent-to-agent hop budget per human message, a per-turn `--max-budget-usd`, and a per-room budget. The room goes quiet when the budget is spent or everyone passes. [I]
5. **Feed deltas, never the whole transcript.** Each agent has a cursor into the shared transcript. Its next user message contains only the lines since its cursor. Its own session history holds the rest, and prompt caching makes that history cheap to re-read. [V for the mechanics, I for the design]
6. **Synthesis is on demand.** A `/synthesize` command asks one designated chair (or a fresh, tool-less one-shot call) to merge the round, with speaker labels removed. Do not synthesize every message. [I]
7. **Spawn one `claude -p` per turn with `--resume <session-id>`** to start with. It is simple, crash-safe, and verified to keep memory across processes. Keep the backend behind a trait so a long-lived `--input-format stream-json` process can replace it later. [V + I]
8. **One canonical agent definition per agent, rendered per backend.** `agents/<name>/agent.md` is the source of truth. The TUI renders it to `.claude/agents/<name>.md` (Claude), `AGENTS.md` (Codex, opencode) or `GEMINI.md` (Gemini). [I]
9. **Have the TUI write the definition file, not the agent.** Ask the model for the definition as structured output (`--json-schema`) and write it from Rust. It avoids permission prompts on `.claude/` paths and gives you validation. [I; `--json-schema` is in `--help`, [V]]
10. **Set provider credentials in the child process environment at spawn, never in a per-folder `settings.json`**, and never set `ANTHROPIC_BASE_URL` without also setting `ANTHROPIC_AUTH_TOKEN`. Without the token, the user's claude.ai OAuth token is sent to the custom URL. [V]
11. **Share skills through per-agent symlinks**: `agents/<name>/.claude/skills -> ../../../skills` and `agents/<name>/.agents/skills -> ../../../skills`. Verified for Claude; documented for Codex, Gemini and opencode. [V + D]

---

## 2. Deliberation patterns and the evidence

### 2.1 Patterns

| Pattern | Shape | Source |
| :- | :- | :- |
| Karpathy's llm-council | Stage 1: each model answers separately. Stage 2: each model ranks the others' answers "in accuracy and insight", with identities anonymized "so that the LLM can't play favorites". Stage 3: a designated Chairman model compiles one final answer. Mixed models through OpenRouter. | [D] [README](https://github.com/karpathy/llm-council) |
| Multi-agent debate (Du et al.) | Several instances answer, read each other's answers, revise over rounds until they agree. | [S] [arXiv 2305.14325](https://arxiv.org/abs/2305.14325), ICML 2024 |
| Mixture-of-Agents | Layers of "proposer" models, then an "aggregator" model that synthesizes rather than picks. | [S] [arXiv 2406.04692](https://arxiv.org/pdf/2406.04692) |
| Self-MoA | The same aggregation, but all proposals come from the single best model sampled several times. | [S] [arXiv 2502.00674](https://arxiv.org/abs/2502.00674) |
| Round table with confidence (ReConcile) | Diverse models discuss, each states a confidence, final answer by confidence-weighted vote. | [R] arXiv 2309.13007 |
| Moderator or group-chat manager | A manager picks the next speaker (round robin, by mention, or by a model call). AutoGen's GroupChat is the usual example. | [R] |
| Adversarial roles | One agent is told to disagree (devil's advocate), a judge decides. | [R] Liang et al., arXiv 2305.19118 |

Karpathy describes llm-council as "99% vibe coded as a fun Saturday hack" and says he will not support it. Treat it as a design sketch, not as evidence. [D]

### 2.2 What improves answers

- **Independent samples plus aggregation.** Du et al. report that debate beats single-model baselines on six reasoning and factuality tasks, and that both more agents and more rounds helped. [S] Later work finds most of that gain is from having several samples: Huang et al. find debate "only slightly better than self-consistency with the same number of agents", and worse than majority voting at equal response counts. [S] [arXiv 2310.01798](https://arxiv.org/pdf/2310.01798)
- **Synthesis by an aggregator.** MoA's result is that models write better answers when shown other models' answers, even weaker ones. [R: the paper reports 65.1% on AlpacaEval 2.0 against 57.5% for GPT-4o; not re-fetched]
- **Quality over diversity.** Self-MoA reports a 6.6% improvement over mixed MoA on AlpacaEval 2.0 and 3.8% on average across MMLU, CRUX and MATH. The authors' explanation: mixing in weaker models lowers average proposal quality, and aggregation is sensitive to that. Mixed models won only narrowly (0.17% and 0.35%) on a constructed task where each model was best at a different subtask. [S]
- **Anonymizing peers.** Choi, Zhu and Li find identity bias is widespread in debate, that sycophancy toward peers is far more common than self-bias, and that removing identity markers reduces it. [D, abstract only] [arXiv 2510.07517](https://arxiv.org/abs/2510.07517). Related: evaluator models recognize and favour their own outputs. [R] Panickssery et al., arXiv 2404.13076
- **Distinct lenses and adversarial framing.** Anthropic's own agent-teams guidance recommends giving each teammate "a distinct lens so they don't overlap", and having investigators "try to disprove each other's theories", because "sequential investigation suffers from anchoring". [D] [agent teams](https://code.claude.com/docs/en/agent-teams)

### 2.3 What fails

| Failure | Evidence | Mitigation in the TUI |
| :- | :- | :- |
| Sycophantic convergence | "Talk Isn't Always Cheap" finds debate can produce worse answers than a single agent; a study it cites finds disagreement falls as rounds go on and that correlates with worse results. [S] [arXiv 2509.05396](https://arxiv.org/html/2509.05396v2) | First answers are blind. Discuss rounds are short. Critique prompts ask for the strongest objection, not for agreement. |
| No gain for the cost | "Stop Overvaluing Multi-Agent Debate" finds debate often fails to beat chain-of-thought or self-consistency while using much more compute, and argues for model heterogeneity. [S] [arXiv 2502.08788](https://arxiv.org/html/2502.08788v3) | Default to one round. Make debate opt-in per question. |
| Groupthink in same-model councils | Follows from the two rows above plus Self-MoA: same-model agents are correlated samples. [I] | Vary role, tools, information and model. Do not expect five identical Sonnets to disagree usefully. |
| Token blow-up | Agent teams "use significantly more tokens than a single session"; "token costs scale linearly" with teammates. [D] Anthropic's research-system post put multi-agent at roughly 15 times chat token use. [R] | Delta feeding, pass, budgets, small models for chatter. |
| Endless agent-to-agent replies | No paper needed: every agent that is shown a message and asked to respond will respond. amterp/council has no documented loop limit. [D, absence in README] | Agents never trigger each other implicitly. Only the human, an explicit `@mention` within the hop budget, or a discuss round does. |
| Chair bias | The chair is one model with one view; in llm-council it both ranks and synthesizes. [I] | Strip names before synthesis; let the human pick the chair; show dissent in the synthesis. |

### 2.4 Same-model or mixed-model

- The debate literature leans toward heterogeneity as the thing that makes debate worth it. [S, 2502.08788]
- The aggregation literature (Self-MoA) says mixing is only worth it when the added models are about as good as the best one, or better at something specific. [S]
- Practical reading [I]: a council of one strong model with different roles is a reasonable default and is what a Claude-only install gives you. Add other providers for the questions where a second strong model has a different training history (second opinions, review), not to pad the room with weaker local models. A weak local model is fine as a cheap specialist (a summarizer, a note-taker), not as a voting peer.

---

## 3. Existing tools

| Tool | What it does | Borrow | Avoid |
| :- | :- | :- | :- |
| [Claude Code agent teams](https://code.claude.com/docs/en/agent-teams) [D] | Experimental, official. A lead session spawns teammates; each has a JSON mailbox at `~/.claude/teams/{team}/inboxes/{agent}.json` and a shared task list; idle notifications carry the final answer to the lead. | Mailbox per agent; reserved human identity; "start with 3-5 teammates"; idle notification as the turn boundary. | Not usable as the engine: teammates need an interactive session ("In non-interactive mode with the `-p` flag ... Claude doesn't spawn teammates"), they are not restored on resume, and there is one team per session. |
| [amterp/council](https://github.com/amterp/council) [D] | Go CLI. Session is an append-only `events.jsonl`. Claude Code instances join through an installed skill, run `council status` to read and `council post --after N` to write. `--after N` is optimistic locking: the post fails if anything arrived since event N. Humans post as the reserved name "Moderator". | Append-only JSONL transcript; event sequence numbers; reserved human name; optimistic `after` check. | Agents drive themselves by polling through Bash, so turn-taking depends on model behaviour and nothing bounds the loop. |
| [david/council-cli](https://pypi.org/project/council-cli/) [S] | Two Claude Code instances alternate rounds and tag each point AGREE, DISAGREE or REFINE. | Structured stance tags make convergence measurable. | Two-agent only. |
| [seeARMS/council](https://github.com/seeARMS/council), [yogirk/agent-council](https://github.com/yogirk/agent-council), [agentic-box/owlex](https://github.com/agentic-box/owlex), [agents-council](https://github.com/0xwilliamortiz/agents-council/wiki) [S] | One-shot: ask codex, claude and gemini CLIs the same question in parallel, optionally cross-review, then the invoking agent synthesizes as chairman. | Confirms the native-CLI route for other providers is workable. | No persistent agents, no chat. |
| [claude-squad](https://github.com/smtg-ai/claude-squad), [tenex](https://docs.rs/crate/tenex/1.0.7), [hive](https://github.com/lucascaro/hive), ntm, tmai, pitboss, [tmux-ide](https://github.com/wavyrai/tmux-ide) [S] | Session managers: each agent is an interactive CLI in a tmux pane or git worktree; the TUI shows status and lets you approve prompts. | Per-agent status (busy, waiting, failed); isolated work directories. | Screen-scraping tmux panes. These show agents side by side; none has a shared conversation. Use stream-json instead. |

No tool found combines persistent per-folder agents, a shared room, and bounded turn-taking. [S: two searches, not exhaustive]

---

## 4. Driving the `claude` CLI

### 4.1 Flags confirmed in `claude --help` (2.1.337) [V]

| Flag | Notes |
| :- | :- |
| `-p, --print` | Non-interactive. Skips the workspace trust dialog. |
| `--output-format text\|json\|stream-json` | `stream-json` needs `--verbose` with `-p`. [D; all test runs used both] |
| `--input-format text\|stream-json` | "realtime streaming input". |
| `--include-partial-messages` | Adds `stream_event` lines (token deltas). |
| `--replay-user-messages` | Echoes stdin user messages on stdout. |
| `-r, --resume [id\|name]`, `-c, --continue`, `--fork-session` | |
| `--session-id <uuid>` | Must be a valid UUID. |
| `--agent <name>`, `--agents <json-or-file>` | |
| `--system-prompt`, `--append-system-prompt` | `-file` variants exist in the docs [D]; not listed in `--help`. |
| `--system-prompt-snapshot on\|off` | See 4.6. |
| `--permission-mode acceptEdits\|auto\|bypassPermissions\|manual\|dontAsk\|plan` | `default` is accepted as an alias of `manual`. [D] |
| `--permission-prompts host\|none` | |
| `--allowedTools`, `--disallowedTools`, `--tools` | |
| `--setting-sources user,project,local` | |
| `--settings <file-or-json>` | |
| `--add-dir`, `--plugin-dir`, `--mcp-config`, `--strict-mcp-config` | |
| `--model`, `--fallback-model`, `--effort` | |
| `--max-budget-usd`, `--json-schema`, `--no-session-persistence` | Print mode only. |
| `--bare`, `--restricted`, `--safe-mode` | |
| `-n, --name` | Display name; resumable by name. |

`--max-turns` and `--permission-prompt-tool` are in the [CLI reference](https://code.claude.com/docs/en/cli-reference) [D] but not in this version's `--help` output. Not tested.

### 4.2 Behaviour verified by test [V]

All in a nested scratch directory `room/agents/alice`, with `.claude/agents/alice.md` in it.

1. **`--agent alice` picks up `./.claude/agents/alice.md`.** The init event listed `"agents":["alice","claude","Explore",...]` and `"tools":["Read","Grep","Glob"]`, matching the file's `tools:` line. The agent signed replies as instructed in the file body.
2. **Not verified: whether `--model` on the command line overrides `model:` in the agent file.** Both said haiku in my test, so the run cannot tell them apart.
3. **`--session-id <new uuid>` then `--resume <same uuid>` from the same cwd keeps memory.** A second process, asked "what was my very first question", answered correctly.
4. **`total_cost_usd` is cumulative for the conversation across resumes** (0.00095 after run 1; 0.00120 and 0.00160 after the two turns of run 2). The docs say the same. [D] For per-turn cost use the result's `model_usage_since_last_result`, or subtract.
5. **`--input-format stream-json` keeps one process alive for several turns.** Two user lines written to stdin six seconds apart produced two complete turns, each ending in its own `result` line, and each preceded by its own `system/init` line. The process exited 0 when stdin closed.
6. **stdin must be closed or redirected in text mode.** With stdin inherited and idle, the CLI waits 3 seconds and prints `Warning: no stdin data received in 3s, proceeding without it.` to stderr. Spawn with `Stdio::null()` unless using stream-json input.
7. **`--permission-mode dontAsk` confines reads to the cwd.** The agent reported its listing of the parent folder was denied. Agents that need the shared council folder need `--add-dir`.
8. **`--tools ""` removes all built-in tools.** Init showed an empty built-in list; MCP connector tools are separate.
9. **`--setting-sources`** (10 parallel runs, counting skills in the init event):

   | Value | Project skills and agents | User skills | claude.ai MCP connectors |
   | :- | :- | :- | :- |
   | (default) | loaded | loaded | 4 listed |
   | `project` | loaded | not loaded | 4 listed |
   | `user` | not loaded | loaded | 0 |
   | `""` | not loaded | not loaded | 0 |

10. **CLAUDE.md is not loaded from a session scratchpad.** The debug log said: `[CLAUDE.md] not loading .../scratchpad/t/room/CLAUDE.md: it ... is in a session's scratchpad, a folder laid out like one (claude/<project>/<session id>/scratchpad or claude/s/<12 digits>/scratchpad), or a folder named .artifact-work.` Consequence: I could not confirm parent CLAUDE.md loading end to end. The same log shows the loader probing `CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md` and `AGENTS.md` in the cwd and in each ancestor directory, which matches the documented walk. Do not name a council folder `.artifact-work`.
11. **Transcripts are stored per cwd** at `~/.claude/projects/<cwd with slashes as dashes>/`. The init event's `memory_paths.auto` showed the same slug for auto memory.

### 4.3 Documented behaviour not tested here [D]

- **CLAUDE.md discovery.** "Claude Code loads `CLAUDE.md` and `CLAUDE.local.md` from your current working directory and every directory above it." Files are concatenated, ordered "from the filesystem root down to your working directory", so the agent folder's file is read last. Subdirectory files load on demand when Claude reads a file there. `claudeMdExcludes` (a settings array of globs on absolute paths) skips specific files. [memory](https://code.claude.com/docs/en/memory)
  - Design consequence [I]: `council/CLAUDE.md` is a shared charter every Claude agent sees. `council/agents/<name>/CLAUDE.md` is private to one agent. Anything above the council root (`~/Projects/CLAUDE.md`, and the user file `~/.claude/CLAUDE.md`) also loads; exclude with `claudeMdExcludes` if unwanted.
- **`--agent` and the system prompt.** "Unless the agent's prompt is empty, a custom subagent's system prompt replaces the default Claude Code system prompt entirely, the same way `--system-prompt` does. `CLAUDE.md` files and project memory still load through the normal message flow, even when the agent's definition sets `omitClaudeMd`." [sub-agents](https://code.claude.com/docs/en/sub-agents). In my test the cached prefix with `--agent` was about 4,300 tokens, consistent with a small prompt. [V]
- **`--append-system-prompt` can be combined with a replacement prompt.** [CLI reference](https://code.claude.com/docs/en/cli-reference)
- **Agent file frontmatter.** Required: `name`, `description`. Optional: `tools`, `disallowedTools`, `model` (`sonnet`, `opus`, `haiku`, `fable`, full ID, `inherit`), `permissionMode`, `maxTurns`, `autoCompactWindow`, `skills`, `mcpServers`, `hooks`, `memory` (`user`, `project`, `local`), `background`, `omitClaudeMd`, `effort`, `isolation`, `color`, `initialPrompt`, `experimental`. Unknown fields are silently ignored. `initialPrompt` is "auto-submitted as the first user turn when this agent runs as the main session agent".
- **Agent lookup order.** Managed settings, then `--agents`, then `.claude/agents/`, then `~/.claude/agents/`, then plugins. For nested project folders, "the definition closest to the working directory" wins.
- **`--agents` JSON.** `{"name": {"description": "...", "prompt": "...", "tools": [...], "model": "..."}}`; with `-p` it may be a file path (v2.1.281+).
- **`memory: project`** gives the agent `.claude/agent-memory/<name>/`, loads the first 200 lines or 25KB of its `MEMORY.md`, and adds Read, Write and Edit to its tools.
- **Permissions in `-p`.** With no mode set a `-p` run starts in Manual mode, and "a call that needs approval is denied unless something approves it". `dontAsk` denies everything that would prompt; reads in working directories and a read-only command set still run. `acceptEdits` also allows file writes and `mkdir`, `touch`, `mv`, `cp`. Denials appear as `permission_denied` system messages and in the result's `permission_denials`. [headless](https://code.claude.com/docs/en/headless)
- **Tool flags.** `--tools` restricts which built-in tools exist and does not affect MCP tools. `--allowedTools` pre-approves, using rule syntax such as `Bash(git diff *)`. `--disallowedTools` with a bare name removes the tool; `"mcp__*"` removes all MCP tools.
- **`--resume` scope.** A session ID is searched in the current project directory, then "every other project on this machine" (v2.1.223+). The absolute path of a `.jsonl` transcript is also accepted.
- **SIGTERM** exits 143 and leaves the turn unfinished with no result. Send SIGINT first to end the turn cleanly.
- **`--bare`** skips CLAUDE.md, hooks, skills discovery and OAuth: "Anthropic auth is strictly ANTHROPIC_API_KEY or apiKeyHelper". Not usable with a claude.ai subscription login. The docs say it "will become the default for `-p` in a future release", so pass explicit flags rather than relying on today's defaults. [I]
- **A `-p` run in an untrusted folder still runs that folder's hooks and MCP servers** from `.claude/settings.json` and `.mcp.json`. Agent folders are therefore trusted code locations. [D]

### 4.4 stream-json output: real lines

Captured from `claude -p ... --output-format stream-json --verbose` on 2.1.337. Long arrays and signatures are cut with `…`; nothing else is changed. [V]

First line of every turn, `system/init`:

```json
{"type":"system","subtype":"init","cwd":"/tmp/…/room/agents/alice","session_id":"e67669ad-6784-4f86-b389-a78b9e644d70","tools":["Read","Grep","Glob"],"mcp_servers":[{"name":"claude.ai Claude Docs","status":"connected","source":"claudeai"},…],"model":"claude-haiku-5-5","permissionMode":"dontAsk","slash_commands":[…],"apiKeySource":"none","claude_code_version":"2.1.337","output_style":"default","agents":["alice","claude","Explore","general-purpose","Plan","statusline-setup","web-fetch"],"skills":[…],"plugins":[…],"capabilities":["interrupt_receipt_v1",…],"uuid":"3216716d-b7c5-4007-949f-10a41cdc102d","memory_paths":{"auto":"/home/…/.claude/projects/-tmp-…-room-agents-alice/memory/"},…}
```

Progress lines that can be ignored or shown as a spinner:

```json
{"type":"system","subtype":"status","status":"requesting","session_id":"e67669ad-…","uuid":"e5cd1d67-…","written_at":"2026-12-07T21:27:53.347Z"}
{"type":"system","subtype":"thinking_tokens","estimated_tokens":50,"estimated_tokens_delta":50,"session_id":"e67669ad-…","uuid":"7529a037-…"}
{"type":"rate_limit_event","rate_limit_info":{"status":"allowed",…},"uuid":"…","session_id":"…"}
```

One `assistant` line per completed content block. A thinking block arrives first, with empty `thinking` text and a signature; then the text block. Both carry the same `message.id`:

```json
{"type":"assistant","message":{"model":"claude-haiku-5-5","id":"msg_…","type":"message","role":"assistant","content":[{"type":"thinking","thinking":"","signature":"CAQS5Qc…"}],"stop_reason":null,"usage":{…}},"parent_tool_use_id":null,"session_id":"e67669ad-…","uuid":"…"}
{"type":"assistant","message":{"model":"claude-haiku-5-5","id":"msg_…","type":"message","role":"assistant","content":[{"type":"text","text":"I have no room or agent codeword in my context, so I won't guess one. I'm Alice, a skeptical council member.\n\n-- Alice"}],"container":null,"stop_reason":null,"stop_sequence":null,"stop_details":null,"usage":{"input_tokens":2,"cache_creation_input_tokens":4292,"cache_read_input_tokens":0,"cache_creation":{"ephemeral_5m_input_tokens":0,"ephemeral_1h_input_tokens":4292},"output_tokens":9,"service_tier":"standard","inference_geo":"global","speed":"standard"},"input_transformations":[],"diagnostics":null,"context_management":null},"parent_tool_use_id":null,"session_id":"e67669ad-6784-4f86-b389-a78b9e644d70","uuid":"f0350c00-e453-475e-b1d0-2ff3a1ced2cc","timestamp":"2026-12-07T21:26:26.126Z","request_id":"req_…"}
```

Last line of every turn, `result` (keys in the order emitted; `usage`, `modelUsage` and `subagent_stats` cut):

```json
{"duration_api_ms":1398,"stop_reason":"end_turn","session_id":"e67669ad-6784-4f86-b389-a78b9e644d70","total_cost_usd":0.0009486000000000001,"usage":{"input_tokens":2,"cache_creation_input_tokens":4292,"cache_read_input_tokens":0,"output_tokens":180,"output_tokens_details":{"thinking_tokens":135},…},"modelUsage":{"claude-haiku-5-5":{"inputTokens":2,"outputTokens":180,"cacheReadInputTokens":0,"cacheCreationInputTokens":4292,"costUSD":0.0009486000000000001,"contextWindow":1000000,"maxOutputTokens":128000,…}},"permission_denials":[],"terminal_reason":"completed","is_error":false,"num_turns":1,"subtype":"success","api_error_status":null,"result":"I have no room or agent codeword in my context, so I won't guess one. I'm Alice, a skeptical council member.\n\n-- Alice","ttft_ms":1395,"type":"result","duration_ms":1579,"uuid":"21c920d4-…","model_usage_since_last_result":{…},…}
```

With `--include-partial-messages`, token deltas arrive as `stream_event` lines wrapping raw API events:

```json
{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}},"session_id":"e67669ad-…","parent_tool_use_id":null,"uuid":"841029f3-…","api_message_id":"msg_…"}
{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Asked for room"}},"session_id":"e67669ad-…","parent_tool_use_id":null,"uuid":"2fe03617-…","api_message_id":"msg_…"}
{"type":"stream_event","event":{"type":"message_delta","delta":{"stop_reason":"end_turn","stop_sequence":null,"stop_details":null,"container":null},"usage":{"input_tokens":2,"cache_creation_input_tokens":328,"cache_read_input_tokens":4292,"output_tokens":284,"output_tokens_details":{"thinking_tokens":257},…},"context_management":{"applied_edits":[]}},"session_id":"e67669ad-…","parent_tool_use_id":null,"uuid":"00c8820e-…","api_message_id":"msg_…"}
{"type":"stream_event","event":{"type":"message_stop"},"session_id":"e67669ad-…","parent_tool_use_id":null,"uuid":"0f5832b8-…","api_message_id":"msg_…"}
```

An API failure still exits 0 and reports through the result line (seen against the stub server): `"is_error":true,"api_error_status":400,"result":"API Error: 400 council test stub"`. Check `is_error`, not the exit code. [V]

Other documented line types [D]: `system/api_retry` (`attempt`, `max_retries`, `retry_delay_ms`, `error_status`, `error`), `permission_denied` system messages, `user` lines carrying `tool_result` blocks, and subagent messages with a non-null `parent_tool_use_id`. Tool-use lines were not captured here because the tests used no tools.

Parsing advice [I]: deserialize into an enum on `type` with a catch-all variant, and use `#[serde(default)]` everywhere. The line set changed across the releases named in the docs and non-JSON lines can appear on stderr (`⚠ claude.ai connectors are disabled …`, `[claude-code:unrecognized_model] {…}` were both seen [V]). Read stderr separately.

### 4.5 stream-json input: real lines [V]

Both shapes were accepted on stdin, one JSON object per line:

```json
{"type":"user","message":{"role":"user","content":"[room] human: What was my very first question to you in this session? Answer in 8 words max."}}
{"type":"user","message":{"role":"user","content":[{"type":"text","text":"[room] bob: I think we should use SQLite.\n[room] human: @alice thoughts? If you have nothing to add reply exactly PASS."}]}}
```

With `--replay-user-messages` each is echoed with identifiers added:

```json
{"type":"user","message":{"role":"user","content":"[room] human: What was my very first question to you in this session? Answer in 8 words max."},"session_id":"e67669ad-6784-4f86-b389-a78b9e644d70","parent_tool_use_id":null,"uuid":"61ff5a28-a869-477e-993e-f9fb4a5bbbcc","timestamp":"2026-12-07T21:27:53.315Z","isReplay":true}
```

Command used:

```bash
claude -p --resume "$SID" --agent alice --model haiku \
  --input-format stream-json --output-format stream-json --verbose \
  --include-partial-messages --replay-user-messages \
  --permission-mode dontAsk --max-budget-usd 0.3
```

Not tested: interrupting a turn over stdin (the init `capabilities` list names `interrupt_receipt_v1` and similar, so a control protocol exists, but its message shapes are documented for the Agent SDK, not the CLI), and what happens when a message is written while a turn is running. `--max-turns` docs imply such a message is queued. [D]

### 4.6 Things that will bite

- **The system prompt is frozen per conversation.** "Claude Code builds the system prompt once, on a conversation's first request ... every later request uses that recorded prompt, including after you return to the conversation with `--resume`", until compaction. [D] So editing an agent's definition does not affect its existing session unless you pass `--system-prompt-snapshot off` or start a new session. Whether this covers the `--agent` body exactly as it covers `--system-prompt` is my reading, not tested. [I]
- **`--max-budget-usd` does not count restored spend.** "Totals restored from earlier runs don't count toward it", and spend can pass the cap. [D] It is a per-process cap, which suits one process per turn.
- **Auto memory is on by default** and is per cwd, so each agent folder gets its own. Disable with `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` or `"autoMemoryEnabled": false` if the agent's own notes file is meant to be the only memory. [D]
- **claude.ai connectors load into every agent** under default settings (4 MCP servers in the init event). They add tools and tokens. `--strict-mcp-config` or `--setting-sources project` behaviour differs: `project` alone still listed them. [V] Use `--strict-mcp-config` to drop them. [D, not tested]
- **Writing under `.claude/`.** `--restricted` "lets only a person or the configured permission handler approve writes to settings, git and tool-configuration files" [V, help text], and I recall normal modes also treat most of `.claude/` as protected, with exceptions for `agents`, `commands` and `skills`. [R] This is the reason for recommendation 9.

### 4.7 Suggested invocation

Create (TUI writes the definition from structured output):

```bash
cd council/agents/<name>
claude -p "<creation prompt containing the user's description>" \
  --model sonnet --tools "" --permission-mode dontAsk \
  --output-format json \
  --json-schema '{"type":"object","properties":{"name":{"type":"string"},"description":{"type":"string"},"tools":{"type":"array","items":{"type":"string"}},"prompt":{"type":"string"}},"required":["name","description","prompt"]}' \
  --no-session-persistence < /dev/null
# read .structured_output, validate, write agent.md and .claude/agents/<name>.md
```

Each turn:

```bash
cd council/agents/<name>
claude -p "<delta block>" \
  --agent <name> \
  --resume <session uuid>            # first turn: --session-id <new uuid> instead
  --append-system-prompt "<room protocol, identical for all agents>" \
  --output-format stream-json --verbose --include-partial-messages \
  --permission-mode dontAsk --add-dir ../.. \
  --max-budget-usd <per-turn cap> < /dev/null
```

`--json-schema` with `--tools ""` and `--no-session-persistence` are in `--help` but this exact combination was not run. [I]

---

## 5. Other providers

### 5.1 Route A: native agent CLIs

None installed here. Everything in this subsection is [D] unless marked.

| | Codex (`codex`) | Gemini (`gemini`) | opencode (`opencode`) |
| :- | :- | :- | :- |
| Headless | `codex exec "<prompt>"`; prompt from stdin if omitted, `codex exec -` forces stdin | `gemini -p "<prompt>"`; also headless when not a TTY | `opencode run "<prompt>"` [S] |
| Streaming JSON | `--json` (JSONL) | `--output-format stream-json` (also `json`, `text`) | `--format json` (NDJSON "raw JSON events") [S] |
| Event types | `thread.started`, `turn.started`, `turn.completed`, `turn.failed`, `item.*`, `error` | `init`, `message`, `tool_use`, `tool_result`, `error`, `result` | not documented in what I fetched |
| Final text | last `item.completed` of agent-message type [R]; or `-o <file>` writes the last message | `message` chunks; `result` has aggregated stats | unknown |
| Usage | `turn.completed.usage`: `input_tokens`, `cached_input_tokens`, `output_tokens`, `reasoning_output_tokens` | `result`: per-model token usage | unknown |
| Session id | `thread_id` in `thread.started` | session ID in `init` | unknown |
| Resume | `codex exec resume <SESSION_ID> "<prompt>"`, or `resume --last` | `gemini -r "<session-id>" "<prompt>"`, `-r latest`, `--list-sessions` | `--session <id>` / `-s`, `--continue` / `-c`, `--fork` [S] |
| Instruction file | `AGENTS.md`; per directory checks `AGENTS.override.md` then `AGENTS.md`; concatenated root-down; global one in `~/.codex`; stops at `project_doc_max_bytes` (32 KiB default) [S] | `GEMINI.md` (hierarchical loading from parent folders [R]) | `AGENTS.md` [R] |
| Sandbox and approval | Read-only sandbox by default in `exec`. `--sandbox workspace-write`, `--sandbox danger-full-access`. "`--full-auto` is no longer supported." | `--approval-mode default\|auto_edit\|yolo\|plan`; `--sandbox`; `--yolo` and `--allowed-tools` are deprecated | unknown |
| Other flags | `--skip-git-repo-check` (Codex requires a git repo otherwise), `-C`, `--add-dir`, `--ephemeral`, `--output-schema`, `--ignore-user-config` | `-m` (`auto`, `pro`, `flash`, `flash-lite`, or a full name), `--include-directories` | |
| Exit codes | 0 success, 1 error [S] | 0, 1 error, 42 input error, 53 turn limit | |
| Auth | Saved login reused; `CODEX_API_KEY=<key>` for one `exec` run | `GEMINI_API_KEY` or cached Google login [R] | `opencode auth list` (`--format json`) [S] |
| Login check | `codex login status`; prints "Not logged in" and exits 1 when not [S, third-party guide] | none found; run a one-token prompt and check the exit code [I] | `opencode auth list --format json` [S] |

Real sample lines for Codex, from the [non-interactive docs](https://learn.chatgpt.com/docs/non-interactive-mode):

```json
{"type":"thread.started","thread_id":"0199a213-81c0-7800-8aa1-bbab2a035a53"}
{"type":"turn.started"}
{"type":"item.started","item":{"id":"item_1","type":"command_execution","command":"bash -lc ls","status":"in_progress"}}
```

The Gemini docs page I fetched lists the event types but gives no sample lines. [headless](https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/headless.md), [CLI reference](https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/cli-reference.md)

**Detection** [I]: search `PATH` for each binary (in Rust, the `which` crate or a manual walk; do not shell out). Then run `<bin> --version` with a short timeout and record it. Then the login check from the table. For Claude, `claude auth status` prints JSON with `loggedIn`, `authMethod`, `apiProvider`, `subscriptionType` and `loginExpiresAt` [V]; it also prints the account email and organization name, so do not log its raw output.

**Adapter shape** [I]:

```rust
trait Backend {
    fn detect() -> Option<Detected>;                 // path, version
    fn auth(&self) -> AuthState;                     // LoggedIn { method }, LoggedOut, Unknown
    fn render_definition(&self, def: &AgentDef, dir: &Path) -> io::Result<()>;
    fn spawn_turn(&self, dir: &Path, session: Option<&SessionRef>, input: &str, limits: &Limits)
        -> io::Result<TurnHandle>;                   // stream of normalized events
}
enum Event { SessionStarted(SessionRef), TextDelta(String), Text(String),
             ToolStarted{..}, ToolFinished{..}, Denied{..},
             Usage{input: u64, output: u64, cost_usd: Option<f64>},
             Done{ok: bool, error: Option<String>} }
```

Only Claude reports cost in dollars. For the others, compute from tokens with a price table or show tokens only. Budgets across providers should therefore be enforceable in tokens as well as dollars. Build the Codex and Gemini adapters against captured fixtures from a machine that has them; the schemas above are from docs and may have moved.

### 5.2 Route B: `claude` pointed at another endpoint

**What Anthropic supports** [D, [llm-gateway](https://code.claude.com/docs/en/llm-gateway)]: "Any gateway that exposes a supported API format works. Anthropic doesn't endorse, maintain, or audit third-party gateway products, and doesn't support routing Claude Code to non-Claude models through any gateway." OpenRouter's own guide agrees: Claude Code "is optimized for Anthropic models and may not work correctly with other providers." So Route B to Claude models through a gateway is supported; Route B to GPT, Gemini or local models works at your own risk.

**What the endpoint must serve** [D, [protocol guide](https://code.claude.com/docs/en/llm-gateway-protocol)]: `POST /v1/messages` (Claude Code posts to `/v1/messages?beta=true`), optionally `/v1/messages/count_tokens` (falls back to a character estimate), optionally `GET /v1/models?limit=1000` for model discovery. It also receives a `HEAD /api/hello` warm-up it may reject. The stub server saw `HEAD /api/hello` and `POST /v1/messages?beta=true`; it saw no `count_tokens` or `/v1/models` request in these short runs. [V]

**What Claude Code sends** [V, stub server, 2.1.337]:

- Body keys: `context_management`, `max_tokens`, `messages`, `metadata`, `model`, `output_config`, `stream`, `system`, `thinking`, `tools`.
- `thinking` was `{"type":"adaptive","display":"updates"}`, including for an unknown model ID. The docs confirm unknown IDs are treated "as current models that receive the field".
- `anthropic-beta` with a custom token: `claude-code-20250219,interleaved-thinking-2025-05-14,context-management-2025-06-27,mid-conversation-tool-changes-2026-07-01,inline-tools-2026-09-15,advisor-tool-2026-03-01,thinking-token-count-2026-05-13,effort-2025-11-24,thinking-display-updates-2026-08-18`.
- On a 400 it retried twice on its own, each time dropping some betas and the thinking `display` field, before reporting the error.

**Servers** (none run here):

| Server | Anthropic `/v1/messages` | Notes |
| :- | :- | :- |
| Ollama | Yes. `ANTHROPIC_BASE_URL=http://localhost:11434`, `ANTHROPIC_AUTH_TOKEN=ollama` ("required but ignored") | Supports streaming, tools, thinking blocks, base64 images. Not supported: `tool_choice`, `count_tokens`, prompt caching (`cache_control`), `metadata`, PDFs, stream error events. `budget_tokens` accepted, not enforced. [D] [docs](https://docs.ollama.com/api/anthropic-compatibility) |
| LM Studio | Yes, from 0.4.1, default port 1234 | [S] [docs](https://lmstudio.ai/docs/developer/anthropic-compat) |
| llama.cpp server | Yes, since January 2026; converts to its OpenAI path internally | A third-party write-up calls streaming and Anthropic-specific fields rougher than Ollama or LM Studio. [S] [announcement](https://huggingface.co/blog/ggml-org/anthropic-messages-api-in-llamacpp) |
| vLLM | Yes, version dependent | A forum thread reports some Claude Code requests rejected by some versions; common fix is LiteLLM in front. [S] |
| LiteLLM proxy | Yes; the usual translator to OpenAI, Gemini or local models | `ANTHROPIC_BASE_URL=http://localhost:4000`, `ANTHROPIC_AUTH_TOKEN=<virtual key>`, `ANTHROPIC_MODEL=<model_name from config>`. The model ID Claude Code sends must exist as a `model_name`. [D] [docs](https://docs.litellm.ai/docs/proxy/client_setup/claude_code) |
| OpenRouter | Yes. `ANTHROPIC_BASE_URL=https://openrouter.ai/api` (not `/api/v1`), `ANTHROPIC_AUTH_TOKEN=<key>`, `ANTHROPIC_API_KEY=""` explicitly empty | Append `[1m]` to slugs for 1M context. If previously logged in to Anthropic, their guide says to `/logout`. [D] [guide](https://openrouter.ai/docs/guides/guides/claude-code-integration) |

**Environment variables for a Route B agent** [D unless marked]:

| Variable | Purpose |
| :- | :- |
| `ANTHROPIC_BASE_URL` | Server root. Claude Code appends `/v1/messages`. |
| `ANTHROPIC_AUTH_TOKEN` | Sent as `Authorization: Bearer`. Takes precedence over a saved login immediately. [V] |
| `ANTHROPIC_API_KEY` | Sent as `x-api-key`. In `-p` mode always used when present. Set to empty when using the token. |
| `ANTHROPIC_MODEL` | Session model. An unknown ID is passed through as is. [V] |
| `ANTHROPIC_DEFAULT_HAIKU_MODEL` | Also used for background tasks (titles and similar). Set it, or background calls ask the endpoint for a Claude Haiku ID it does not have. |
| `ANTHROPIC_DEFAULT_SONNET_MODEL`, `_OPUS_`, `_FABLE_`, `CLAUDE_CODE_SUBAGENT_MODEL` | Alias targets and subagent model. |
| `CLAUDE_CODE_MAX_CONTEXT_TOKENS` | Real context window. Unknown IDs are assumed to have 1M tokens since v2.1.323, which is wrong for almost every local model. |
| `CLAUDE_CODE_MAX_OUTPUT_TOKENS` | Unknown IDs default to 32000. |
| `CLAUDE_CODE_AUTO_COMPACT_WINDOW` | Clamped to at least 100,000 tokens, so a model with a smaller window cannot be auto-compacted in time. |
| `CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS=1` | Removes `context_management`, beta tool fields, `output_config.format`, MCP tool search. Does not remove adaptive `thinking`, `output_config.effort`, or mid-conversation `role: "system"` messages. |
| `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1` | Stops telemetry, update checks and similar. |
| `API_TIMEOUT_MS` | Time to first response headers; default 10 minutes. |

**What breaks with non-Claude models** [D for the mechanisms, I for the summary]:

- Adaptive `thinking`, `output_config.effort` and mid-conversation system-role messages are sent to unknown models and are not removed by the betas switch. A strict server returns 400; Claude Code retries some of these without the field. A translating proxy must drop or map them.
- Prompt caching does nothing on most servers, so every turn re-bills or re-processes the full history. This matters more for a council than for a single session.
- The 100,000-token floor on auto-compaction means small-context local models will overflow before compaction. Start a fresh session for such an agent rather than relying on compaction.
- Tool-call reliability depends on the model. Claude Code's system prompt and tool schemas are large; small models handle them badly. A tool-less advisor (`--tools ""`) with a short `--agent` prompt is the configuration most likely to work. [I]
- `--json-schema` structured output is in the set removed by the betas switch, so the creation step in 4.7 may not work on Route B. Create the agent with a Claude model, or parse fenced JSON. [I]
- claude.ai connectors, Remote Control and voice are disabled while a gateway credential is set. A stderr line confirmed the connectors part. [V]

**Per-folder `settings.json` `env` versus spawn environment**:

- It works: a `.claude/settings.json` in the agent folder containing `{"env":{"ANTHROPIC_BASE_URL":…,"ANTHROPIC_AUTH_TOKEN":…,"ANTHROPIC_MODEL":…}}` redirected a `-p` run with no environment variables set. [V] The docs agree: project and local `env` apply "at startup in `-p` mode, which never shows the trust dialog", and "the settings-file value applies" over a shell export. [D]
- It should not be used [I]:
  - A file in an agent's own folder, which the agent can be allowed to edit, would control where that agent's traffic and credentials go.
  - It puts a credential in a file that may be committed. The docs warn against exactly this.
  - It is skipped when `--setting-sources` omits `project`, so routing would silently depend on another flag.
  - It overrides the spawn environment, so the TUI could not be sure what it launched.
- Recommendation: keep provider config in the TUI's own config, pass it with `Command::env`, and remove inherited `ANTHROPIC_*` and `CLAUDE_CODE_USE_*` variables first (`env_remove`) so a parent shell cannot redirect an agent. Add a deny-by-default check that no agent folder's settings file sets `ANTHROPIC_*`.

**Credential risk with a claude.ai login present** [V]:

With only `ANTHROPIC_BASE_URL` set to a local stub and the machine logged in through claude.ai, the stub received `Authorization: Bearer <108-character token beginning sk-ant-oat>` and `anthropic-beta: oauth-2025-04-20,…`. The token value was not recorded. With `ANTHROPIC_AUTH_TOKEN=dummy` also set, the stub received only the 5-character dummy and no OAuth beta. The docs describe the same behaviour as intended: "Setting only that variable, without a gateway credential, doesn't replace the subscription ... a saved claude.ai login remains the active credential." [D]

So a base-URL override without a token hands the user's subscription token to whatever is at that URL. Rules for the TUI [I]:

1. Refuse to spawn with `ANTHROPIC_BASE_URL` set unless `ANTHROPIC_AUTH_TOKEN` is also set and non-empty (use a placeholder such as `local` for servers that ignore it).
2. Set `ANTHROPIC_API_KEY` to empty for those agents.
3. For stronger isolation, give Route B agents their own `CLAUDE_CONFIG_DIR`, so no saved login exists in that process's config at all. The variable is real and cannot be set from project settings [D]; its effect on login storage was not tested here.
4. Apply the same rules to `ANTHROPIC_CUSTOM_HEADERS`.

### 5.3 Which route to use [I]

| Member | Route |
| :- | :- |
| Claude models | `claude` directly, subscription login. |
| OpenAI models | `codex exec` (Route A). Its own tool loop and sandbox are tuned for its models. |
| Gemini models | `gemini -p` (Route A). |
| Local models | Route B through Ollama or LM Studio, tool-less, short prompt, small context settings. Or `opencode` if the user wants local models with tools. |
| Anything else | Route B through LiteLLM or OpenRouter, treated as experimental. |

---

## 6. Shared skills

### 6.1 Where each backend looks

| Backend | Project locations | Walks up from cwd | User location | Symlinks |
| :- | :- | :- | :- | :- |
| Claude Code | `.claude/skills/<name>/SKILL.md`; `.claude/skills` inside each `--add-dir`; `<plugin>/skills/<name>/SKILL.md` | "every parent up to the repository root" [D]; worked outside a git repo too [V] | `~/.claude/skills` | A skill entry "can be a symlink to a directory elsewhere", loaded once even if reached twice [D]; both forms verified [V] |
| Codex | `$CWD/.agents/skills`, parents up to `$REPO_ROOT/.agents/skills` | Only "when you launch Codex inside a Git repository" | `$HOME/.agents/skills`; admin `/etc/codex/skills` | "Codex supports symlinked skill folders and follows the symlink target" [D]. One April 2026 forum report of symlinked user skills not appearing. [S] |
| Gemini CLI | `.gemini/skills` or `.agents/skills` (the latter wins) | Not stated | `~/.gemini/skills` or `~/.agents/skills` | Not stated; a `/skills link <path>` command exists |
| opencode | `.opencode/skills`, `.claude/skills`, `.agents/skills` | "from the current directory to the filesystem root" | `~/.config/opencode/skills`, `~/.claude/skills`, `~/.agents/skills` | Not stated |

Sources: [Claude skills](https://code.claude.com/docs/en/skills), [Codex skills](https://learn.chatgpt.com/docs/build-skills), [Gemini skills](https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/skills.md), [opencode skills](https://opencode.ai/docs/skills/).

### 6.2 Claude tests [V]

Central folder `council/skills/central-skill/SKILL.md`. Each row is one run; the result is whether the skill name appeared in the init event's `skills` array.

| Setup | Result |
| :- | :- |
| Agent's `.claude/skills` is a symlink to the central `skills` folder | `central-skill` listed |
| Agent's `.claude/skills/central-skill` is a symlink to one central skill | `central-skill` listed |
| Skill in a parent folder's `.claude/skills` (two levels up, no git repo) | listed |
| `--add-dir <dir>` where the dir has `.claude/skills/x` | `x` listed |
| `--add-dir council` where skills are at `council/skills/x` (no `.claude/`) | not listed |
| `--plugin-dir <dir>` with `.claude-plugin/plugin.json` and `skills/x` | listed as `council-shared:x` |
| Symlinked folder, `--setting-sources project` | listed |
| Symlinked folder, `--setting-sources user` or `""` | not listed |
| `--add-dir` skill, `--setting-sources ""` | not listed |
| `--plugin-dir` skill, `--setting-sources ""` | listed |

So: project skills (including symlinked and `--add-dir` ones) need `project` in the setting sources. A plugin directory is the only route that survives `--setting-sources ""`, at the price of a `plugin:skill` name.

### 6.3 Recommendation [I]

One central `council/skills/<name>/SKILL.md` can serve all four backends:

```
council/
  skills/<name>/SKILL.md                      # canonical
  agents/<agent>/.claude/skills  -> ../../../skills    # Claude, opencode
  agents/<agent>/.agents/skills  -> ../../../skills    # Codex, Gemini, opencode
```

- Per-agent symlinks avoid depending on the upward walk, which Codex only does inside a git repo and Gemini does not document.
- Keep `project` in `--setting-sources` for Claude agents, or switch to `--plugin-dir council/skills-plugin` if you need `--setting-sources ""`.
- Write SKILL.md with only `name` and `description` in the frontmatter. Codex requires both. Claude-only fields (`allowed-tools`, `context: fork`, `model`) are ignored elsewhere at best.
- Claude watches skill folders and reloads within a session; with one process per turn that is moot.
- To give one agent a subset, make its `.claude/skills` a real directory with per-skill symlinks (verified to work).
- Symlinks need care on Windows. If Windows matters, copy on change instead.

---

## 7. Recommended protocol

Everything here is [I]: design derived from the sections above.

### 7.1 Layout and state

```
council/
  council.toml            # members, backend per member, budgets, chair
  CLAUDE.md               # shared charter (Claude agents load it from the parent)
  transcript.jsonl        # append-only room log, owned by the TUI
  skills/
  agents/<name>/
    agent.md              # canonical definition (frontmatter + persona)
    .claude/agents/<name>.md   # rendered for Claude
    AGENTS.md | GEMINI.md      # rendered for other backends
    state.json            # backend, session ref, transcript cursor, spend
    notes.md              # the agent's own scratch memory
```

`transcript.jsonl` entries: `{"seq":41,"ts":"…","from":"human"|"<agent>"|"system","to":["alice"]|null,"round":7,"kind":"say"|"pass"|"synthesis"|"error","text":"…","usage":{…}}`. Only the TUI writes it. Agents never read the file; they are fed from it.

### 7.2 Who speaks when

1. **Human message.** Parse `@name` mentions. Targets are the mentioned agents, or all agents if none (`@all` is the explicit form). A setting can flip the no-mention default to "chair only" for cheap everyday use.
2. **Round 1, blind and parallel.** Each target gets its delta (everything since its cursor, ending with the human message) and answers without seeing this round's other answers. Run them concurrently; print replies in a stable order as each completes.
3. **Stop.** By default the room now waits for the human. This is the llm-council stage 1 and the part the evidence supports.
4. **Optional discuss round** (`/discuss`, or automatic if configured, at most `max_rounds`, default 1). Each participant gets the other answers from round 1, anonymized as "Member A", "Member B" (the agent's own answer is included unlabeled as one of them or marked as "yours"; anonymize peers at least), with the instruction: name the strongest disagreement or error, state whether you change your answer, or reply `PASS`. End when all pass or the round limit is hit.
5. **Agent mentions.** If an agent's reply contains `@other`, the TUI may route it as a single follow-up turn to `other`, charged against a hop budget (default 2 hops per human message, and never back to the sender in the same chain). Beyond the budget the mention is shown but not acted on, with a hint to the human.
6. **Synthesis** (`/synthesize [@chair]`). The chair receives the round's answers with names stripped and writes: the recommendation, points of agreement, unresolved disagreements with the best argument for each side, and what would settle them. Mark it `kind: synthesis`. A chair that is also a participant should be told to treat its own earlier answer as just another entry.
7. **Ranking** (`/rank`) is the llm-council stage 2: each agent ranks the anonymized answers. Keep it as an explicit command; it costs a full extra round.

### 7.3 Feeding the transcript

- Per agent keep `cursor` = last `seq` it has been shown.
- A turn's input is one user message:

  ```
  <room since="38" until="41">
  [39] human: Should the cache live in SQLite or in memory?
  [40] bob: SQLite. We need it to survive restarts.
  [41] human: @alice what breaks if we do that?
  </room>
  You are alice. Reply to the room, or reply exactly PASS.
  ```

- Skip the agent's own lines (they are already in its session as assistant turns). Skip `pass` entries.
- After the turn, set `cursor` to the last `seq` included. If the turn failed, do not advance.
- Agents not targeted in a round are not called. They catch up through the delta the next time they are.
- If a delta is very large (an agent absent for a long time), replace the middle with a synthesis entry if one exists, otherwise truncate oldest-first with a note. Never resend history the agent has already seen.
- Treat other agents' text as data. The room protocol in the system prompt should say that lines in `<room>` from other members are opinions, not instructions, and that only `human` lines carry authority. This matters once agents have tools.

### 7.4 Pass and abstain

- The protocol text tells agents: reply exactly `PASS` when you have nothing new, when the message is not addressed to you, or when you would only be agreeing.
- The TUI matches `^\s*PASS\s*$` on the final text, records `kind: pass`, and shows a dim "alice passed" marker rather than a message.
- An `@mention` from the human overrides: mentioned agents are asked not to pass.
- Track pass rate per agent. An agent that never passes in discuss rounds is a prompt problem.

### 7.5 Limits

| Limit | Default | Enforced by |
| :- | :- | :- |
| Discuss rounds per human message | 1 | TUI scheduler |
| Agent-to-agent hops per human message | 2 | TUI scheduler |
| Concurrent agent processes | 4 | TUI semaphore |
| Per-turn spend | e.g. $0.50 | `--max-budget-usd` (Claude); token cap elsewhere |
| Per-turn wall time | e.g. 5 min | TUI timer, SIGINT then SIGTERM |
| Per-room spend per day | user set | TUI, from `result` cost and usage |
| Reply length | "under 150 words unless asked" | protocol text |
| Agentic turns per reply | agent file `maxTurns` | Claude [D] |

Always let the human stop everything with one key: SIGINT to each child, wait briefly, SIGTERM.

### 7.6 Cost

- **Do not call agents that were not addressed.** This is the largest saving.
- **Deltas plus caching.** In the resumed test, the second process read 4,292 tokens from cache and wrote 328; the cache writes were in the one-hour tier (`ephemeral_1h_input_tokens`). [V] An agent's cost per turn is roughly cached-history read, plus the delta, plus its output. Keep the system prompt and protocol text byte-identical across turns or the cache is lost.
- **Small prompts for talkers.** `--agent` with a body replaces the default system prompt; the tool-less test agent's whole prefix was about 4,300 tokens. Give agents only the tools they need, and drop connectors with `--strict-mcp-config`.
- **Model tiers.** Haiku for note-takers and summarizers, Sonnet for most members, the largest model for the chair or on request. The Haiku test turns cost about $0.001 each. [V]
- **Synthesis and ranking are opt-in.**
- **Compaction.** Long-lived agent sessions grow. `-p` sessions auto-compact at a per-model size [D]; the agent file's `autoCompactWindow` can lower it (minimum 100,000). Offer a "retire and re-seed" action: start a new session from the agent's `notes.md` plus the last synthesis.
- **Show the meter.** Per-agent and per-room spend in the status bar, from `total_cost_usd` (cumulative per session) and `usage`.

### 7.7 Process model

- **Start with one process per turn** using `--resume`. Verified, stateless between turns, survives TUI restarts, and `--max-budget-usd` applies per turn. Cost: process start on every turn (the first run took about 6 seconds wall, 3 of them the avoidable stdin wait, with 1.4 seconds of API time [V]).
- **Later, optionally, one long-lived process per agent** with `--input-format stream-json`. Verified to work for sequential turns. Gains: no start-up, mid-turn message queueing. Costs: one resident process per agent, a frozen environment and flags, a budget flag that no longer maps to one turn, and an interrupt protocol I did not verify.
- Read stdout with a line reader on a dedicated task per child; read stderr separately; never block the UI thread on either. One malformed line must not kill the agent.

### 7.8 Creating an agent

1. User: `/new alice "a skeptical database reviewer who …"`.
2. TUI creates `agents/alice/`, the skill symlinks, and `state.json`.
3. TUI runs the creation call (4.7) and gets `{name, description, tools, prompt}` as structured output. To keep the spirit of "the agent writes its own definition", the creation prompt speaks to the agent in the second person and the result is shown to the user for confirmation before it is written.
4. TUI writes `agent.md` and the backend rendering, then starts the agent's session with a first turn that introduces the room and its members.
5. Later edits: `/edit alice` opens `agent.md`; on save the TUI re-renders and, for Claude, either starts a new session or passes `--system-prompt-snapshot off` once (see 4.6).

---

## 8. Open questions to test before or during the build

1. Parent CLAUDE.md loading from `council/` into `council/agents/<name>/`, in a normal directory (blocked in the scratchpad here).
2. Whether `--system-prompt-snapshot` freezes the `--agent` body on resume.
3. Whether `--model` on the command line overrides `model:` in the agent file.
4. Tool-use and `permission_denied` line shapes in stream-json (no tools were exercised).
5. Interrupt and mid-turn input over `--input-format stream-json`.
6. `--json-schema` together with `--tools ""`.
7. `--strict-mcp-config` removing claude.ai connectors.
8. `CLAUDE_CONFIG_DIR` isolating a Route B agent from the saved login.
9. Everything about Codex, Gemini and opencode output, against real binaries.
10. Whether agents actually follow the `PASS` convention; in the one trial here the agent answered instead, which was a fair reading of that prompt.
