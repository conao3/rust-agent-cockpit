# AGENTS.md

Repository guidelines and verification contracts for contributors and coding agents working on `agent-cockpit`.

## Verification Commands

Run all commands inside `nix develop` (or ensure Rust `1.100.1`, Node `26`, and `pnpm` `12` are on `PATH`):

```bash
make test                    # cargo test + vitest + agents/invoke/forbidden-chars contract checks
make lint                    # pnpm exec knip + cargo clippy --all-targets -- -D warnings
make build                   # pnpm build (tsc && vite build) + cargo build
make fmt                     # nix fmt (check mode: nix fmt -- --ci)
pnpm check:invoke-contract   # verify frontend invoke() calls match Rust tauri::generate_handler! and camelCase request fields
pnpm check:agents-contract   # verify orchestration role contracts under src/instructions/
pnpm check:forbidden-chars   # reject U+30FB, U+00B7, and U+2014 in tracked text/source files
nix flake check              # treefmt + cargo test + Lean model against its transition table
```

## Directory Responsibilities

- `src/`: React 19 + TypeScript frontend
  - `src/routes/`: `@tanstack/react-router` route views and UI tests
  - `src/components/`: reusable UI panels and React Flow `AgentNode` (`xterm.js` terminal)
  - `src/*Api.ts`: typed Tauri IPC client wrappers validated with `src/parse.ts`
  - `src/instructions/`: role-specific multi-agent orchestration contracts (`AGENTS.leader.md`, `AGENTS.member.md`, `AGENTS.orchestrator.md`)
- `src-tauri/`: Rust + Tauri 2 desktop backend
  - `lib.rs`: app setup, event wiring, and command registration
  - `commands.rs`: Tauri IPC commands
  - `cockpit_root.rs`: project root, resolved once at startup and held in `tauri::State`
  - `cockpit.rs`: cockpit documents (nodes, directed edges)
  - `agent_settings.rs`: agent settings of a cockpit and agent command parsing
  - `launch.rs`: what a node runs, resolved from saved state
  - `pty.rs`: PTY sessions (`portable-pty`) and node activity
  - `messaging.rs`: message queue between nodes ([docs/messaging.md](docs/messaging.md))
  - `worktree.rs`: Git worktree lifecycle and managed directory checks
  - `claude_hooks.rs`: per-worktree Claude Code hooks
  - `monitoring/`: JSONL runner, event parser, log writer, and task lifecycle state machine
  - `fsutil.rs`, `test_support.rs`: shared helpers
  - `src-tauri/tauri.conf.json`: window dimensions (`1440x900`, min `960x640`) and WebView Content Security Policy
- `formal/`: Lean 4 model of the task lifecycle and the transition table it generates
- `scripts/`: static contract and text hygiene guards (`*.mjs`)
- `docs/`: design specifications (`docs/design-pencil.md`, `docs/design-pencil.pen`) and operational notes

## React and TypeScript Rules

- Do not use `<p>` tags in JSX; use `<div>` for text containers.
- Use TanStack Query (`useQuery`, `useQueries`, `useMutation`) for all data fetching and mutations; do not use manual `useState` + `useEffect` loading patterns.
- Use `function` declarations for top-level functions and component event handlers instead of arrow function variables.
- Prefer `satisfies` and `as const` over `as` type assertions; narrow external payloads via `src/parse.ts` and runtime type guards.
- Do not add inline comments in code files.
- Keep `typescript` pinned to `~6.0.3` in `package.json` (`scripts/check-tauri-invoke-contract.mjs` depends on the TypeScript AST API).
- Run `pnpm exec knip` after frontend edits and resolve every unused export or dependency.

## Rust Backend Rules

- Format with `rustfmt` and keep `cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings` clean.
- Every `#[tauri::command]` registered in `tauri::generate_handler![...]` must accept a `req` request struct annotated with `#[serde(rename_all = "camelCase")]` and stay synchronized with `pnpm check:invoke-contract`.
- Never accept a command line or an unrestricted directory from the frontend: `pty_create` names a node, and `launch.rs` resolves what it runs.
- Get the project directory from `CockpitRoot`, never from `std::env::current_dir()`.
- Change lifecycle transitions in `formal/TaskLifecycle.lean` first, then regenerate the table that the Rust tests read: `lean --run formal/TaskLifecycle.lean > formal/task-lifecycle-transitions.tsv`.
- Recover poisoned `Mutex` guards via `lock_unpoisoned`, write state/config files atomically via temporary file + rename, and clean up temporary test directories via RAII guards.

## Text Hygiene and Git Conventions

- Never introduce `U+30FB`, `U+00B7`, or `U+2014` in source code, comments, or documentation.
- Keep trailing newlines at end of file with no trailing whitespace; run `make fmt` before committing.
- Do not commit unless explicitly instructed. Use concise lowercase English commit messages without `Co-authored-by` trailers.
