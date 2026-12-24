# design-pencil.md

Top priority: use `react-aria-components` and `tailwindcss` for UI implementation, with `lucide-react` icons and a dark cockpit visual palette inspired by Adobe Spectrum.

References:

- React Aria Components: https://react-aria.adobe.com/getting-started
- Adobe Spectrum: https://spectrum.adobe.com/
- Tailwind CSS (Vite): https://tailwindcss.com/docs/installation/using-vite
- Icons: `lucide-react`

## Icon Usage Guide

Use `lucide-react` across navigation headers, tables, and action buttons.

| Location                   | Icon           | Package        | Notes                               |
| -------------------------- | -------------- | -------------- | ----------------------------------- |
| Header: settings button    | `Settings`     | `lucide-react` | header navigation action            |
| Window title bar: close    | `X`            | `lucide-react` | close terminal or panel action      |
| Agent node: connect handle | `ArrowRight`   | `lucide-react` | drag handle to create connections   |
| Add connection / add agent | `Plus`         | `lucide-react` | create cockpit or add agent buttons |
| Edit connection/item       | `Pencil`       | `lucide-react` | inline edit in lists/tables         |
| Delete connection/item     | `Trash2`       | `lucide-react` | inline delete in lists/tables       |
| Search field               | `Search`       | `lucide-react` | search inputs                       |
| Filter control             | `Filter`       | `lucide-react` | filter toolbar buttons              |
| Dropdown indicator         | `ChevronDown`  | `lucide-react` | select/dropdown fields              |
| Task status: done          | `Check`        | `lucide-react` | done state indicator                |
| Task status: failed        | `CircleAlert`  | `lucide-react` | failed/error state                  |
| Task status: in_progress   | `RefreshCw`    | `lucide-react` | active execution indicator          |
| Worktree / cockpit: open   | `ExternalLink` | `lucide-react` | open cockpit or worktree action     |
| Worktree: delete           | `Trash2`       | `lucide-react` | delete worktree action              |
| Message: delivered         | `CircleCheck`  | `lucide-react` | delivered status                    |
| Message: rejected          | `CircleAlert`  | `lucide-react` | rejected or failed status           |

## 1. Product Intent

`agent-cockpit` is a Tauri 2 desktop app for operating multiple AI agents as a visible team (Leader + Members) in a single cockpit UI.

Core goals:

- Visualize live agent execution (embedded `xterm.js` PTY terminals inside React Flow nodes)
- Visualize communication topology (directed edges between agent nodes)
- Track task lifecycle (`queued/sent/acknowledged/in_progress/in_review/done/failed`) and ACK/heartbeat SLAs
- Exchange messages between agents along the directed edges, held until the receiver waits for input ([messaging.md](messaging.md))
- Run isolated parallel work with git worktrees and per-worktree Claude Code hooks

## 2. Routing Architecture (`@tanstack/react-router`)

- Multi-route SPA managed by `@tanstack/react-router` (`src/router.tsx`) with 9 registered routes (7 primary screens + 2 redirects)
- Top header navigation preserves the active `$cockpit_id` parameter across `settings`, `tasks`, `messages`, and `worktrees` (falling back to `"default"` on unscoped routes)
- Async data fetching and mutations are standardized on `@tanstack/react-query`
- `ProjectGate` wraps the router and shows the project picker until a project is open

## Route Map

| Route                                  | Screen / Component                | Status      | Notes                                                                                                              |
| -------------------------------------- | --------------------------------- | ----------- | ------------------------------------------------------------------------------------------------------------------ |
| `/`                                    | `SCR-050` `CockpitListRoute`      | Implemented | list, search, create, delete, and open cockpits                                                                    |
| `/bootstrap`                           | `SCR-060` `MvpRoute`              | Implemented | inspect `.wt` worktrees and launch session query                                                                   |
| `/agent-cockpit/$cockpit_id`           | `SCR-100` / `SCR-120` `HomeRoute` | Implemented | editable React Flow graph + `AgentNode` PTY terminals (`?pty`, `?task_id`, `?taskId`, `?agent`, `?member`, `?cwd`) |
| `/cockpit`                             | `LegacyCockpitRedirect`           | Implemented | redirects to `/agent-cockpit/default`                                                                              |
| `/agent-cockpit/$cockpit_id/settings`  | `SCR-150` `SettingsRoute`         | Implemented | `AgentSettingsPanel` TOML profile editor                                                                           |
| `/settings`                            | `LegacySettingsRedirect`          | Implemented | redirects to `/agent-cockpit/default/settings`                                                                     |
| `/agent-cockpit/$cockpit_id/tasks`     | `SCR-130` `TaskLifecycleRoute`    | Implemented | realtime lifecycle monitor and 10m/20m SLA alerts                                                                  |
| `/agent-cockpit/$cockpit_id/messages`  | `SCR-140` `MessagesRoute`         | Implemented | send, deliver, and cancel messages between agents                                                                  |
| `/agent-cockpit/$cockpit_id/worktrees` | `SCR-160` `WorktreeManagerRoute`  | Implemented | open, close, and delete worktrees under `.wt`                                                                      |

## 3. Primary Users

- Human orchestrator/operator
- Leader agent
- Member agents

## 4. Information Architecture

1. Cockpit List (`/`, implemented)
2. MVP Session Bootstrap (`/bootstrap`, implemented)
3. Cockpit Desktop & Embedded PTY Terminals (`/agent-cockpit/$cockpit_id`, implemented)
4. Task & Lifecycle Monitor (`/agent-cockpit/$cockpit_id/tasks`, implemented)
5. Agent Settings (`/agent-cockpit/$cockpit_id/settings`, implemented)
6. Messages (`/agent-cockpit/$cockpit_id/messages`, implemented)
7. Worktree Manager (`/agent-cockpit/$cockpit_id/worktrees`, implemented)

## 5. Screen Metadata

### SCR-050: Cockpit List

- Status: Implemented (`src/routes/CockpitListRoute.tsx`)
- Route: `/`
- Purpose: manage and select agent cockpit instances
- Commands: `cockpit_list`, `cockpit_create`, `cockpit_delete`

### SCR-060: MVP Session Bootstrap

- Status: Implemented (`src/routes/MvpRoute.tsx`)
- Route: `/bootstrap`
- Purpose: select detected `.wt` worktrees, configure `taskId` / `member` / `cwd`, and navigate into `/agent-cockpit/default`
- Commands: `worktree_list`

### SCR-100 & SCR-120: Cockpit Desktop and PTY Terminal Nodes

- Status: Implemented (`src/routes/HomeRoute.tsx`, `src/App.tsx`, `src/components/AgentNode.tsx`)
- Route: `/agent-cockpit/$cockpit_id`
- Purpose: editable graph of agent nodes and directed edges, saved to `.agent-cockpit/cockpits/<cockpit_id>.json`, with an `xterm.js` terminal in each node
- Commands: `cockpit_get`, `cockpit_save`, `node_activity_list`, `pty_create`, `pty_write`, `pty_resize`, `pty_close`
- Event stream: `pty-output`, `node-activity`
- Collapsing a node hides its terminal and keeps the process. The process ends with the "terminate" button, with the node or cockpit, or with the worktree it runs in.
- Border colour by activity:

| Activity          | Border  |
| ----------------- | ------- |
| not started       | slate   |
| waiting for input | amber   |
| running           | emerald |
| error             | red     |
| process exited    | violet  |

### SCR-130: Task & Lifecycle Monitor

- Status: Implemented (`src/routes/TaskLifecycleRoute.tsx`)
- Route: `/agent-cockpit/$cockpit_id/tasks`
- Purpose: operational visibility of task lifecycle states (`queued`, `sent`, `acknowledged`, `in_progress`, `in_review`, `done`, `failed`) and SLA alerts (`ACK <= 10m`, `heartbeat <= 20m`)
- Commands: `task_register_definition`, `task_transition_lifecycle`, `task_get_lifecycle`, `monitoring_get_lifecycle_state`
- Event stream: `monitoring-lifecycle`

### SCR-140: Messages

- Status: Implemented (`src/routes/MessagesRoute.tsx`)
- Route: `/agent-cockpit/$cockpit_id/messages`
- Purpose: send messages along the edges of the graph, and deliver or cancel held messages
- Commands: `cockpit_message_send`, `cockpit_message_list`, `cockpit_message_deliver`, `cockpit_message_cancel`
- Event stream: `cockpit-messages`

### SCR-150: Agent Settings

- Status: Implemented (`src/routes/SettingsRoute.tsx`, `src/components/AgentSettingsPanel.tsx`)
- Route: `/agent-cockpit/$cockpit_id/settings`
- Purpose: edit agent runtime profiles (`id`, `name`, `command`, `systemPrompt`, `toolRestrictions`) persisted in `.agent-cockpit/cockpits/<cockpit_id>/agent-settings.toml`
- Commands: `agent_settings_get`, `agent_settings_save`

### SCR-160: Worktree Manager

- Status: Implemented (`src/routes/WorktreeManagerRoute.tsx`)
- Route: `/agent-cockpit/$cockpit_id/worktrees`
- Purpose: manage task-isolated git worktree lifecycle. Deleting a worktree ends the terminals that run in it.
- Commands: `worktree_open`, `worktree_close`, `worktree_delete`, `worktree_list`

## 6. Recommended Pencil Artboards

1. Desktop: 1440x900 (primary default Tauri window size; minimum 960x640)
2. Tablet: 1024x768 (compact operations)
3. Mobile reference: 390x844 (monitoring-only concept)

## 7. Scope Alignment Notes

- Design source file: `docs/design-pencil.pen`
- Implemented routes: every route in the route map
