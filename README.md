<p align="center"><img src="docs/assets/banner.png" alt="agent-cockpit: Run several AI agents as a team, each in its own terminal" width="880"></p>

<p align="center"><strong>Run several AI agents as a team, each in its own terminal</strong></p>

<p align="center"><a href="https://github.com/conao3/rust-agent-cockpit/actions/workflows/required-frontend-check.yml"><img src="https://github.com/conao3/rust-agent-cockpit/actions/workflows/required-frontend-check.yml/badge.svg?branch=master" alt="CI"></a> <a href="LICENSE"><img src="https://img.shields.io/github/license/conao3/rust-agent-cockpit" alt="License"></a> <a href="https://github.com/conao3/rust-agent-cockpit/stargazers"><img src="https://img.shields.io/github/stars/conao3/rust-agent-cockpit?style=flat" alt="GitHub stars"></a></p>

<p align="center"><a href="#concept">Concept</a> | <a href="#architecture">Architecture</a> | <a href="#development-setup">Development Setup</a> | <a href="#development-roadmap">Development Roadmap</a></p>

<h1>agent-cockpit</h1>

A Tauri desktop application for running and orchestrating multiple AI agents as a team.
Each agent runs in its own PTY terminal window. Windows are connected by edges (lines) that define communication channels between agents.

## Concept

![Agent graph with a leader connected to two members](images/graph.png)

The screenshots in this README show placeholder data.

- **Window**: A PTY terminal running an agent process (e.g. `claude`). Can be freely positioned and resized like a desktop environment.
- **Edge**: A directed connection between two windows. Defines which agents can communicate with each other.
- **Message**: A Linear Issue Comment posted by an agent. cockpit delivers it to the target agent's PTY stdin via the edge.

## Screens

Click an agent node to open its terminal. The expanded node shows whether the terminal is still opening, attached, or failed to attach.

![Leader node expanded into a terminal](images/terminal.png)

The cockpit list manages cockpit entries and opens them. Search matches every space-separated term across the ID, name, working directory, task, and member, regardless of case.

![Cockpit list with search, create, open and delete](images/cockpits.png)

Agent settings edits the profile of each agent.

![Agent settings form](images/settings.png)

## Architecture

```
Frontend (React + TypeScript)
  - Window manager (DE-like free layout)
  - SVG edge overlay (graph visualization)
  - xterm.js terminal emulator
  - Agent config UI
  - Worktree management UI

Backend (Rust + Tauri)
  - PTY process management (portable-pty)
  - IPC bridge (Tauri commands/events)
  - Linear API client (message polling / webhook receiver)
  - Claude Code hooks manager
  - Git worktree manager
```

## Tech Stack

| Layer             | Technology                           |
| ----------------- | ------------------------------------ |
| Desktop framework | Tauri 2                              |
| Frontend          | React 19, TypeScript, Vite           |
| Backend           | Rust 1.100.1 (`rust-toolchain.toml`) |
| Package manager   | pnpm 12, Node 26                     |
| Formatter         | treefmt (nixfmt, rustfmt, prettier)  |
| Platforms         | x86_64-linux, aarch64-darwin         |

## Agent Messaging

Agents communicate through **Linear Issue Comments** as the message transport layer.

### Flow

1. Agent A posts a comment on a Linear Issue addressed to Agent B
2. cockpit receives the comment via Linear Webhook (or polling as fallback)
3. cockpit checks the edge graph: is Agent A connected to Agent B?
4. If connected, cockpit injects the comment body into Agent B's PTY stdin

### Linear Setup

- Each agent is associated with a Linear Issue (its task)
- Comments on that Issue are the agent's inbox
- `LINEAR_API_KEY` must be set in the environment
- Webhook endpoint is started by cockpit at launch (fallback: polling interval configurable in settings)

![](./.github/img/agent-cockpit-linear.png)

Sample linear project.

## Claude Code State Monitoring

cockpit monitors each agent's state using **Claude Code hooks**.
The monitoring runner is backend-resident and starts automatically with the Tauri backend.
No manual orchestrator watch process is required.

### States

| State             | Hook event    | UI indicator  |
| ----------------- | ------------- | ------------- |
| Waiting for input | `Stop`        | Green border  |
| Executing tool    | `PostToolUse` | Yellow border |
| Thinking          | `PreToolUse`  | Blue border   |
| Error             | non-zero exit | Red border    |

### Hook Isolation

To avoid polluting the user's global `~/.claude/settings.json`, cockpit manages hooks at the **worktree level**:

- On worktree creation, cockpit writes `.claude/settings.json` inside the worktree directory
- Hook scripts report agent state to cockpit via a local Unix socket (or named pipe on Windows)
- The user's global Claude configuration is never modified

## Worktree Management

Each agent runs inside its own **git worktree**, keeping branches isolated.

### Configuration (per repository)

| Key           | Description                                                        |
| ------------- | ------------------------------------------------------------------ |
| `basedir`     | Directory where worktrees are created                              |
| `hook`        | Shell command to run after worktree creation (e.g. `pnpm install`) |
| `deletehook`  | Shell command to run before worktree deletion                      |
| `copyignored` | Copy `.gitignore`-listed files (e.g. `.env`) into new worktrees    |

### Lifecycle

1. User opens a new agent window in cockpit
2. cockpit creates a git worktree in `basedir/<branch-name>`
3. cockpit runs `hook` inside the worktree
4. cockpit writes `.claude/settings.json` with hook definitions
5. cockpit spawns the agent process (PTY) in the worktree directory
6. Window title bar shows the worktree branch name
7. On window close: cockpit runs `deletehook`, then removes the worktree

## Development Setup

### Prerequisites

Using Nix (recommended):

```bash
nix develop
```

Or manually: Rust 1.100.1 (pinned in `rust-toolchain.toml`; rustup installs it), Node 26, pnpm 12.

### Commands

```bash
make install    # install frontend dependencies
make dev        # launch Tauri app in development mode
make dev-web    # launch frontend only (browser)
make build      # build the Rust backend (debug)
make test       # run the Rust tests
make lint       # run knip
make fmt        # format all code (nix fmt)
make clean      # remove build artifacts
```

### Contract Guards (Local)

```bash
pnpm check:agents-contract
pnpm check:invoke-contract
```

## MVP

The first milestone (Phase 6) targets a **3-agent configuration**:

- 1 Leader agent
- 2 Member agents

The leader receives a task from the human operator, breaks it down, and delegates to the two members via Linear Issue Comments. Members execute and report back.

## Development Roadmap

| Phase | Milestone              | Key deliverables                             |
| ----- | ---------------------- | -------------------------------------------- |
| 0     | Project setup          | flake.nix, Makefile, base dependencies       |
| 1     | PTY foundation         | portable-pty backend, xterm.js frontend, IPC |
| 2     | Window management      | DE-like layout, drag, resize, z-order        |
| 3     | Graph UI               | SVG edge overlay, edge create/delete         |
| 4     | Message routing        | Linear webhook/polling, PTY stdin injection  |
| 4b    | Agent state monitoring | Claude Code hooks, per-worktree settings     |
| 5     | Agent config GUI       | Config model, TOML persistence, settings UI  |
| 5b    | Worktree management    | git worktree lifecycle, UI                   |
| 6     | MVP integration        | 3-agent demo, end-to-end validation          |

All tasks are tracked in the [Linear project](https://linear.app/conao3/project/rust-agent-cockpit-2c9d205c0d4d).

## Agent Working Instructions

> Read this section before starting any implementation work.

### Before you start

1. Read this README in full
2. Check your assigned Linear Issue for the task description and acceptance criteria
3. Confirm which Phase your task belongs to — do not implement features from later phases
4. Create or switch to the appropriate git worktree for your branch

### Branch naming

Follow the Linear-generated branch name shown on each Issue (e.g. `conao3/con-21-pty-backend`).

### Code style

- No comments in code
- Use `Makefile` targets to install, run, build, test, lint, and format; the `scripts` in `package.json` hold the frontend, Tauri CLI, and contract check commands
- TypeScript: use `as const` to narrow types
- Rust: standard `rustfmt` formatting
- File endings: newline at end of file, no trailing whitespace

### Committing

- Do not commit unless explicitly instructed
- Commit messages: lowercase English, no `Co-authored-by`
- Run `make fmt` before committing

### Completing a task

1. Ensure the feature works end-to-end
2. Update the Linear Issue status to Done
3. Post a summary comment on the Linear Issue describing what was implemented
