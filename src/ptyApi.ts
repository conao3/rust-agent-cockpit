import { invoke } from "@tauri-apps/api/core";
import { createPayloadParser } from "./parse";

export type PtyCreateRequest = {
  cockpitId: string;
  nodeId: string;
  cols: number;
  rows: number;
  cwd?: string;
  taskId?: string;
  member?: string;
};

type PtyCreateResponse = {
  id: string;
  scrollback: string;
  seq: number;
};

export type PtyOutput = {
  id: string;
  seq: number;
  data: string;
};

export type PtyWriteRequest = {
  id: string;
  data: string;
};

export type PtyResizeRequest = {
  id: string;
  cols: number;
  rows: number;
};

export type PtyCloseRequest = {
  id: string;
};

const { asRecord, asString, asNumber } = createPayloadParser(
  "pty payload invalid",
);

export function parsePtyOutput(payload: unknown): PtyOutput {
  const record = asRecord(payload, "root");
  return {
    id: asString(record.id, "root.id"),
    seq: asNumber(record.seq, "root.seq"),
    data: asString(record.data, "root.data"),
  };
}

export async function ptyCreate(
  req: PtyCreateRequest,
): Promise<PtyCreateResponse> {
  const record = asRecord(await invoke<unknown>("pty_create", { req }), "root");
  return {
    id: asString(record.id, "root.id"),
    scrollback: asString(record.scrollback, "root.scrollback"),
    seq: asNumber(record.seq, "root.seq"),
  };
}

export function ptyWrite(req: PtyWriteRequest): Promise<void> {
  return invoke<void>("pty_write", { req });
}

export function ptyResize(req: PtyResizeRequest): Promise<void> {
  return invoke<void>("pty_resize", { req });
}

export function ptyClose(req: PtyCloseRequest): Promise<void> {
  return invoke<void>("pty_close", { req });
}
