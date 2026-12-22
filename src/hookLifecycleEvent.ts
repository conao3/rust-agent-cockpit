import { createPayloadParser } from "./parse";

const hookLifecycleEventKinds = [
  "input_wait",
  "tool_running",
  "completed",
  "error",
] as const;

type HookLifecycleEventKind = (typeof hookLifecycleEventKinds)[number];

type HookLifecycleEvent = {
  taskId: string;
  member: string;
  hookEvent: HookLifecycleEventKind;
  currentState: "sent" | "ack" | "in_progress" | "done" | "failed";
  source: string;
  eventKey: string;
  updatedAtMs: number;
  messageId: string | null;
  rawHookEvent: string | null;
};

const { fail, asRecord, asString, asStringOrNull, asNumber } =
  createPayloadParser("hook lifecycle event invalid");

function asHookEventKind(value: unknown, path: string): HookLifecycleEventKind {
  const parsed = asString(value, path);
  if (
    parsed === "input_wait" ||
    parsed === "tool_running" ||
    parsed === "completed" ||
    parsed === "error"
  ) {
    return parsed;
  }
  return fail(`${path} must be valid hook event kind`);
}

function asLifecycleState(
  value: unknown,
  path: string,
): HookLifecycleEvent["currentState"] {
  const parsed = asString(value, path);
  if (
    parsed === "sent" ||
    parsed === "ack" ||
    parsed === "in_progress" ||
    parsed === "done" ||
    parsed === "failed"
  ) {
    return parsed;
  }
  return fail(`${path} must be valid lifecycle state`);
}

export function parseHookLifecycleEvent(payload: unknown): HookLifecycleEvent {
  const root = asRecord(payload, "root");
  return {
    taskId: asString(root.taskId, "root.taskId"),
    member: asString(root.member, "root.member"),
    hookEvent: asHookEventKind(root.hookEvent, "root.hookEvent"),
    currentState: asLifecycleState(root.currentState, "root.currentState"),
    source: asString(root.source, "root.source"),
    eventKey: asString(root.eventKey, "root.eventKey"),
    updatedAtMs: asNumber(root.updatedAtMs, "root.updatedAtMs"),
    messageId: asStringOrNull(root.messageId, "root.messageId"),
    rawHookEvent: asStringOrNull(root.rawHookEvent, "root.rawHookEvent"),
  };
}
