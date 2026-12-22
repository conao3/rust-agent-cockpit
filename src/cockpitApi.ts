import { invoke } from "@tauri-apps/api/core";
import { createPayloadParser } from "./parse";

export type CockpitDocument = {
  id: string;
  title: string;
  cwd: string;
  taskId: string | null;
  member: string | null;
};

type CockpitCreateRequest = {
  cockpit: CockpitDocument;
};

type CockpitDeleteRequest = {
  id: string;
};

type CockpitDeleteResponse = {
  id: string;
  removed: boolean;
};

const { asRecord, asArray, asString, asStringOrNull, asBoolean } =
  createPayloadParser("cockpit response invalid");

function parseCockpit(payload: unknown, path = "root"): CockpitDocument {
  const record = asRecord(payload, path);
  return {
    id: asString(record.id, `${path}.id`),
    title: asString(record.title, `${path}.title`),
    cwd: asString(record.cwd, `${path}.cwd`),
    taskId: asStringOrNull(record.taskId, `${path}.taskId`),
    member: asStringOrNull(record.member, `${path}.member`),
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
