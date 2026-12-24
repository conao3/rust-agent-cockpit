import { invoke } from "@tauri-apps/api/core";
import { createPayloadParser } from "./parse";

const messageStatuses = [
  "pending",
  "delivering",
  "delivered",
  "rejected",
  "failed",
  "cancelled",
] as const;

export type CockpitMessage = {
  id: string;
  from: string;
  to: string;
  body: string;
  status: (typeof messageStatuses)[number];
  reason: string | null;
  createdAtMs: number;
  updatedAtMs: number;
};

type MessageSendRequest = {
  cockpitId: string;
  from: string;
  to: string;
  body: string;
};

type MessageListRequest = {
  cockpitId: string;
};

type MessageActionRequest = {
  cockpitId: string;
  messageId: string;
};

const { asRecord, asArray, asString, asStringOrNull, asNumber, asOneOf } =
  createPayloadParser("cockpit message invalid");

function parseMessage(payload: unknown, path = "root"): CockpitMessage {
  const record = asRecord(payload, path);
  return {
    id: asString(record.id, `${path}.id`),
    from: asString(record.from, `${path}.from`),
    to: asString(record.to, `${path}.to`),
    body: asString(record.body, `${path}.body`),
    status: asOneOf(record.status, messageStatuses, `${path}.status`),
    reason: asStringOrNull(record.reason, `${path}.reason`),
    createdAtMs: asNumber(record.createdAtMs, `${path}.createdAtMs`),
    updatedAtMs: asNumber(record.updatedAtMs, `${path}.updatedAtMs`),
  };
}

export async function messageSend(
  req: MessageSendRequest,
): Promise<CockpitMessage> {
  const payload = await invoke<unknown>("cockpit_message_send", { req });
  return parseMessage(payload);
}

export async function messageList(
  req: MessageListRequest,
): Promise<CockpitMessage[]> {
  const payload = await invoke<unknown>("cockpit_message_list", { req });
  return asArray(payload, "root").map((entry, index) =>
    parseMessage(entry, `root[${index}]`),
  );
}

export async function messageDeliver(
  req: MessageActionRequest,
): Promise<CockpitMessage> {
  const payload = await invoke<unknown>("cockpit_message_deliver", { req });
  return parseMessage(payload);
}

export async function messageCancel(
  req: MessageActionRequest,
): Promise<CockpitMessage> {
  const payload = await invoke<unknown>("cockpit_message_cancel", { req });
  return parseMessage(payload);
}
