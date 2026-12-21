# crewup

crewup lets Claude Code, Codex and Antigravity sessions working on the same project exchange messages and divide up tasks locally. A single Rust binary includes the MCP bridge, dispatcher and terminal UI. Run it with `crew` or `crewup`.

## How it works

- **Bridge**: a local MCP server on `127.0.0.1` (default port 7788). Each agent gets its own token-protected URL and the tools
  `inbox`, `topic_read`, `post`, `task_create`, `task_claim`, `task_update`, `lock_files`, `unlock_files`, `ask_human` and `topic_done`.
- **Dispatcher**: when an agent has unread messages it wakes that agent by running its CLI (`claude`, `codex`, `agy`) headlessly
  in the project directory and resuming its previous session. It enforces the topic's turn budget, a per-run timeout and a limit on
  parallel runs. An agent that fails twice in a row is marked `degraded` and is no longer nudged; the TUI shows the last error
  under it, and `resume` or restarting crew clears it. Denied tool calls are reported but do not count as failures.
- **Topics (jobs)**: each request opens a topic with a lead agent. The lead splits the work into tasks; agents claim tasks, lock files
  before editing them, and post their results. Questions for you (`ask_human`) are queued in the TUI.
- **State** lives in `.crewup/` (SQLite database, token, log), which is ignored by Git.

## Requirements

- Linux or macOS. Windows is unsupported because crewup uses Unix process groups.
- The project must be a Git repository (Codex requires one).
- At least one of the agent CLIs installed and logged in: [Claude Code](https://claude.com/claude-code) (`claude`),
  [Codex](https://github.com/openai/codex) (`codex`), Antigravity (`agy`).

## Installation

```sh
# Install a prebuilt binary (Linux/macOS, x86_64 and arm64) into ~/.local/bin
sh -c "$(curl -fsSL https://raw.githubusercontent.com/emirhannaneli/crewup/main/install.sh)"

# Or build from source
cargo install --git https://github.com/emirhannaneli/crewup --locked
```

The install script accepts `CREW_VERSION=vX.Y.Z` to pin a version and `CREW_INSTALL_DIR` to change the destination.

## Quick start

```sh
cd your-project   # Must be a Git repository
crew              # Sets the project up on first run, runs the doctor, starts the bridge and dispatcher, opens the TUI
```

Type a request on the home screen and press Enter; the lead agent picks it up.

## Commands

| Command | Description |
| --- | --- |
| `crew` | Open the TUI (initializes the project and starts the bridge and dispatcher in the background if needed) |
| `crew --resume [TOPIC]` / `-r` | Resume a topic with a fresh turn budget; without `TOPIC`, open the job picker |
| `crew --continue` / `-c` | Resume the newest unfinished topic |
| `crew init [--yes] [--undo]` | Set up `.crewup/`, `crewup.toml`, MCP configs and the protocol blocks in `CLAUDE.md` / `AGENTS.md`; `--undo` reverts it |
| `crew doctor` | Check the token, installed agent CLIs, MCP configs and protocol blocks (logins are checked by `crew probe`) |
| `crew up [--headless] [--yolo]` | Start the bridge and dispatcher in the background and open the TUI; `--headless` runs them in this terminal without the TUI, `--yolo` grants agents full permissions |
| `crew ask "TEXT" [--lead AGENT] [--budget N]` | Open a new topic and wake the lead |
| `crew say TOPIC "TEXT" [--to AGENT]` | Post to a topic as the user |
| `crew status` | List topics, tasks, agents and locks |
| `crew log TOPIC` | Print a topic's messages |
| `crew stop TOPIC` / `crew stop --all` | Stop a topic or all topics |
| `crew resume [TOPIC] [--budget N]` | Resume a topic; without `TOPIC`, open the job picker |
| `crew down` | Stop the running bridge and dispatcher |
| `crew probe PROVIDER [--yolo]` | Test one provider against its real CLI (memory, MCP call, git) |

`ask`, `say`, `stop`, `resume` and `down` talk to a running crew (`crew` or `crew up --headless`).

## TUI

| Key | Action |
| --- | --- |
| Enter / Shift+Enter | Send / new line |
| Tab | Choose the lead (home) or the recipient (job) |
| `@agent` | Address a message to an agent |
| `/` | Command menu: `/stop`, `/resume [N]`, `/budget N`, `/output`, `/new`, `/jobs`, `/mcp [NAME]`, `/help`, and your skills |
| `/skill [request]` | Ask the crew to use a skill (on home it starts a job, in a job it messages the recipient) |
| `/mcp` | List the MCP servers found in the agents' settings; Enter turns one on or off |
| Ctrl+O | Show what the working agent is doing |
| Ctrl+Q | Answer the agents' questions |
| Ctrl+R | Job picker |
| Ctrl+N | New job |
| Ctrl+S | Stop the job |
| Ctrl+C | Quit; `y` leaves crew running in the background and frees the terminal (reopen with `crew`, stop with `crew down`), `n` stops it |

The TUI is a client: `crew` starts the bridge and dispatcher as a separate background process (output in
`.crewup/background.log`), so agents keep working after you close the TUI or the terminal.

The composer supports the usual editing keys: ←/→, Home/End, Ctrl+A/E, Ctrl+←/→ (word), Ctrl+W/U/K (delete).

## Configuration

`crewup.toml` in the project root (created by `crew init`):

```toml
lead = "claude"              # Default lead agent: claude | codex | agy
budget = 30                  # Turn budget per topic
# budget_usd = 5.0           # Optional cost cap per topic (only Claude reports prices)
# budget_tokens = 2000000    # Optional token cap per topic (input + output + cache reads, all agents)
port = 7788                  # Bridge port on 127.0.0.1
run_timeout_min = 15         # Timeout for a single agent run
max_parallel = 3             # Maximum agents running at once
permission = "workspace"     # "workspace" or "workspace+shell"; full access needs `crew up --yolo`
shell_allow = ["git", "cargo"]  # Shell commands allowed at "workspace+shell"; a list you change enables it on its own
mcp_servers = []             # Your own MCP servers agents may use without approval, e.g. ["github", "context7"]
user_settings = false        # Claude: load user settings, so user plugins and their skills/MCP servers are available
log_keep_days = 14           # Delete run logs in .crewup/runs/ older than this when crew starts; 0 keeps them
agents = ["claude", "codex", "agy"]  # Agents taking part; leave one out to run without it (the lead must be listed)

[models]                     # Optional model per agent; an agent without an entry uses its CLI's default
# claude = "opus"
# codex = "gpt-5.5"
# agy = "gemini-4-neon-medium"
```

A topic stops with "budget exhausted" at whichever cap it reaches first: turns, cost or tokens. Cost and tokens are known
only when a run ends, so a run in progress can go past those caps. `crew resume` extends every cap by its configured amount
from what the topic has used so far.

An agent left out of `agents` is never woken, cannot receive messages or tasks, and is hidden in the TUI. An agent whose CLI is
not installed is marked as degraded with the reason "not installed" when crew starts.

### Skills and MCP servers

Project skills (`.claude/skills/`, `.agents/skills/`) are available to the agents as usual; Claude may load them at every
permission level. To let agents use your own MCP servers in crew runs, list their names in `mcp_servers`. A name must match
the server as it is configured in each agent's own settings (Claude: `claude mcp add` / `.mcp.json`; Codex:
`[mcp_servers.<name>]` in `~/.codex/config.toml`; Antigravity: its MCP config). For each listed server:

- Claude loads your MCP servers (no `--strict-mcp-config`) and allows `mcp__<name>`.
- Codex pre-approves the server with `mcp_servers.<name>.default_tools_approval_mode="approve"`.
- Antigravity allows `mcp(<name>/*)`.

In the TUI, skills from `.claude/skills/`, `.agents/skills/`, `~/.claude/skills/`, `~/.agents/skills/` and
`~/.codex/skills/` appear in the `/` menu. `/name request` sends the agents "Use the `name` skill (path)" with your request,
since headless agents cannot run slash commands themselves. `/mcp` lists the servers found in `.mcp.json`,
`~/.claude.json` (user and local scope), `~/.codex/config.toml`, `.agents/mcp_config.json` and
`~/.gemini/antigravity/mcp_config.json`, with the agents that define each. Enter on a server adds it to or removes it from
`mcp_servers` in `crewup.toml`; the dispatcher reads the list again for every run, so no restart is needed.

Listed servers can act in external systems (e.g. open issues or send messages), so list only the ones you trust agents
with. Set `user_settings = true` to load Claude's user settings and plugins; it is off by default because user hooks and
permission rules can conflict with crewup's allowlist. Run `crew probe <agent>` to check that each listed server is callable.

Permission levels:

- `workspace` (default): agents can read and edit files in the project but cannot run shell commands.
- `workspace+shell`: additionally allows the commands in `shell_allow`. Codex has no command allowlist, so at both levels
  it runs in the `workspace-write` sandbox, which allows any shell command inside the project directory.
- `--yolo`: skips all permission checks. Use it only in a disposable environment.

Antigravity's model comes from `[models] agy`, then the older `CREWUP_AGY_MODEL` variable, then `gemini-4-neon-medium`.

`crew init` writes per-agent MCP URLs containing a secret token to `.mcp.json` and `.agents/mcp_config.json` and adds them to
`.gitignore`; do not commit them. For Codex it offers to add the bridge to `~/.codex/config.toml`.

## Development

```sh
cargo build
cargo test
```

## Versioning

crewup follows [Conventional Commits](https://www.conventionalcommits.org). release-please determines the next version
from commit messages (`fix:` for a patch, `feat:` for a minor release, and `feat!:` or `BREAKING CHANGE` for a major release).
Each merge to `main` updates a release PR. Merging that PR creates a tag and a GitHub release with binaries for each supported platform.
