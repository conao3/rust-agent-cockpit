import { invoke } from "@tauri-apps/api/core";
import { createPayloadParser } from "./parse";

type WorktreeCreateRequest = {
  branch: string;
  basedir: string;
  hook?: string;
  copyignored?: boolean;
};

type WorktreeOpenRequest = WorktreeCreateRequest & {
  deletehook?: string;
};

type WorktreeCloseRequest = {
  branch: string;
  basedir: string;
};

type WorktreeDeleteRequest = {
  branch: string;
  basedir: string;
  deletehook?: string;
  force?: boolean;
};

type WorktreeListRequest = {
  basedir: string;
};

type WorktreeLifecycleResponse = {
  branch: string;
  worktreeDir: string;
  title: string;
  created: boolean;
  exists: boolean;
  opened: boolean;
};

type WorktreeRemovalResponse = {
  branch: string;
  worktreeDir: string;
  title: string;
  removed: boolean;
};

export type WorktreeListItem = {
  branch: string;
  worktreeDir: string;
  title: string;
  opened: boolean;
  exists: boolean;
};

const { asRecord, asArray, asString, asBoolean } = createPayloadParser(
  "worktree response invalid",
);

function parseLifecycle(payload: unknown): WorktreeLifecycleResponse {
  const record = asRecord(payload, "root");
  return {
    branch: asString(record.branch, "root.branch"),
    worktreeDir: asString(record.worktreeDir, "root.worktreeDir"),
    title: asString(record.title, "root.title"),
    created: asBoolean(record.created, "root.created"),
    exists: asBoolean(record.exists, "root.exists"),
    opened: asBoolean(record.opened, "root.opened"),
  };
}

function parseRemoval(payload: unknown): WorktreeRemovalResponse {
  const record = asRecord(payload, "root");
  return {
    branch: asString(record.branch, "root.branch"),
    worktreeDir: asString(record.worktreeDir, "root.worktreeDir"),
    title: asString(record.title, "root.title"),
    removed: asBoolean(record.removed, "root.removed"),
  };
}

function parseList(payload: unknown): WorktreeListItem[] {
  return asArray(payload, "root").map((entry, index) => {
    const record = asRecord(entry, `root[${index}]`);
    return {
      branch: asString(record.branch, `root[${index}].branch`),
      worktreeDir: asString(record.worktreeDir, `root[${index}].worktreeDir`),
      title: asString(record.title, `root[${index}].title`),
      opened: asBoolean(record.opened, `root[${index}].opened`),
      exists: asBoolean(record.exists, `root[${index}].exists`),
    };
  });
}

export async function worktreeCreate(
  req: WorktreeCreateRequest,
): Promise<WorktreeLifecycleResponse> {
  const payload = await invoke<unknown>("worktree_create", { req });
  return parseLifecycle(payload);
}

export async function worktreeOpen(
  req: WorktreeOpenRequest,
): Promise<WorktreeLifecycleResponse> {
  const payload = await invoke<unknown>("worktree_open", { req });
  return parseLifecycle(payload);
}

export async function worktreeClose(
  req: WorktreeCloseRequest,
): Promise<WorktreeRemovalResponse> {
  const payload = await invoke<unknown>("worktree_close", { req });
  return parseRemoval(payload);
}

export async function worktreeDelete(
  req: WorktreeDeleteRequest,
): Promise<WorktreeRemovalResponse> {
  const payload = await invoke<unknown>("worktree_delete", { req });
  return parseRemoval(payload);
}

export async function worktreeList(
  req: WorktreeListRequest,
): Promise<WorktreeListItem[]> {
  const payload = await invoke<unknown>("worktree_list", { req });
  return parseList(payload);
}
