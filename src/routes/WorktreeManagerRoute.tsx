import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useParams } from "@tanstack/react-router";
import { type FormEvent, useState } from "react";
import {
  worktreeClose,
  worktreeDelete,
  worktreeList,
  worktreeOpen,
} from "../worktreeApi";

const basedir = ".wt";
const inputClass =
  "w-full rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm text-slate-100";
const labelClass = "grid gap-1 text-xs text-slate-400";
const actionClass =
  "rounded border border-slate-600 px-2 py-1 text-xs text-slate-200 hover:border-cyan-300 disabled:opacity-50";

export function WorktreeManagerRoute() {
  const { cockpit_id: cockpitId } = useParams({
    from: "/agent-cockpit/$cockpit_id/worktrees",
  });
  const queryClient = useQueryClient();
  const [branch, setBranch] = useState("");
  const [hook, setHook] = useState("");
  const [deletehook, setDeletehook] = useState("");
  const [copyignored, setCopyignored] = useState(false);
  const [force, setForce] = useState(false);

  const {
    data: rows = [],
    isLoading,
    error: listError,
  } = useQuery({
    queryKey: ["worktreeList", basedir] as const,
    queryFn: () => worktreeList({ basedir }),
  });
  function refresh() {
    return queryClient.invalidateQueries({
      queryKey: ["worktreeList", basedir] as const,
    });
  }
  const open = useMutation({
    mutationFn: worktreeOpen,
    onSuccess: () => setBranch(""),
    onSettled: refresh,
  });
  const close = useMutation({ mutationFn: worktreeClose, onSettled: refresh });
  const remove = useMutation({
    mutationFn: worktreeDelete,
    onSettled: refresh,
  });
  const busy = open.isPending || close.isPending || remove.isPending;
  const error = listError ?? open.error ?? close.error ?? remove.error;

  function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    open.mutate({
      branch: branch.trim(),
      basedir,
      hook: hook.trim() || undefined,
      deletehook: deletehook.trim() || undefined,
      copyignored,
    });
  }

  function onDelete(target: string) {
    const loss = force ? " Uncommitted changes will be lost." : "";
    if (
      !window.confirm(
        `Delete the worktree of ${target}? Terminals running in it will be ended.${loss}`,
      )
    ) {
      return;
    }
    remove.mutate({
      branch: target,
      basedir,
      deletehook: deletehook.trim() || undefined,
      force,
    });
  }

  return (
    <div className="h-full overflow-auto">
      <div className="mx-auto flex w-full max-w-4xl flex-col gap-6 p-6 text-slate-100">
        <header className="space-y-1">
          <h2 className="m-0 text-xl font-semibold">Worktrees</h2>
          <div className="text-sm text-slate-400">Cockpit: {cockpitId}</div>
        </header>

        <form className="grid gap-3 sm:grid-cols-2" onSubmit={onSubmit}>
          <label className={`${labelClass} sm:col-span-2`}>
            branch
            <input
              className={inputClass}
              value={branch}
              required
              onChange={(event) => setBranch(event.target.value)}
            />
          </label>
          <label className={labelClass}>
            command to run after creation
            <input
              className={inputClass}
              value={hook}
              onChange={(event) => setHook(event.target.value)}
            />
          </label>
          <label className={labelClass}>
            command to run before deletion
            <input
              className={inputClass}
              value={deletehook}
              onChange={(event) => setDeletehook(event.target.value)}
            />
          </label>
          <label className="flex items-center gap-2 text-sm text-slate-300">
            <input
              type="checkbox"
              checked={copyignored}
              onChange={(event) => setCopyignored(event.target.checked)}
            />
            copy ignored files
          </label>
          <button
            type="submit"
            disabled={busy}
            className="w-fit rounded border border-cyan-400 bg-cyan-400 px-3 py-1.5 text-sm font-semibold text-slate-900 disabled:opacity-50"
          >
            open worktree
          </button>
        </form>

        {error ? (
          <div
            role="alert"
            className="rounded-md border border-rose-900 bg-rose-950/60 px-3 py-2 text-sm text-rose-300"
          >
            {String(error)}
          </div>
        ) : null}

        <label className="flex items-center gap-2 text-sm text-slate-300">
          <input
            type="checkbox"
            checked={force}
            onChange={(event) => setForce(event.target.checked)}
          />
          discard uncommitted changes when deleting
        </label>

        {rows.length === 0 ? (
          <div className="text-sm text-slate-400">
            {isLoading ? "Loading worktrees..." : "No worktrees under .wt."}
          </div>
        ) : (
          <ul className="m-0 grid list-none gap-2 p-0">
            {rows.map((row) => (
              <li
                key={row.worktreeDir}
                className="flex flex-wrap items-center justify-between gap-3 rounded-md border border-slate-800 px-3 py-2"
              >
                <div className="min-w-0">
                  <div className="text-sm font-semibold">{row.branch}</div>
                  <div className="truncate text-xs text-slate-500">
                    {row.worktreeDir}
                  </div>
                </div>
                <div className="flex items-center gap-2">
                  <span className="text-xs text-slate-400">
                    {row.exists ? (row.opened ? "open" : "closed") : "missing"}
                  </span>
                  <Link
                    to="/agent-cockpit/$cockpit_id"
                    params={{ cockpit_id: cockpitId }}
                    search={{ cwd: row.worktreeDir }}
                    className={actionClass}
                  >
                    use for leader
                  </Link>
                  {row.opened ? (
                    <button
                      type="button"
                      disabled={busy}
                      className={actionClass}
                      onClick={() =>
                        close.mutate({ branch: row.branch, basedir })
                      }
                    >
                      close
                    </button>
                  ) : (
                    <button
                      type="button"
                      disabled={busy || !row.exists}
                      className={actionClass}
                      onClick={() =>
                        open.mutate({ branch: row.branch, basedir })
                      }
                    >
                      open
                    </button>
                  )}
                  <button
                    type="button"
                    disabled={busy}
                    className={`${actionClass} text-rose-300`}
                    onClick={() => onDelete(row.branch)}
                  >
                    delete
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}
