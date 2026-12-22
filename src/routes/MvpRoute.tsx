import { useQuery } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { type ChangeEvent, useMemo, useState } from "react";
import { buildCockpitSearch, buildCockpitSearchParams } from "../mvpBootstrap";
import { worktreeList } from "../worktreeApi";

const members = ["Leader", "MemberA", "MemberB"] as const;
type BootstrapMember = (typeof members)[number];

type BootstrapFormState = {
  taskId: string;
  member: BootstrapMember;
  cwd: string;
};

function isBootstrapMember(value: string): value is BootstrapMember {
  return value === "Leader" || value === "MemberA" || value === "MemberB";
}

const defaultFormState: BootstrapFormState = {
  taskId: "",
  member: "MemberA",
  cwd: "",
};

export function MvpRoute() {
  const [form, setForm] = useState<BootstrapFormState>(defaultFormState);

  const {
    data: rows = [],
    isLoading: loading,
    error: queryError,
    refetch,
  } = useQuery({
    queryKey: ["worktreeList", ".wt"] as const,
    queryFn: () => worktreeList({ basedir: ".wt" }),
  });

  const error = queryError ? String(queryError) : null;

  const search = useMemo(
    () =>
      buildCockpitSearch({
        taskId: form.taskId,
        member: form.member,
        cwd: form.cwd,
      }),
    [form],
  );

  const searchParams = useMemo(
    () =>
      buildCockpitSearchParams({
        taskId: form.taskId,
        member: form.member,
        cwd: form.cwd,
      }),
    [form],
  );

  function handleMemberChange(event: ChangeEvent<HTMLSelectElement>) {
    const nextValue = event.target.value;
    if (!isBootstrapMember(nextValue)) {
      return;
    }
    setForm((current) => ({
      ...current,
      member: nextValue,
    }));
  }

  function handleReload() {
    void refetch();
  }

  function handleUseCwd(worktreeDir: string) {
    setForm((current) => ({
      ...current,
      cwd: worktreeDir,
    }));
  }

  return (
    <div className="h-full overflow-auto p-4 sm:p-6">
      <div className="mx-auto flex w-full max-w-5xl flex-col gap-4">
        <section className="rounded-xl border border-slate-800 bg-slate-900/80 p-4 sm:p-5">
          <div className="flex flex-wrap items-start justify-between gap-3">
            <div className="space-y-1">
              <h2 className="m-0 text-xl font-semibold tracking-[0.02em] text-slate-100">
                MVP Session Bootstrap
              </h2>
              <div className="m-0 text-sm text-slate-400">
                Prepare task context, then start the cockpit terminal + graph
                session.
              </div>
            </div>
            <div className="flex flex-wrap gap-2">
              <Link
                to="/agent-cockpit/$cockpit_id/settings"
                params={{ cockpit_id: "default" }}
                className="rounded-md border border-slate-600 px-3 py-1.5 text-sm text-slate-200 transition hover:border-cyan-300 hover:text-cyan-100"
              >
                open settings
              </Link>
              <button
                type="button"
                onClick={handleReload}
                disabled={loading}
                className="rounded-md border border-slate-600 px-3 py-1.5 text-sm text-slate-200 disabled:opacity-50"
              >
                {loading ? "loading..." : "reload worktrees"}
              </button>
            </div>
          </div>

          <div className="mt-4 grid gap-3 sm:grid-cols-3">
            <label className="space-y-1 text-xs uppercase tracking-[0.08em] text-slate-400">
              task id
              <input
                aria-label="task id"
                value={form.taskId}
                onChange={(event) =>
                  setForm((current) => ({
                    ...current,
                    taskId: event.target.value,
                  }))
                }
                placeholder="CON-31"
                className="w-full rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm normal-case tracking-normal text-slate-100"
              />
            </label>
            <label className="space-y-1 text-xs uppercase tracking-[0.08em] text-slate-400">
              member
              <select
                aria-label="member"
                value={form.member}
                onChange={handleMemberChange}
                className="w-full rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm normal-case tracking-normal text-slate-100"
              >
                {members.map((member) => (
                  <option key={member} value={member}>
                    {member}
                  </option>
                ))}
              </select>
            </label>
            <label className="space-y-1 text-xs uppercase tracking-[0.08em] text-slate-400">
              cwd
              <input
                aria-label="cwd"
                value={form.cwd}
                onChange={(event) =>
                  setForm((current) => ({
                    ...current,
                    cwd: event.target.value,
                  }))
                }
                placeholder="./.wt/con-31-mvp"
                className="w-full rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm normal-case tracking-normal text-slate-100"
              />
            </label>
          </div>

          <div className="mt-4 flex flex-wrap items-center gap-2">
            <Link
              to="/agent-cockpit/$cockpit_id"
              params={{ cockpit_id: "default" }}
              search={searchParams}
              className="rounded-md border border-cyan-400 bg-cyan-400 px-3 py-1.5 text-sm font-semibold text-slate-900 transition hover:brightness-110"
            >
              start cockpit session
            </Link>
            <span className="text-xs text-slate-500">
              /agent-cockpit/default{search || ""}
            </span>
          </div>

          {error ? (
            <div
              role="alert"
              className="mt-3 rounded-md border border-rose-900 bg-rose-950/60 px-3 py-2 text-sm text-rose-300"
            >
              {error}
            </div>
          ) : null}
        </section>

        <section className="rounded-xl border border-slate-800 bg-slate-900/70 p-4 sm:p-5">
          <div className="mb-3 flex items-center justify-between gap-2">
            <h3 className="m-0 text-sm font-semibold uppercase tracking-[0.08em] text-slate-300">
              Detected Worktrees
            </h3>
            <span className="text-xs text-slate-500">
              {rows.length} item(s)
            </span>
          </div>
          {rows.length === 0 ? (
            <div className="m-0 text-sm text-slate-400">
              {loading
                ? "Loading worktrees..."
                : "No worktrees detected under .wt"}
            </div>
          ) : (
            <ul className="m-0 grid list-none gap-2 p-0">
              {rows.map((row) => (
                <li
                  key={row.worktreeDir}
                  className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-slate-800 bg-slate-950/70 px-3 py-2"
                >
                  <div className="min-w-0">
                    <div className="m-0 text-sm font-semibold text-slate-100">
                      {row.branch}
                    </div>
                    <div className="m-0 truncate text-xs text-slate-500">
                      {row.worktreeDir}
                    </div>
                  </div>
                  <div className="flex items-center gap-2">
                    <span className="rounded border border-slate-700 px-2 py-0.5 text-[10px] uppercase tracking-[0.08em] text-slate-300">
                      {row.opened ? "open" : "closed"}
                    </span>
                    <button
                      type="button"
                      onClick={() => handleUseCwd(row.worktreeDir)}
                      className="rounded border border-slate-600 px-2 py-1 text-xs uppercase tracking-[0.08em] text-slate-200 hover:border-cyan-300 hover:text-cyan-100"
                    >
                      use cwd
                    </button>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </section>
      </div>
    </div>
  );
}
