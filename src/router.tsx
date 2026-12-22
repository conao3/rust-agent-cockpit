import {
  Link,
  Navigate,
  Outlet,
  createMemoryHistory,
  createRootRoute,
  createRoute,
  createRouter,
  useParams,
} from "@tanstack/react-router";
import { CockpitListRoute } from "./routes/CockpitListRoute";
import { HomeRoute } from "./routes/HomeRoute";
import { LinearInboxRoute } from "./routes/LinearInboxRoute";
import { MvpRoute } from "./routes/MvpRoute";
import { SettingsRoute } from "./routes/SettingsRoute";
import { TaskLifecycleRoute } from "./routes/TaskLifecycleRoute";
import { WorktreeManagerRoute } from "./routes/WorktreeManagerRoute";

const navLinkClass =
  "rounded-full border border-slate-600 px-3 py-1 text-[11px] font-semibold uppercase tracking-[0.1em] text-slate-300 transition hover:border-cyan-300 hover:text-cyan-100";

type CockpitRouteSearch = {
  pty?: string;
  task_id?: string;
  taskId?: string;
  agent?: string;
  member?: string;
  cwd?: string;
};

function parseOptionalSearchParam(value: unknown): string | undefined {
  if (typeof value !== "string") {
    return undefined;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

function validateCockpitSearch(
  search: Record<string, unknown>,
): CockpitRouteSearch {
  const result: CockpitRouteSearch = {};
  const pty = parseOptionalSearchParam(search.pty);
  const taskIdSnake = parseOptionalSearchParam(search.task_id);
  const taskIdCamel = parseOptionalSearchParam(search.taskId);
  const agent = parseOptionalSearchParam(search.agent);
  const member = parseOptionalSearchParam(search.member);
  const cwd = parseOptionalSearchParam(search.cwd);
  if (pty) result.pty = pty;
  if (taskIdSnake) result.task_id = taskIdSnake;
  if (taskIdCamel) result.taskId = taskIdCamel;
  if (agent) result.agent = agent;
  if (member) result.member = member;
  if (cwd) result.cwd = cwd;
  return result;
}

function RootLayout() {
  const params = useParams({ strict: false });
  const activeCockpitId =
    typeof params.cockpit_id === "string" && params.cockpit_id.trim().length > 0
      ? params.cockpit_id
      : "default";

  return (
    <div className="flex h-full w-full flex-col">
      <header className="flex items-center justify-between gap-3 border-b border-slate-800 bg-slate-950/95 px-3 py-2">
        <h1 className="m-0 text-xs font-bold uppercase tracking-[0.14em] text-slate-100">
          agent-cockpit
        </h1>
        <nav className="flex gap-2" aria-label="primary">
          <Link
            to="/"
            className={navLinkClass}
            activeProps={{
              className: `${navLinkClass} border-cyan-300 bg-cyan-300 text-slate-900`,
            }}
          >
            cockpits
          </Link>
          <Link
            to="/bootstrap"
            className={navLinkClass}
            activeProps={{
              className: `${navLinkClass} border-cyan-300 bg-cyan-300 text-slate-900`,
            }}
          >
            mvp
          </Link>
          <Link
            to="/agent-cockpit/$cockpit_id/settings"
            params={{ cockpit_id: activeCockpitId }}
            className={navLinkClass}
            activeProps={{
              className: `${navLinkClass} border-cyan-300 bg-cyan-300 text-slate-900`,
            }}
          >
            settings
          </Link>
          <Link
            to="/agent-cockpit/$cockpit_id/tasks"
            params={{ cockpit_id: activeCockpitId }}
            className={navLinkClass}
            activeProps={{
              className: `${navLinkClass} border-cyan-300 bg-cyan-300 text-slate-900`,
            }}
          >
            tasks
          </Link>
          <Link
            to="/agent-cockpit/$cockpit_id/inbox"
            params={{ cockpit_id: activeCockpitId }}
            className={navLinkClass}
            activeProps={{
              className: `${navLinkClass} border-cyan-300 bg-cyan-300 text-slate-900`,
            }}
          >
            inbox
          </Link>
          <Link
            to="/agent-cockpit/$cockpit_id/worktrees"
            params={{ cockpit_id: activeCockpitId }}
            className={navLinkClass}
            activeProps={{
              className: `${navLinkClass} border-cyan-300 bg-cyan-300 text-slate-900`,
            }}
          >
            worktrees
          </Link>
        </nav>
      </header>
      <section className="min-h-0 flex-1">
        <Outlet />
      </section>
    </div>
  );
}

const rootRoute = createRootRoute({
  component: RootLayout,
});

const homeRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/",
  component: CockpitListRoute,
});

const mvpRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/bootstrap",
  component: MvpRoute,
});

const cockpitRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/agent-cockpit/$cockpit_id",
  validateSearch: validateCockpitSearch,
  component: HomeRoute,
});

const settingsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/agent-cockpit/$cockpit_id/settings",
  component: SettingsRoute,
});

function LegacySettingsRedirect() {
  return (
    <Navigate
      to="/agent-cockpit/$cockpit_id/settings"
      params={{ cockpit_id: "default" }}
      replace
    />
  );
}

function LegacyCockpitRedirect() {
  return (
    <Navigate
      to="/agent-cockpit/$cockpit_id"
      params={{ cockpit_id: "default" }}
      replace
    />
  );
}

function LegacyInboxRedirect() {
  return (
    <Navigate
      to="/agent-cockpit/$cockpit_id/inbox"
      params={{ cockpit_id: "default" }}
      replace
    />
  );
}

const legacyCockpitRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/cockpit",
  component: LegacyCockpitRedirect,
});

const legacySettingsRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/settings",
  component: LegacySettingsRedirect,
});

const taskLifecycleRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/agent-cockpit/$cockpit_id/tasks",
  component: TaskLifecycleRoute,
});

const linearInboxRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/agent-cockpit/$cockpit_id/inbox",
  component: LinearInboxRoute,
});

const legacyLinearInboxRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/linear-inbox",
  component: LegacyInboxRedirect,
});

const worktreeRoute = createRoute({
  getParentRoute: () => rootRoute,
  path: "/agent-cockpit/$cockpit_id/worktrees",
  component: WorktreeManagerRoute,
});

const routeTree = rootRoute.addChildren([
  homeRoute,
  mvpRoute,
  cockpitRoute,
  legacyCockpitRoute,
  settingsRoute,
  legacySettingsRoute,
  taskLifecycleRoute,
  linearInboxRoute,
  legacyLinearInboxRoute,
  worktreeRoute,
]);

export function createAppRouter(
  history?: ReturnType<typeof createMemoryHistory>,
) {
  return createRouter({
    routeTree,
    ...(history ? { history } : {}),
  });
}

export const router = createAppRouter();

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
