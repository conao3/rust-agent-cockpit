import { MarkerType, type Edge, type Node } from "reactflow";
import type { AgentNodeData } from "./components/AgentNode";
import type { CockpitDocument, CockpitEdge, CockpitNode } from "./cockpitApi";

export type AgentFlowNode = Node<AgentNodeData>;

export function toFlowNode({
  id,
  position,
  ...data
}: CockpitNode): AgentFlowNode {
  return { id, type: "agent", position, data: { ...data, expanded: false } };
}

export function toFlowEdge(edge: CockpitEdge): Edge {
  return {
    ...edge,
    type: "smoothstep",
    markerEnd: { type: MarkerType.ArrowClosed },
    style: { stroke: "#22d3ee" },
  };
}

export function createEdge(source: string, target: string): CockpitEdge {
  return { id: `${source}--${target}`, source, target };
}

export function canConnect(
  edges: Pick<Edge, "source" | "target">[],
  source: string | null,
  target: string | null,
): boolean {
  return (
    source !== null &&
    target !== null &&
    source !== target &&
    !edges.some((edge) => edge.source === source && edge.target === target)
  );
}

export function createNode(existing: AgentFlowNode[]): AgentFlowNode {
  const used = new Set(existing.map((node) => node.id));
  let index = existing.length + 1;
  while (used.has(`agent-${index}`)) {
    index += 1;
  }
  const bottom = Math.max(0, ...existing.map((node) => node.position.y));
  return toFlowNode({
    id: `agent-${index}`,
    label: `Agent ${index}`,
    role: "member",
    position: { x: 300, y: existing.length === 0 ? 40 : bottom + 180 },
    agentId: null,
    cwd: null,
    taskId: null,
    member: null,
  });
}

export function toCockpitDocument(
  base: CockpitDocument,
  nodes: AgentFlowNode[],
  edges: Edge[],
): CockpitDocument {
  return {
    ...base,
    nodes: nodes.map(({ id, position, data }) => ({
      id,
      label: data.label,
      role: data.role,
      position: { x: position.x, y: position.y },
      agentId: data.agentId,
      cwd: data.cwd,
      taskId: data.taskId,
      member: data.member,
    })),
    edges: edges.map(({ id, source, target }) => ({ id, source, target })),
  };
}
