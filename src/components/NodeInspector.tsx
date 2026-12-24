import { type FormEvent, type ReactNode, useState } from "react";
import type { AgentNodeData } from "./AgentNode";

type NodeInspectorProps = {
  nodeId: string;
  data: AgentNodeData;
  agents: { id: string; name: string }[];
  onApply: (data: AgentNodeData) => void;
  onDelete: () => void;
};

const tokenPattern = "[A-Za-z0-9_\\-][A-Za-z0-9._\\-]*";
const inputClass =
  "w-full rounded border border-slate-700 bg-slate-950 px-2 py-1.5 text-sm text-slate-100";

function optional(value: string): string | null {
  return value.trim() || null;
}

function Field({ label, children }: { label: string; children: ReactNode }) {
  return (
    <label className="grid gap-1 text-xs text-slate-400">
      {label}
      {children}
    </label>
  );
}

export function NodeInspector({
  nodeId,
  data,
  agents,
  onApply,
  onDelete,
}: NodeInspectorProps) {
  const [label, setLabel] = useState(data.label);
  const [role, setRole] = useState(data.role);
  const [agentId, setAgentId] = useState(data.agentId ?? "");
  const [cwd, setCwd] = useState(data.cwd ?? "");
  const [taskId, setTaskId] = useState(data.taskId ?? "");
  const [member, setMember] = useState(data.member ?? "");
  const isUnknownAgent =
    agentId !== "" && !agents.some((agent) => agent.id === agentId);

  function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    onApply({
      ...data,
      label: label.trim(),
      role,
      agentId: optional(agentId),
      cwd: optional(cwd),
      taskId: optional(taskId),
      member: optional(member),
    });
  }

  return (
    <form className="grid gap-3" aria-label="node settings" onSubmit={onSubmit}>
      <div className="text-sm font-semibold text-slate-100">{nodeId}</div>
      <Field label="label">
        <input
          className={inputClass}
          value={label}
          required
          pattern=".*\S.*"
          onChange={(event) => setLabel(event.target.value)}
        />
      </Field>
      <Field label="role">
        <select
          className={inputClass}
          value={role}
          onChange={(event) =>
            setRole(event.target.value === "leader" ? "leader" : "member")
          }
        >
          <option value="leader">leader</option>
          <option value="member">member</option>
        </select>
      </Field>
      <Field label="agent">
        <select
          className={inputClass}
          value={agentId}
          onChange={(event) => setAgentId(event.target.value)}
        >
          <option value="">default shell</option>
          {isUnknownAgent ? (
            <option value={agentId}>{agentId} (not in settings)</option>
          ) : null}
          {agents.map((agent) => (
            <option key={agent.id} value={agent.id}>
              {agent.name || agent.id}
            </option>
          ))}
        </select>
      </Field>
      <Field label="working directory">
        <input
          className={inputClass}
          value={cwd}
          placeholder="same as cockpit"
          onChange={(event) => setCwd(event.target.value)}
        />
      </Field>
      <Field label="task id">
        <input
          className={inputClass}
          value={taskId}
          pattern={tokenPattern}
          placeholder="same as cockpit"
          onChange={(event) => setTaskId(event.target.value)}
        />
      </Field>
      <Field label="member">
        <input
          className={inputClass}
          value={member}
          pattern={tokenPattern}
          placeholder={nodeId}
          onChange={(event) => setMember(event.target.value)}
        />
      </Field>
      <div className="text-xs text-slate-500">
        Changes apply the next time the terminal starts.
      </div>
      <div className="flex justify-between gap-2">
        <button
          type="submit"
          className="rounded border border-cyan-400 bg-cyan-400 px-3 py-1 text-sm font-semibold text-slate-900"
        >
          apply
        </button>
        <button
          type="button"
          onClick={onDelete}
          className="rounded border border-rose-900 px-3 py-1 text-sm text-rose-300"
        >
          delete node
        </button>
      </div>
    </form>
  );
}
