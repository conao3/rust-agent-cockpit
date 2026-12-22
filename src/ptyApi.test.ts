import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ptyClose, ptyCreate, ptyResize, ptyWrite } from "./ptyApi";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const invokeMock = vi.mocked(invoke);

beforeEach(() => {
  invokeMock.mockReset();
});

describe("ptyApi", () => {
  it("invokes pty_create with camelCase taskId in req wrapper", async () => {
    invokeMock.mockResolvedValueOnce({ id: "pty-42" });

    const response = await ptyCreate({
      cols: 120,
      rows: 36,
      cwd: "/tmp/worktree",
      taskId: "CON-101",
      member: "MemberA",
    });

    expect(invokeMock).toHaveBeenCalledWith("pty_create", {
      req: {
        cols: 120,
        rows: 36,
        cwd: "/tmp/worktree",
        taskId: "CON-101",
        member: "MemberA",
      },
    });
    const sentReq = (
      invokeMock.mock.calls[0]?.[1] as { req: Record<string, unknown> }
    ).req;
    expect(sentReq).not.toHaveProperty("task_id");
    expect(response).toEqual({ id: "pty-42" });
  });

  it("invokes pty_write, pty_resize, and pty_close with req wrapper", async () => {
    invokeMock.mockResolvedValue(undefined);

    await ptyWrite({ id: "pty-42", data: "ls\n" });
    await ptyResize({ id: "pty-42", cols: 100, rows: 30 });
    await ptyClose({ id: "pty-42" });

    expect(invokeMock).toHaveBeenNthCalledWith(1, "pty_write", {
      req: { id: "pty-42", data: "ls\n" },
    });
    expect(invokeMock).toHaveBeenNthCalledWith(2, "pty_resize", {
      req: { id: "pty-42", cols: 100, rows: 30 },
    });
    expect(invokeMock).toHaveBeenNthCalledWith(3, "pty_close", {
      req: { id: "pty-42" },
    });
  });
});
