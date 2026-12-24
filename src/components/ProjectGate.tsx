import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { type FormEvent, type ReactNode, useState } from "react";
import { projectSelect, projectStatus } from "../projectApi";

const projectKey = ["projectStatus"] as const;

/** Shows the app once a project is open, and the project picker until then. */
export function ProjectGate({ children }: { children: ReactNode }) {
  const queryClient = useQueryClient();
  const [path, setPath] = useState("");
  const [picking, setPicking] = useState(false);
  const { data: status, error: statusError } = useQuery({
    queryKey: projectKey,
    queryFn: projectStatus,
  });
  const selection = useMutation({
    mutationFn: projectSelect,
    onSuccess: () => queryClient.invalidateQueries({ queryKey: projectKey }),
  });

  if (!status) {
    return (
      <div className="p-6 text-sm text-slate-400">
        {statusError ? (
          <div role="alert" className="text-rose-300">
            {String(statusError)}
          </div>
        ) : (
          "Loading project..."
        )}
      </div>
    );
  }

  function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    selection.mutate({ path: path.trim() });
  }

  const error = selection.error
    ? String(selection.error)
    : status.root
      ? null
      : status.error;
  const picker = (
    <form className="flex flex-wrap items-end gap-2" onSubmit={onSubmit}>
      <label className="grid min-w-64 flex-1 gap-1 text-xs text-slate-400">
        project path
        <input
          value={path}
          onChange={(event) => setPath(event.target.value)}
          placeholder="/home/me/project"
          required
          className="rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm text-slate-100"
        />
      </label>
      <button
        type="submit"
        disabled={selection.isPending}
        className="rounded border border-cyan-400 bg-cyan-400 px-3 py-2 text-sm font-semibold text-slate-900 disabled:opacity-50"
      >
        open project
      </button>
      {error ? (
        <div role="alert" className="w-full text-sm text-rose-300">
          {error}
        </div>
      ) : null}
      {selection.data?.restartRequired ? (
        <div role="status" className="w-full text-sm text-amber-300">
          Restart agent-cockpit to open {selection.data.root}.
        </div>
      ) : null}
    </form>
  );

  if (!status.root) {
    return (
      <div className="mx-auto grid h-full w-full max-w-2xl content-center gap-4 p-6">
        <h1 className="m-0 text-xl font-semibold text-slate-100">
          Open a project
        </h1>
        <div className="text-sm text-slate-400">
          Enter the absolute path of a Git repository. agent-cockpit keeps its
          state in the .agent-cockpit directory of the project.
        </div>
        {picker}
      </div>
    );
  }

  return (
    <div className="flex h-full w-full flex-col">
      <div className="border-b border-slate-800 bg-slate-950 px-3 py-1 text-xs text-slate-400">
        <div className="flex items-center justify-between gap-3">
          <span className="truncate">project: {status.root}</span>
          <button
            type="button"
            onClick={() => setPicking((current) => !current)}
            className="shrink-0 text-slate-300 hover:text-cyan-100"
          >
            {picking ? "close" : "change project"}
          </button>
        </div>
        {picking ? <div className="py-2">{picker}</div> : null}
      </div>
      <div className="min-h-0 flex-1">{children}</div>
    </div>
  );
}
