import { invoke } from "@tauri-apps/api/core";
import { createPayloadParser } from "./parse";

const nodeRoles = ["leader", "member"] as const;

export type CockpitNode = {
  id: string;
  label: string;
  role: (typeof nodeRoles)[number];
  position: { x: number; y: number };
  agentId: string | null;
  cwd: string | null;
  taskId: string | null;
  member: string | null;
};

export type CockpitEdge = {
  id: string;
  source: string;
  target: string;
};

export type CockpitDocument = {
  id: string;
  title: string;
  cwd: string;
  taskId: string | null;
  member: string | null;
  nodes: CockpitNode[];
  edges: CockpitEdge[];
};

/** A cockpit saved without a graph gets the default team. */
export type NewCockpitDocument = Omit<CockpitDocument, "nodes" | "edges">;

type CockpitGetRequest = {
  id: string;
};

type CockpitCreateRequest = {
  cockpit: NewCockpitDocument;
};

type CockpitSaveRequest = {
  cockpit: CockpitDocument;
};

type CockpitDeleteRequest = {
  id: string;
};

type CockpitDeleteResponse = {
  id: string;
  removed: boolean;
};

const {
  asRecord,
  asArray,
  asString,
  asStringOrNull,
  asBoolean,
  asNumber,
  asOneOf,
} = createPayloadParser("cockpit response invalid");

function parseNode(payload: unknown, path: string): CockpitNode {
  const record = asRecord(payload, path);
  const position = asRecord(record.position, `${path}.position`);
  return {
    id: asString(record.id, `${path}.id`),
    label: asString(record.label, `${path}.label`),
    role: asOneOf(record.role, nodeRoles, `${path}.role`),
    position: {
      x: asNumber(position.x, `${path}.position.x`),
      y: asNumber(position.y, `${path}.position.y`),
    },
    agentId: asStringOrNull(record.agentId, `${path}.agentId`),
    cwd: asStringOrNull(record.cwd, `${path}.cwd`),
    taskId: asStringOrNull(record.taskId, `${path}.taskId`),
    member: asStringOrNull(record.member, `${path}.member`),
  };
}

function parseEdge(payload: unknown, path: string): CockpitEdge {
  const record = asRecord(payload, path);
  return {
    id: asString(record.id, `${path}.id`),
    source: asString(record.source, `${path}.source`),
    target: asString(record.target, `${path}.target`),
  };
}

function parseCockpit(payload: unknown, path = "root"): CockpitDocument {
  const record = asRecord(payload, path);
  return {
    id: asString(record.id, `${path}.id`),
    title: asString(record.title, `${path}.title`),
    cwd: asString(record.cwd, `${path}.cwd`),
    taskId: asStringOrNull(record.taskId, `${path}.taskId`),
    member: asStringOrNull(record.member, `${path}.member`),
    nodes: asArray(record.nodes, `${path}.nodes`).map((node, index) =>
      parseNode(node, `${path}.nodes[${index}]`),
    ),
    edges: asArray(record.edges, `${path}.edges`).map((edge, index) =>
      parseEdge(edge, `${path}.edges[${index}]`),
    ),
  };
}

function parseCockpitList(payload: unknown): CockpitDocument[] {
  return asArray(payload, "root").map((entry, index) =>
    parseCockpit(entry, `root[${index}]`),
  );
}

function parseDelete(payload: unknown): CockpitDeleteResponse {
  const record = asRecord(payload, "root");
  return {
    id: asString(record.id, "root.id"),
    removed: asBoolean(record.removed, "root.removed"),
  };
}

export async function cockpitList(): Promise<CockpitDocument[]> {
  const payload = await invoke<unknown>("cockpit_list", { req: {} });
  return parseCockpitList(payload);
}

export async function cockpitGet(
  req: CockpitGetRequest,
): Promise<CockpitDocument> {
  const payload = await invoke<unknown>("cockpit_get", { req });
  return parseCockpit(payload);
}

export async function cockpitSave(
  req: CockpitSaveRequest,
): Promise<CockpitDocument> {
  const payload = await invoke<unknown>("cockpit_save", { req });
  return parseCockpit(payload);
}

export async function cockpitCreate(
  req: CockpitCreateRequest,
): Promise<CockpitDocument> {
  const payload = await invoke<unknown>("cockpit_create", { req });
  return parseCockpit(payload);
}

export async function cockpitDelete(
  req: CockpitDeleteRequest,
): Promise<CockpitDeleteResponse> {
  const payload = await invoke<unknown>("cockpit_delete", { req });
  return parseDelete(payload);
}
