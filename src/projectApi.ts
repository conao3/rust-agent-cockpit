import { invoke } from "@tauri-apps/api/core";
import { createPayloadParser } from "./parse";

type ProjectStatus = {
  root: string | null;
  error: string | null;
};

type ProjectSelectRequest = {
  path: string;
};

type ProjectSelectResponse = {
  root: string;
  restartRequired: boolean;
};

const { asRecord, asString, asStringOrNull, asBoolean } = createPayloadParser(
  "project response invalid",
);

export async function projectStatus(): Promise<ProjectStatus> {
  const record = asRecord(
    await invoke<unknown>("project_status", { req: {} }),
    "root",
  );
  return {
    root: asStringOrNull(record.root, "root.root"),
    error: asStringOrNull(record.error, "root.error"),
  };
}

export async function projectSelect(
  req: ProjectSelectRequest,
): Promise<ProjectSelectResponse> {
  const record = asRecord(
    await invoke<unknown>("project_select", { req }),
    "root",
  );
  return {
    root: asString(record.root, "root.root"),
    restartRequired: asBoolean(record.restartRequired, "root.restartRequired"),
  };
}
