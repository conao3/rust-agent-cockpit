import type { CockpitNode } from "./cockpitApi";

export type CockpitRouteSearch = {
  pty?: string;
  task_id?: string;
  taskId?: string;
  agent?: string;
  member?: string;
  cwd?: string;
};

export type LaunchContext = {
  nodeId: string;
  cwd?: string;
  taskId?: string;
  member?: string;
};

function firstNonEmpty(
  ...values: Array<string | undefined>
): string | undefined {
  return values.map((value) => value?.trim()).find(Boolean);
}

function normalizeName(value: string): string {
  return value.toLowerCase().replace(/[^a-z0-9]/g, "");
}

/** Assigns the launch options in the URL to the node they name, or to the leader. */
export function resolveLaunchContext(
  search: CockpitRouteSearch,
  nodes: CockpitNode[],
): LaunchContext | null {
  const cwd = firstNonEmpty(search.cwd);
  const taskId = firstNonEmpty(search.pty, search.task_id, search.taskId);
  const member = firstNonEmpty(search.agent, search.member);
  if (!cwd && !taskId && !member) {
    return null;
  }
  const wanted = member ? normalizeName(member) : null;
  const target =
    (wanted
      ? nodes.find((node) =>
          [node.member, node.id, node.label].some(
            (name) => name !== null && normalizeName(name) === wanted,
          ),
        )
      : undefined) ??
    nodes.find((node) => node.role === "leader") ??
    nodes[0];
  return target ? { nodeId: target.id, cwd, taskId, member } : null;
}
