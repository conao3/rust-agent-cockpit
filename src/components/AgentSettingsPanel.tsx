import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  agentSettingsGet,
  agentSettingsSave,
  type AgentSettings,
  type AgentSettingsDocument,
} from "../agentSettingsApi";

type EditableAgentRow = {
  rowKey: string;
  id: string;
  name: string;
  command: string;
  systemPrompt: string | null;
  toolRestrictionsRaw: string;
};

type EditableAgentField =
  "id" | "name" | "command" | "systemPrompt" | "toolRestrictionsRaw";

const emptyDocument: AgentSettingsDocument = {
  version: 1,
  agents: [],
};

function parseToolRestrictions(raw: string): string[] {
  return raw
    .split(/[\n,]/)
    .map((tool) => tool.trim())
    .filter((tool) => tool.length > 0);
}

function toNormalizedDocument(
  version: number,
  rows: EditableAgentRow[],
): AgentSettingsDocument {
  return {
    version: Number.isFinite(version) && version > 0 ? Math.floor(version) : 1,
    agents: rows.map((row) => ({
      id: row.id.trim(),
      name: row.name.trim(),
      command: row.command.trim(),
      systemPrompt: row.systemPrompt?.trim() ? row.systemPrompt.trim() : null,
      toolRestrictions: parseToolRestrictions(row.toolRestrictionsRaw),
    })),
  };
}

function cloneDocument(doc: AgentSettingsDocument): AgentSettingsDocument {
  return {
    version: doc.version,
    agents: doc.agents.map((agent) => ({
      ...agent,
      toolRestrictions: [...agent.toolRestrictions],
    })),
  };
}

function nextAgentId(existing: Array<Pick<AgentSettings, "id">>): string {
  const used = new Set(existing.map((agent) => agent.id));
  let index = existing.length + 1;
  while (used.has(`agent-${index}`)) {
    index += 1;
  }
  return `agent-${index}`;
}

type AgentSettingsPanelProps = {
  cockpitId: string;
};

export function AgentSettingsPanel({ cockpitId }: AgentSettingsPanelProps) {
  const queryClient = useQueryClient();
  const rowSeqRef = useRef(0);
  const loadedCockpitIdRef = useRef<string>(cockpitId);
  const [version, setVersion] = useState<number>(emptyDocument.version);
  const [rows, setRows] = useState<EditableAgentRow[]>([]);
  const [baseline, setBaseline] =
    useState<AgentSettingsDocument>(emptyDocument);
  const [hasUnsavedEdits, setHasUnsavedEdits] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);

  function allocateRowKey(): string {
    rowSeqRef.current += 1;
    return `agent-row-${rowSeqRef.current}`;
  }

  function hydrateFromDocument(doc: AgentSettingsDocument) {
    const snapshot = cloneDocument(doc);
    setVersion(snapshot.version);
    setRows(
      snapshot.agents.map((agent) => ({
        rowKey: allocateRowKey(),
        id: agent.id,
        name: agent.name,
        command: agent.command,
        systemPrompt: agent.systemPrompt,
        toolRestrictionsRaw: agent.toolRestrictions.join("\n"),
      })),
    );
    setBaseline(snapshot);
    setHasUnsavedEdits(false);
  }

  const {
    data: fetched,
    isLoading: loading,
    error: queryError,
    refetch,
  } = useQuery({
    queryKey: ["agentSettings", cockpitId] as const,
    queryFn: () => agentSettingsGet({ cockpitId }),
  });

  useEffect(() => {
    if (!fetched) {
      return;
    }
    const cockpitChanged = loadedCockpitIdRef.current !== cockpitId;
    if (!cockpitChanged && hasUnsavedEdits) {
      return;
    }
    loadedCockpitIdRef.current = cockpitId;
    hydrateFromDocument(fetched);
  }, [cockpitId, fetched, hasUnsavedEdits]);

  const normalizedDraft = useMemo(
    () => toNormalizedDocument(version, rows),
    [version, rows],
  );

  const dirty = useMemo(
    () =>
      hasUnsavedEdits ||
      JSON.stringify(normalizedDraft) !== JSON.stringify(baseline),
    [hasUnsavedEdits, normalizedDraft, baseline],
  );

  const saveMutation = useMutation({
    mutationFn: () =>
      agentSettingsSave({ cockpitId, settings: normalizedDraft }),
    onSuccess: (saved) => {
      hydrateFromDocument(saved);
      setNotice("settings saved");
      queryClient.setQueryData(
        ["agentSettings", cockpitId] as const,
        cloneDocument(saved),
      );
    },
  });

  const error = queryError
    ? String(queryError)
    : saveMutation.error
      ? String(saveMutation.error)
      : null;
  const saving = saveMutation.isPending;

  function updateRow<K extends EditableAgentField>(
    rowKey: string,
    key: K,
    value: EditableAgentRow[K],
  ) {
    setRows((current) =>
      current.map((row) =>
        row.rowKey === rowKey ? { ...row, [key]: value } : row,
      ),
    );
    setHasUnsavedEdits(true);
    setNotice(null);
  }

  function addAgent() {
    setRows((current) => [
      ...current,
      {
        rowKey: allocateRowKey(),
        id: nextAgentId(current),
        name: "",
        command: "codex",
        systemPrompt: null,
        toolRestrictionsRaw: "",
      },
    ]);
    setHasUnsavedEdits(true);
    setNotice(null);
  }

  function removeAgent(rowKey: string) {
    setRows((current) => current.filter((row) => row.rowKey !== rowKey));
    setHasUnsavedEdits(true);
    setNotice(null);
  }

  function handleReload() {
    setHasUnsavedEdits(false);
    setNotice(null);
    void refetch().then((res) => {
      if (res.data) {
        hydrateFromDocument(res.data);
      }
    });
  }

  return (
    <div className="mx-auto flex w-full max-w-5xl flex-col gap-4">
      <section className="rounded-xl border border-slate-800 bg-slate-900/80 p-4 sm:p-5">
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <h2 className="m-0 text-xl font-semibold tracking-[0.02em] text-slate-100">
              Agent Settings
            </h2>
            <div className="m-0 text-sm text-slate-400">
              Edit the agents that nodes of this cockpit can run. Saved to
              .agent-cockpit/cockpits/{cockpitId}/agent-settings.toml.
            </div>
          </div>
          <div className="flex flex-wrap gap-2">
            <button
              type="button"
              onClick={handleReload}
              disabled={loading || saving}
              className="rounded-md border border-slate-600 px-3 py-1.5 text-sm text-slate-200 disabled:opacity-50"
            >
              reload
            </button>
            <button
              type="button"
              onClick={() => saveMutation.mutate()}
              disabled={loading || saving || !dirty}
              className="rounded-md border border-cyan-400 bg-cyan-400 px-3 py-1.5 text-sm font-semibold text-slate-900 disabled:opacity-50"
            >
              {saving ? "saving..." : "save"}
            </button>
          </div>
        </div>

        <div className="mt-4 flex flex-wrap items-center gap-3 text-xs uppercase tracking-[0.09em]">
          <label className="flex items-center gap-2 text-slate-400">
            version
            <input
              type="number"
              min={1}
              aria-label="settings version"
              value={version}
              onChange={(event) => {
                const next = Number.parseInt(event.target.value, 10);
                setVersion(Number.isNaN(next) ? 1 : Math.max(1, next));
                setHasUnsavedEdits(true);
                setNotice(null);
              }}
              className="w-20 rounded border border-slate-700 bg-slate-950 px-2 py-1 text-sm text-slate-100"
            />
          </label>
          <span className="text-slate-500">agents: {rows.length}</span>
          {dirty ? (
            <span className="text-amber-300">unsaved changes</span>
          ) : (
            <span className="text-emerald-300">saved</span>
          )}
        </div>

        {error ? (
          <div
            role="alert"
            className="mt-3 rounded-md border border-rose-900 bg-rose-950/60 px-3 py-2 text-sm text-rose-300"
          >
            {error}
          </div>
        ) : null}
        {notice ? (
          <div className="mt-3 rounded-md border border-emerald-900 bg-emerald-950/40 px-3 py-2 text-sm text-emerald-300">
            {notice}
          </div>
        ) : null}
      </section>

      <section className="space-y-3">
        {rows.map((row, index) => (
          <article
            key={row.rowKey}
            className="rounded-xl border border-slate-800 bg-slate-900/70 p-4"
          >
            <div className="mb-3 flex items-center justify-between gap-2">
              <h3 className="m-0 text-sm font-semibold uppercase tracking-[0.08em] text-slate-300">
                agent {index + 1}
              </h3>
              <button
                type="button"
                onClick={() => removeAgent(row.rowKey)}
                className="rounded border border-rose-900 px-2 py-1 text-xs uppercase tracking-[0.08em] text-rose-300"
              >
                remove
              </button>
            </div>
            <div className="grid gap-3 sm:grid-cols-2">
              <label className="space-y-1 text-xs uppercase tracking-[0.08em] text-slate-400">
                id
                <input
                  aria-label={`agent ${index + 1} id`}
                  value={row.id}
                  onChange={(event) =>
                    updateRow(row.rowKey, "id", event.target.value)
                  }
                  className="w-full rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm normal-case tracking-normal text-slate-100"
                />
              </label>
              <label className="space-y-1 text-xs uppercase tracking-[0.08em] text-slate-400">
                name
                <input
                  aria-label={`agent ${index + 1} name`}
                  value={row.name}
                  onChange={(event) =>
                    updateRow(row.rowKey, "name", event.target.value)
                  }
                  className="w-full rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm normal-case tracking-normal text-slate-100"
                />
              </label>
              <label className="space-y-1 text-xs uppercase tracking-[0.08em] text-slate-400 sm:col-span-2">
                command
                <input
                  aria-label={`agent ${index + 1} command`}
                  value={row.command}
                  onChange={(event) =>
                    updateRow(row.rowKey, "command", event.target.value)
                  }
                  className="w-full rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm normal-case tracking-normal text-slate-100"
                />
              </label>
              <label className="space-y-1 text-xs uppercase tracking-[0.08em] text-slate-400 sm:col-span-2">
                system prompt
                <textarea
                  aria-label={`agent ${index + 1} system prompt`}
                  value={row.systemPrompt ?? ""}
                  onChange={(event) =>
                    updateRow(
                      row.rowKey,
                      "systemPrompt",
                      event.target.value || null,
                    )
                  }
                  rows={3}
                  className="w-full resize-y rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm normal-case tracking-normal text-slate-100"
                />
              </label>
              <label className="space-y-1 text-xs uppercase tracking-[0.08em] text-slate-400 sm:col-span-2">
                tool restrictions (comma or newline separated)
                <textarea
                  aria-label={`agent ${index + 1} tool restrictions`}
                  value={row.toolRestrictionsRaw}
                  onChange={(event) =>
                    updateRow(
                      row.rowKey,
                      "toolRestrictionsRaw",
                      event.target.value,
                    )
                  }
                  rows={3}
                  className="w-full resize-y rounded border border-slate-700 bg-slate-950 px-3 py-2 text-sm normal-case tracking-normal text-slate-100"
                />
              </label>
            </div>
          </article>
        ))}

        <button
          type="button"
          onClick={addAgent}
          className="w-full rounded-xl border border-dashed border-slate-600 px-4 py-3 text-sm font-semibold uppercase tracking-[0.1em] text-slate-300"
        >
          add agent
        </button>
      </section>
    </div>
  );
}
