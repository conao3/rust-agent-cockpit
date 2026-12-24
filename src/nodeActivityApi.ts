import { invoke } from "@tauri-apps/api/core";
import { createPayloadParser } from "./parse";

const nodeActivityStates = [
  "input_wait",
  "running",
  "error",
  "exited",
] as const;

export type NodeActivityState = (typeof nodeActivityStates)[number];

export type NodeActivity = {
  cockpitId: string;
  nodeId: string;
  ptyId: string;
  state: NodeActivityState;
  ended: boolean;
  exitCode: number | null;
  updatedAtMs: number;
};

type NodeActivityListRequest = {
  cockpitId: string;
};

const { asRecord, asArray, asString, asBoolean, asNumber, asOneOf } =
  createPayloadParser("node activity invalid");

export function parseNodeActivity(
  payload: unknown,
  path = "root",
): NodeActivity {
  const record = asRecord(payload, path);
  return {
    cockpitId: asString(record.cockpitId, `${path}.cockpitId`),
    nodeId: asString(record.nodeId, `${path}.nodeId`),
    ptyId: asString(record.ptyId, `${path}.ptyId`),
    state: asOneOf(record.state, nodeActivityStates, `${path}.state`),
    ended: asBoolean(record.ended, `${path}.ended`),
    exitCode:
      record.exitCode === null
        ? null
        : asNumber(record.exitCode, `${path}.exitCode`),
    updatedAtMs: asNumber(record.updatedAtMs, `${path}.updatedAtMs`),
  };
}

export async function nodeActivityList(
  req: NodeActivityListRequest,
): Promise<NodeActivity[]> {
  const payload = await invoke<unknown>("node_activity_list", { req });
  return asArray(payload, "root").map((entry, index) =>
    parseNodeActivity(entry, `root[${index}]`),
  );
}

/** Adds updates to a list, keeping the latest activity of each node. */
export function mergeNodeActivities(
  current: NodeActivity[],
  updates: NodeActivity[],
): NodeActivity[] {
  const byNode = new Map(current.map((entry) => [entry.nodeId, entry]));
  for (const update of updates) {
    const known = byNode.get(update.nodeId);
    if (!known || known.updatedAtMs <= update.updatedAtMs) {
      byNode.set(update.nodeId, update);
    }
  }
  return [...byNode.values()];
}
