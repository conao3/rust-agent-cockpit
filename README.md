<p align="center"><img src="docs/assets/banner.png" alt="agent-cockpit: Run several AI agents as a team, each in its own terminal" width="880"></p>

<p align="center"><strong>Run several AI agents as a team, each in its own terminal</strong></p>

<p align="center"><a href="https://github.com/conao3/rust-agent-cockpit/actions/workflows/required-frontend-check.yml"><img src="https://github.com/conao3/rust-agent-cockpit/actions/workflows/required-frontend-check.yml/badge.svg?branch=master" alt="CI"></a> <a href="LICENSE"><img src="https://img.shields.io/github/license/conao3/rust-agent-cockpit" alt="License"></a> <a href="https://github.com/conao3/rust-agent-cockpit/stargazers"><img src="https://img.shields.io/github/stars/conao3/rust-agent-cockpit?style=flat" alt="GitHub stars"></a></p>

<p align="center"><a href="#quick-start">Quick Start</a> | <a href="#before-and-after">Before and After</a> | <a href="#architecture">Architecture</a> | <a href="#development-setup">Development Setup</a></p>

# agent-cockpit

Running multiple coding agents across separate terminal windows quickly breaks down: branch checkouts collide in a shared working directory, global `~/.claude/settings.json` hooks leak across unrelated projects, and you cannot see at a glance which agent is waiting for input, actively running tools, or breaching its ACK/heartbeat SLA.

`agent-cockpit` is a Tauri 2 desktop application (`x86_64-linux` and `aarch64-darwin`) that places each agent in an isolated Git worktree and embedded `xterm.js` PTY node on a visual team canvas, installs worktree-local Claude Code JSONL hooks automatically, and tracks task lifecycle states in real time.

## Quick Start

Launch the full development environment and desktop cockpit in one command with Nix:

```bash
nix develop -c make dev
```

## Before and After

```text
Before (ad-hoc terminal tabs)
  tab 1: leader    -> manual copy-paste into member tabs, no delivery dedupe
  tab 2: member-a  -> branch conflict in shared working tree
  tab 3: member-b  -> stalled 25m ago with no SLA alert; global ~/.claude polluted

After (agent-cockpit)
  [Cockpit Canvas]  Leader -> MemberA (.wt/con-101), MemberB (.wt/con-102)
  [Claude Hooks]    .claude/hooks/cockpit-monitor.sh -> logs/codex/<task_id>/claude-hooks.jsonl
  [Lifecycle SLA]   CON-101 MemberA: in_progress (ok) | CON-102 MemberB: sent (ACK <= 10m alert)
```

## Screens

![Agent graph with a leader connected to two members](images/graph.png)

The screenshots in this README show placeholder data.

Click an agent node on the React Flow canvas to attach an embedded `xterm.js` PTY session (`pty_create`, `pty_write`, `pty_resize`, `pty_close`).

![Leader node expanded into a terminal](images/terminal.png)

The cockpit list (`/`) manages saved cockpit entries under `.agent-cockpit/cockpits/` with multi-term search across ID, title, working directory, task, and member.

![Cockpit list with search, create, open and delete](images/cockpits.png)

Agent settings (`/agent-cockpit/:cockpit_id/settings`) edits agent runtime profiles persisted to `.agent-cockpit/agent-settings.toml`.

![Agent settings form](images/settings.png)

## Architecture

```text
Frontend (React 19 + TypeScript + Vite)
  - TanStack Router multi-screen cockpit shell (src/router.tsx)
  - TanStack Query state synchronization (src/routes/, src/components/)
  - React Flow agent graph + xterm.js PTY nodes (src/App.tsx, src/components/AgentNode.tsx)
  - Task lifecycle & 10m/20m SLA monitor (src/routes/TaskLifecycleRoute.tsx)
  - Agent TOML profile editor (src/components/AgentSettingsPanel.tsx)

Backend (Rust + Tauri 2)
  - PTY session lifecycle & UTF-8 stream decoder (portable-pty)
  - Git worktree manager with branch/path validation and copyignored filtering
  - Per-worktree Claude Code hook installer (.claude/settings.json + cockpit-monitor.sh)
  - JSONL monitoring runner with persisted byte offsets and bounded dedupe caches
  - Comment routing & task lifecycle state machine
```

## Tech Stack

| Layer             | Technology                                                                |
| ----------------- | ------------------------------------------------------------------------- |
| Desktop framework | Tauri 2 (CSP-enabled WebView)                                             |
| Frontend          | React 19, TypeScript 6.0, TanStack Router & Query, Tailwind CSS 4, Vite 8 |
| Backend           | Rust 1.100.1 (`rust-toolchain.toml`), `portable-pty`                      |
| Package manager   | pnpm 12, Node 26                                                          |
| Formatter         | `treefmt` (`nixfmt`, `rustfmt`, `prettier`)                               |
| Platforms         | `x86_64-linux`, `aarch64-darwin`                                          |

## Claude Code State Monitoring

`agent-cockpit` monitors agent activity through worktree-local **Claude Code hooks** without touching `~/.claude/settings.json`:

1. When a PTY or worktree hook setup runs with a `taskId` and `member`, `agent-cockpit` writes `.claude/hooks/cockpit-monitor.sh` (`0755`) and `.claude/settings.json` inside that worktree directory (preserving any non-cockpit hooks already present).
2. Each hook invocation validates its arguments (`[A-Za-z0-9._-]`) and appends a JSONL event line (`>>`) to `logs/codex/<task_id>/claude-hooks.jsonl`.
3. The backend monitoring runner tails `logs/codex/**/*.jsonl` using persisted byte offsets and emits `monitoring-lifecycle` and `monitoring-hook` Tauri events to the UI.

### Configured Claude Hook Events (`CLAUDE_HOOK_SPECS`)

| Claude Hook Event    | Emitted Hook State | Hook Activity Kind | Lifecycle State |
| -------------------- | ------------------ | ------------------ | --------------- |
| `Stop`               | `human_turn`       | `input_wait`       | `ack`           |
| `PreToolUse`         | `tool_running`     | `tool_running`     | `in_progress`   |
| `PostToolUse`        | `tool_running`     | `tool_running`     | `in_progress`   |
| `TaskCompleted`      | `done`             | `completed`        | `done`          |
| `PostToolUseFailure` | `failed`           | `error`            | `failed`        |

## Agent Comment Routing

`agent-cockpit` exposes Tauri IPC commands (`linear_ingest_webhook_comment` and `linear_ingest_poll_comments`, accessible from `/agent-cockpit/:cockpit_id/inbox`) that normalize `@Member` mentions, suppress duplicate comment keys, and write routed payloads into the active PTY session registered for `(taskId, member)`. No external HTTP webhook listener or background Linear API polling client is started automatically in the current build.

## Worktree Management

Each agent can run inside an isolated **Git worktree** under `basedir` (for example `.wt/<branch-slug>`):

| Key           | Description                                                                                                                                              |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `basedir`     | Directory under the repository where worktrees are created                                                                                               |
| `hook`        | Optional shell command executed inside the worktree after creation                                                                                       |
| `deletehook`  | Optional shell command executed before worktree removal                                                                                                  |
| `copyignored` | Copies `.gitignore` entries (such as `.env`) while skipping symlinks and heavy build caches (`node_modules`, `target`, `dist`, `.direnv`, `logs`, `.wt`) |

## Development Setup

### Prerequisites

Enter the reproducible Nix development shell:

```bash
nix develop
```

Or install manually: Rust `1.100.1` (`rust-toolchain.toml`), Node `26`, and `pnpm` `12`.

### Commands

```bash
make install    # install frontend dependencies (pnpm install)
make dev        # launch Tauri desktop app in development mode
make dev-web    # launch Vite frontend server only
make build      # build frontend bundle (tsc && vite build) and Rust backend
make test       # run Rust tests, frontend Vitest suite, and contract checks
make lint       # run knip and cargo clippy --all-targets -- -D warnings
make fmt        # format all files with nix fmt (treefmt)
make clean      # remove node_modules, dist, and Cargo build artifacts
```

### Contract and Hygiene Guards

```bash
pnpm check:agents-contract
pnpm check:invoke-contract
pnpm check:forbidden-chars
```

Contributor and coding-agent rules live in [AGENTS.md](AGENTS.md).
