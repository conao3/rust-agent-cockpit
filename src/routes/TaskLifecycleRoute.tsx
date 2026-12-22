import {
  useMutation,
  useQueries,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { useParams } from "@tanstack/react-router";
import { type ChangeEvent, useEffect, useMemo, useState } from "react";
import {
  lifecycleStates,
  monitoringGetLifecycleState,
  parseLifecycleIngestResponse,
  taskGetLifecycle,
  taskRegisterDefinition,
  taskTransitionLifecycle,
  type LifecycleState,
  type TaskLifecycleSnapshot,
} from "../taskLifecycleApi";

const ACK_SLA_THRESHOLD_MS = 10 * 60_000;
const HEARTBEAT_SLA_THRESHOLD_MS = 20 * 60_000;

const uiStates = [
  "queued",
  "sent",
  "acknowledged",
  "in_progress",
  "in_review",
  "done",
  "failed",
] as const;
type UiState = (typeof uiStates)[number];

type MemberFilter = "all" | string;

type TrackedTarget = {
  taskId: string;
  member: string;
  fallbackTitle: string | null;
};

type TrackedTask = {
  taskId: string;
  member: string;
  title: string | null;
  state: LifecycleState | null;
  updatedAtMs: number | null;
  historyLen: number;
  lastEventId: string | null;
};

type SlaStatus = "ok" | "warning" | "breach";

type TaskSla = {
  status: SlaStatus;
  elapsedMs: number | null;
};

function isUiState(value: string): value is UiState {
  return (
    value === "queued" ||
    value === "sent" ||
    value === "acknowledged" ||
    value === "in_progress" ||
    value === "in_review" ||
    value === "done" ||
    value === "failed"
  );
}

function isStatusFilter(value: string): value is UiState | "all" {
  return value === "all" || isUiState(value);
}

function taskQueryKey(taskId: string, member: string) {
  return ["taskLifecycle", taskId, member] as const;
}

function formatElapsed(elapsedMs: number | null): string {
  if (elapsedMs === null) {
    return "-";
  }
  if (elapsedMs < 1_000) {
    return "0s ago";
  }
  const seconds = Math.floor(elapsedMs / 1_000);
  if (seconds < 60) {
    return `${seconds}s ago`;
  }
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) {
    return `${minutes}m ago`;
  }
  const hours = Math.floor(minutes / 60);
  return `${hours}h ago`;
}

function toUiState(task: TrackedTask): UiState {
  if (task.state === "done") {
    return "done";
  }
  if (task.state === "failed") {
    return "failed";
  }
  const event = task.lastEventId?.toLowerCase() ?? "";
  if (
    task.state === "in_progress" &&
    /(?:^|[^a-z0-9])in_review(?:$|[^a-z0-9])/.test(event)
  ) {
    return "in_review";
  }
  switch (task.state) {
    case "sent":
      return "sent";
    case "ack":
      return "acknowledged";
    case "in_progress":
      return "in_progress";
    default:
      return "queued";
  }
}

const statusMeta: Record<UiState, { icon: string; textClass: string }> = {
  queued: { icon: "◌", textClass: "text-neutral-400" },
  sent: { icon: "➤", textClass: "text-neutral-300" },
  acknowledged: { icon: "◉", textClass: "text-sky-400" },
  in_progress: { icon: "⧗", textClass: "text-amber-400" },
  in_review: { icon: "⌁", textClass: "text-blue-400" },
  done: { icon: "✓", textClass: "text-emerald-400" },
  failed: { icon: "✕", textClass: "text-rose-400" },
};

const matrixOrder: UiState[] = [
  "queued",
  "sent",
  "acknowledged",
  "in_progress",
  "in_review",
  "done",
  "failed",
];

function toSla(task: TrackedTask, now: number): TaskSla {
  if (task.updatedAtMs === null) {
    return { status: "ok", elapsedMs: null };
  }
  const elapsedMs = Math.max(0, now - task.updatedAtMs);
  if (task.state === null || task.state === "done" || task.state === "failed") {
    return { status: "ok", elapsedMs };
  }
  const thresholdMs =
    task.state === "sent" ? ACK_SLA_THRESHOLD_MS : HEARTBEAT_SLA_THRESHOLD_MS;
  if (elapsedMs >= thresholdMs) {
    return { status: "breach", elapsedMs };
  }
  if (elapsedMs >= thresholdMs * 0.75) {
    return { status: "warning", elapsedMs };
  }
  return { status: "ok", elapsedMs };
}

function snapshotToTrackedTask(snapshot: TaskLifecycleSnapshot): TrackedTask {
  return {
    taskId: snapshot.taskId,
    member: snapshot.member,
    title: snapshot.title,
    state: snapshot.state,
    updatedAtMs: snapshot.updatedAtMs,
    historyLen: snapshot.historyLen,
    lastEventId: snapshot.lastEventId,
  };
}

function emptyTrackedTask(target: TrackedTarget): TrackedTask {
  return {
    taskId: target.taskId,
    member: target.member,
    title: target.fallbackTitle,
    state: null,
    updatedAtMs: null,
    historyLen: 0,
    lastEventId: null,
  };
}

async function fetchTrackedTaskSnapshot(
  target: TrackedTarget,
  queryClient: QueryClient,
): Promise<TrackedTask> {
  try {
    const snapshot = await taskGetLifecycle({
      taskId: target.taskId,
      member: target.member,
    });
    return snapshotToTrackedTask(snapshot);
  } catch {
    try {
      const fallback = await monitoringGetLifecycleState({
        taskId: target.taskId,
        member: target.member,
      });
      if (fallback) {
        const existing = queryClient.getQueryData<TrackedTask>(
          taskQueryKey(target.taskId, target.member),
        );
        return {
          taskId: fallback.taskId,
          member: fallback.member,
          title: existing?.title ?? target.fallbackTitle,
          state: fallback.state,
          updatedAtMs: fallback.updatedAtMs,
          historyLen: fallback.historyLen,
          lastEventId: fallback.lastEventId,
        };
      }
    } catch {
      const cached = queryClient.getQueryData<TrackedTask>(
        taskQueryKey(target.taskId, target.member),
      );
      if (cached) {
        return cached;
      }
    }
    return (
      queryClient.getQueryData<TrackedTask>(
        taskQueryKey(target.taskId, target.member),
      ) ?? emptyTrackedTask(target)
    );
  }
}

export function TaskLifecycleRoute() {
  const { cockpit_id: cockpitId } = useParams({
    from: "/agent-cockpit/$cockpit_id/tasks",
  });
  const queryClient = useQueryClient();
  const [trackedTargets, setTrackedTargets] = useState<TrackedTarget[]>([]);
  const [taskIdInput, setTaskIdInput] = useState("");
  const [memberInput, setMemberInput] = useState("MemberA");
  const [titleInput, setTitleInput] = useState("");
  const [statusFilter, setStatusFilter] = useState<UiState | "all">("all");
  const [memberFilter, setMemberFilter] = useState<MemberFilter>("all");
  const [query, setQuery] = useState("");
  const [tick, setTick] = useState(() => Date.now());
  const [message, setMessage] = useState<string | null>(null);
  const [lastRealtime, setLastRealtime] = useState<number | null>(null);

  useEffect(() => {
    const timer = window.setInterval(() => {
      setTick(Date.now());
    }, 1_000);
    return () => {
      window.clearInterval(timer);
    };
  }, []);

  const taskQueries = useQueries({
    queries: trackedTargets.map((target) => ({
      queryKey: taskQueryKey(target.taskId, target.member),
      queryFn: () => fetchTrackedTaskSnapshot(target, queryClient),
      staleTime: 30_000,
    })),
  });

  const tasks = useMemo(
    () =>
      trackedTargets.map(
        (target, index) =>
          taskQueries[index]?.data ??
          queryClient.getQueryData<TrackedTask>(
            taskQueryKey(target.taskId, target.member),
          ) ??
          emptyTrackedTask(target),
      ),
    [trackedTargets, taskQueries, queryClient],
  );

  useEffect(() => {
    let disposed = false;
    let detach: UnlistenFn | undefined;

    async function subscribe() {
      try {
        const unlisten = await listen<unknown>(
          "monitoring-lifecycle",
          (event) => {
            if (disposed) {
              return;
            }
            try {
              const payload = parseLifecycleIngestResponse(event.payload);
              if (!payload.taskId.trim() || !payload.member.trim()) {
                return;
              }
              const key = taskQueryKey(payload.taskId, payload.member);
              queryClient.setQueryData<TrackedTask>(key, (previous) => {
                if (!previous) {
                  return {
                    taskId: payload.taskId,
                    member: payload.member,
                    title: null,
                    state: payload.currentState,
                    updatedAtMs: payload.updatedAtMs,
                    historyLen: 1,
                    lastEventId: payload.eventKey,
                  };
                }
                const nextHistoryLen =
                  payload.decision === "duplicate"
                    ? previous.historyLen
                    : previous.historyLen + 1;
                return {
                  ...previous,
                  state: payload.currentState,
                  updatedAtMs: payload.updatedAtMs,
                  historyLen: nextHistoryLen,
                  lastEventId:
                    payload.decision === "applied"
                      ? payload.eventKey
                      : previous.lastEventId,
                };
              });
              setTrackedTargets((current) => {
                const exists = current.some(
                  (entry) =>
                    entry.taskId === payload.taskId &&
                    entry.member === payload.member,
                );
                if (exists) {
                  return current;
                }
                return [
                  ...current,
                  {
                    taskId: payload.taskId,
                    member: payload.member,
                    fallbackTitle: null,
                  },
                ];
              });
              setLastRealtime(Date.now());
            } catch {
              return;
            }
          },
        );
        if (disposed) {
          unlisten();
          return;
        }
        detach = unlisten;
      } catch {
        return;
      }
    }

    void subscribe();
    return () => {
      disposed = true;
      detach?.();
    };
  }, [queryClient]);

  const registerMutation = useMutation({
    mutationFn: taskRegisterDefinition,
    onSuccess: (snapshot) => {
      const tracked = snapshotToTrackedTask(snapshot);
      queryClient.setQueryData(
        taskQueryKey(snapshot.taskId, snapshot.member),
        tracked,
      );
      setTrackedTargets((current) => {
        const index = current.findIndex(
          (entry) =>
            entry.taskId === snapshot.taskId &&
            entry.member === snapshot.member,
        );
        if (index < 0) {
          return [
            ...current,
            {
              taskId: snapshot.taskId,
              member: snapshot.member,
              fallbackTitle: snapshot.title,
            },
          ];
        }
        return current.map((entry, idx) =>
          idx === index ? { ...entry, fallbackTitle: snapshot.title } : entry,
        );
      });
      setMessage("registered");
    },
    onError: (error) => {
      setMessage(String(error));
    },
  });

  const transitionMutation = useMutation({
    mutationFn: taskTransitionLifecycle,
    onSuccess: (snapshot) => {
      queryClient.setQueryData(
        taskQueryKey(snapshot.taskId, snapshot.member),
        snapshotToTrackedTask(snapshot),
      );
      setMessage(
        `transitioned ${snapshot.taskId}/${snapshot.member} -> ${snapshot.state ?? "queued"}`,
      );
    },
    onError: (error) => {
      setMessage(String(error));
    },
  });

  function handleRegister() {
    setMessage(null);
    registerMutation.mutate({
      taskId: taskIdInput.trim(),
      member: memberInput.trim(),
      title: titleInput.trim() || undefined,
    });
  }

  function handleRefresh() {
    setMessage(null);
    void queryClient.invalidateQueries({ queryKey: ["taskLifecycle"] });
  }

  function handleTransition(task: TrackedTask, state: LifecycleState) {
    setMessage(null);
    transitionMutation.mutate({
      taskId: task.taskId,
      member: task.member,
      state,
      source: "ui_task_lifecycle_monitor",
    });
  }

  function handleStatusFilterChange(event: ChangeEvent<HTMLSelectElement>) {
    const next = event.target.value;
    if (isStatusFilter(next)) {
      setStatusFilter(next);
    }
  }

  const memberChoices = useMemo(() => {
    const members = Array.from(
      new Set(tasks.map((task) => task.member)),
    ).sort();
    return ["all", ...members];
  }, [tasks]);

  const filtered = useMemo(() => {
    const normalizedQuery = query.trim().toLowerCase();
    return tasks.filter((task) => {
      const uiState = toUiState(task);
      if (statusFilter !== "all" && uiState !== statusFilter) {
        return false;
      }
      if (memberFilter !== "all" && task.member !== memberFilter) {
        return false;
      }
      if (!normalizedQuery) {
        return true;
      }
      return (
        task.taskId.toLowerCase().includes(normalizedQuery) ||
        task.member.toLowerCase().includes(normalizedQuery) ||
        (task.title ?? "").toLowerCase().includes(normalizedQuery)
      );
    });
  }, [memberFilter, query, statusFilter, tasks]);

  const counts = useMemo(() => {
    const result: Record<UiState, number> = {
      queued: 0,
      sent: 0,
      acknowledged: 0,
      in_progress: 0,
      in_review: 0,
      done: 0,
      failed: 0,
    };
    for (const task of tasks) {
      result[toUiState(task)] += 1;
    }
    return result;
  }, [tasks]);

  const alerts = useMemo(() => {
    return filtered
      .map((task) => ({ task, sla: toSla(task, tick) }))
      .filter((entry) => entry.sla.status !== "ok")
      .sort((a, b) => (b.sla.elapsedMs ?? 0) - (a.sla.elapsedMs ?? 0));
  }, [filtered, tick]);

  return (
    <div className="h-full overflow-auto bg-[#0c0c0c] p-6 sm:p-8">
      <div className="mx-auto flex w-full max-w-[1360px] flex-col gap-6">
        <header className="flex flex-wrap items-start justify-between gap-3 border-b border-[#1f1f1f] pb-4">
          <div>
            <div className="m-0 font-mono text-xs text-[#737373]">
              task_lifecycle_monitor
            </div>
            <h2 className="m-0 font-mono text-2xl font-semibold text-[#e5e5e5]">
              Task Lifecycle Monitor
            </h2>
            <div className="m-0 mt-1 font-mono text-xs text-[#737373]">
              real-time task orchestration state across agents
            </div>
          </div>
          <div className="text-right font-mono text-xs text-[#737373]">
            <div className="m-0">cockpit: {cockpitId}</div>
            <div className="m-0">
              realtime:{" "}
              {lastRealtime ? formatElapsed(tick - lastRealtime) : "waiting"}
            </div>
            <div className="m-0">tracked: {tasks.length}</div>
          </div>
        </header>

        <section className="grid gap-3 md:grid-cols-2 xl:grid-cols-7">
          {matrixOrder.map((state) => {
            const meta = statusMeta[state];
            return (
              <article
                key={state}
                className="rounded border border-[#1f1f1f] bg-[#171717] p-3 font-mono"
              >
                <div
                  className={`m-0 text-[11px] uppercase tracking-[0.08em] ${meta.textClass}`}
                >
                  {state}
                </div>
                <div
                  className={`m-0 mt-1 text-xl font-semibold ${meta.textClass}`}
                >
                  {meta.icon} {counts[state]}
                </div>
              </article>
            );
          })}
        </section>

        <section className="rounded border border-[#1f1f1f] bg-[#171717] p-4">
          <div className="grid gap-3 md:grid-cols-5">
            <input
              aria-label="task id"
              value={taskIdInput}
              onChange={(event) => setTaskIdInput(event.target.value)}
              placeholder="CON-101"
              className="rounded border border-[#2a2a2a] bg-[#111111] px-3 py-2 font-mono text-sm text-[#e5e5e5]"
            />
            <input
              aria-label="member"
              value={memberInput}
              onChange={(event) => setMemberInput(event.target.value)}
              placeholder="MemberA"
              className="rounded border border-[#2a2a2a] bg-[#111111] px-3 py-2 font-mono text-sm text-[#e5e5e5]"
            />
            <input
              aria-label="title"
              value={titleInput}
              onChange={(event) => setTitleInput(event.target.value)}
              placeholder="Task title"
              className="rounded border border-[#2a2a2a] bg-[#111111] px-3 py-2 font-mono text-sm text-[#e5e5e5]"
            />
            <button
              type="button"
              onClick={handleRegister}
              disabled={registerMutation.isPending}
              className="rounded border border-[#22c55e] bg-[#0f2d1a] px-3 py-2 font-mono text-sm font-semibold text-[#22c55e] disabled:opacity-50"
            >
              register
            </button>
            <button
              type="button"
              onClick={handleRefresh}
              className="rounded border border-[#3b82f6] bg-[#10213f] px-3 py-2 font-mono text-sm font-semibold text-[#60a5fa]"
            >
              refresh
            </button>
          </div>
          {message ? (
            <div className="m-0 mt-2 font-mono text-xs text-[#a3a3a3]">
              {message}
            </div>
          ) : null}
        </section>

        <section className="grid gap-4 xl:grid-cols-[1fr_360px]">
          <article className="rounded border border-[#1f1f1f] bg-[#171717] p-4">
            <div className="mb-3 flex flex-wrap items-center gap-2">
              <label className="font-mono text-xs text-[#737373]">
                status
                <select
                  aria-label="status filter"
                  value={statusFilter}
                  onChange={handleStatusFilterChange}
                  className="ml-2 rounded border border-[#2a2a2a] bg-[#111111] px-2 py-1 text-xs text-[#e5e5e5]"
                >
                  <option value="all">all</option>
                  {matrixOrder.map((state) => (
                    <option key={state} value={state}>
                      {state}
                    </option>
                  ))}
                </select>
              </label>
              <label className="font-mono text-xs text-[#737373]">
                member
                <select
                  aria-label="member filter"
                  value={memberFilter}
                  onChange={(event) => setMemberFilter(event.target.value)}
                  className="ml-2 rounded border border-[#2a2a2a] bg-[#111111] px-2 py-1 text-xs text-[#e5e5e5]"
                >
                  {memberChoices.map((member) => (
                    <option key={member} value={member}>
                      {member}
                    </option>
                  ))}
                </select>
              </label>
              <input
                aria-label="search task"
                value={query}
                onChange={(event) => setQuery(event.target.value)}
                placeholder="filter task/member/title"
                className="min-w-[220px] flex-1 rounded border border-[#2a2a2a] bg-[#111111] px-2 py-1 font-mono text-xs text-[#e5e5e5]"
              />
            </div>
            <div className="overflow-x-auto">
              <table className="w-full min-w-[760px] border-collapse font-mono text-xs">
                <thead>
                  <tr className="border-b border-[#1f1f1f] text-left text-[#525252]">
                    <th className="py-2 pr-3">task_id</th>
                    <th className="py-2 pr-3">member</th>
                    <th className="py-2 pr-3">current_state</th>
                    <th className="py-2 pr-3">last_heartbeat</th>
                    <th className="py-2 pr-3">sla_status</th>
                    <th className="py-2">actions</th>
                  </tr>
                </thead>
                <tbody>
                  {filtered.map((task) => {
                    const uiState = toUiState(task);
                    const meta = statusMeta[uiState];
                    const sla = toSla(task, tick);
                    const slaClass =
                      sla.status === "breach"
                        ? "text-rose-400"
                        : sla.status === "warning"
                          ? "text-amber-400"
                          : "text-emerald-400";
                    return (
                      <tr
                        key={`${task.taskId}:${task.member}`}
                        className="border-b border-[#1f1f1f] text-[#e5e5e5]"
                      >
                        <td className="py-2 pr-3 text-[#a3a3a3]">
                          {task.taskId}
                        </td>
                        <td className="py-2 pr-3">{task.member}</td>
                        <td className={`py-2 pr-3 ${meta.textClass}`}>
                          {meta.icon} {uiState}
                        </td>
                        <td className="py-2 pr-3 text-[#737373]">
                          {formatElapsed(sla.elapsedMs)}
                        </td>
                        <td className={`py-2 pr-3 uppercase ${slaClass}`}>
                          {sla.status}
                        </td>
                        <td className="py-2">
                          <div className="flex flex-wrap gap-1">
                            {lifecycleStates.map((state) => (
                              <button
                                key={state}
                                type="button"
                                onClick={() => handleTransition(task, state)}
                                className="rounded border border-[#2a2a2a] px-1.5 py-0.5 text-[10px] text-[#a3a3a3]"
                              >
                                {state}
                              </button>
                            ))}
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
              {filtered.length === 0 ? (
                <div className="m-0 py-4 font-mono text-xs text-[#737373]">
                  {tasks.length === 0
                    ? "no tracked tasks yet"
                    : "no tasks match active filters"}
                </div>
              ) : null}
            </div>
          </article>

          <aside className="rounded border border-[#1f1f1f] bg-[#171717] p-4 font-mono">
            <div className="mb-3 flex items-center justify-between">
              <h3 className="m-0 text-sm font-semibold text-rose-400">
                sla_alerts
              </h3>
              <span className="text-xs text-rose-300">
                {alerts.length} active
              </span>
            </div>
            <div className="space-y-2">
              {alerts.length === 0 ? (
                <div className="m-0 text-xs text-[#737373]">
                  no active SLA alerts
                </div>
              ) : null}
              {alerts.map(({ task, sla }) => (
                <article
                  key={`${task.taskId}:${task.member}`}
                  className={`rounded border p-2 ${
                    sla.status === "breach"
                      ? "border-rose-500/40 bg-rose-950/20"
                      : "border-amber-500/40 bg-amber-950/20"
                  }`}
                >
                  <div className="m-0 text-xs text-[#e5e5e5]">
                    {task.taskId} - {task.member}
                  </div>
                  <div className="m-0 mt-1 text-[11px] text-[#737373]">
                    elapsed: {formatElapsed(sla.elapsedMs)} / threshold{" "}
                    {task.state === "sent" ? "10m" : "20m"} (events:{" "}
                    {task.historyLen})
                  </div>
                </article>
              ))}
            </div>
          </aside>
        </section>
      </div>
    </div>
  );
}
