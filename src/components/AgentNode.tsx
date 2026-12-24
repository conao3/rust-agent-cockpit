import { useState } from "react";
import { Handle, Position, type NodeProps, useReactFlow } from "reactflow";
import type { CockpitNode } from "../cockpitApi";
import { useCockpitSession } from "../cockpitSession";
import { usePtyMutations } from "../hooks/usePtyMutations";
import type { NodeActivityState } from "../nodeActivityApi";
import { EmbeddedTerminal } from "./EmbeddedTerminal";

export type AgentNodeData = Omit<CockpitNode, "id" | "position"> & {
  expanded: boolean;
};

const activityStyles = {
  input_wait: {
    label: "waiting for input",
    border: "border-amber-400",
    dot: "bg-amber-400",
  },
  running: {
    label: "running",
    border: "border-emerald-400",
    dot: "bg-emerald-400",
  },
  error: { label: "error", border: "border-red-500", dot: "bg-red-500" },
  exited: {
    label: "process exited",
    border: "border-violet-400",
    dot: "bg-violet-400",
  },
} as const satisfies Record<
  NodeActivityState,
  { label: string; border: string; dot: string }
>;

const notStartedStyle = {
  label: "not started",
  border: "border-slate-600",
  dot: "bg-slate-500",
} as const;

const nodeButtonClass =
  "nodrag rounded border border-slate-600 px-2 py-0.5 text-[10px] text-slate-200 hover:border-cyan-300 hover:text-cyan-100";

export function AgentNode({
  id,
  data,
  selected,
  isConnectable,
}: NodeProps<AgentNodeData>) {
  const { setNodes } = useReactFlow<AgentNodeData>();
  const { activities, launch } = useCockpitSession();
  const { closePty } = usePtyMutations();
  const [opened, setOpened] = useState(data.expanded);
  const [generation, setGeneration] = useState(0);
  const [terminateError, setTerminateError] = useState<string | null>(null);

  const activity = activities.find((entry) => entry.nodeId === id);
  const style = activity ? activityStyles[activity.state] : notStartedStyle;
  const override = launch?.nodeId === id ? launch : null;

  function toggle() {
    setOpened(true);
    setNodes((nodes) =>
      nodes.map((node) =>
        node.id === id
          ? {
              ...node,
              dragHandle: node.data.expanded ? undefined : ".agent-drag-handle",
              data: { ...node.data, expanded: !node.data.expanded },
            }
          : node,
      ),
    );
  }

  function terminate(ptyId: string) {
    setTerminateError(null);
    closePty({ id: ptyId }).catch((error) => {
      setTerminateError(String(error));
    });
  }

  return (
    <div
      data-testid={`agent-node-${id}`}
      className={`flex flex-col overflow-hidden rounded-lg border-2 ${style.border} bg-slate-950 shadow-lg ${selected ? "ring-2 ring-cyan-300/60" : ""}`}
    >
      <Handle
        type="target"
        position={Position.Top}
        isConnectable={isConnectable}
        className="!bg-slate-500"
      />
      <div className="agent-drag-handle flex cursor-grab items-center justify-between gap-4 px-3 py-2">
        <div className="flex items-center gap-2">
          <div className={`h-2 w-2 rounded-full ${style.dot}`} />
          <div>
            <div className="text-sm font-semibold text-slate-100">
              {data.label}
            </div>
            <div className="text-[11px] text-slate-400">
              {data.role} / {data.agentId ?? "shell"} / {style.label}
            </div>
          </div>
        </div>
        <div className="flex gap-1">
          {opened && activity?.ended ? (
            <button
              type="button"
              className={nodeButtonClass}
              onClick={() => setGeneration((current) => current + 1)}
            >
              restart
            </button>
          ) : null}
          {activity && !activity.ended ? (
            <button
              type="button"
              className={nodeButtonClass}
              onClick={() => terminate(activity.ptyId)}
            >
              terminate
            </button>
          ) : null}
          <button
            type="button"
            className={nodeButtonClass}
            aria-expanded={data.expanded}
            onClick={toggle}
          >
            {data.expanded ? "collapse" : "terminal"}
          </button>
        </div>
      </div>
      {terminateError ? (
        <div role="alert" className="px-3 pb-2 text-xs text-rose-300">
          {terminateError}
        </div>
      ) : null}
      {opened ? (
        <div className={data.expanded ? "bg-[#0a0a0a]" : "hidden"}>
          <EmbeddedTerminal
            key={generation}
            nodeId={id}
            cwd={override?.cwd}
            taskId={override?.taskId}
            member={override?.member}
          />
        </div>
      ) : null}
      <Handle
        type="source"
        position={Position.Bottom}
        isConnectable={isConnectable}
        className="!bg-slate-500"
      />
    </div>
  );
}
