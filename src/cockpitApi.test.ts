import { invoke } from "@tauri-apps/api/core";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  cockpitCreate,
  cockpitDelete,
  cockpitGet,
  cockpitList,
  cockpitSave,
  type CockpitDocument,
} from "./cockpitApi";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const invokeMock = vi.mocked(invoke);

const cockpit = {
  id: "con-103-main",
  title: "CON-103 cockpit",
  cwd: "/tmp/repo/.wt/con-103",
  taskId: "CON-103",
  member: "MemberA",
  nodes: [
    {
      id: "leader",
      label: "Leader",
      role: "leader",
      position: { x: 1, y: 2 },
      agentId: "claude",
      cwd: null,
      taskId: null,
      member: "Leader",
    },
    {
      id: "member-a",
      label: "Member A",
      role: "member",
      position: { x: 3, y: 4 },
      agentId: null,
      cwd: ".wt/a",
      taskId: "CON-1",
      member: null,
    },
  ],
  edges: [{ id: "leader--member-a", source: "leader", target: "member-a" }],
} satisfies CockpitDocument;

afterEach(() => {
  invokeMock.mockReset();
});

describe("cockpitApi", () => {
  it("invokes cockpit_list with req wrapper", async () => {
    const payload = [cockpit];
    invokeMock.mockResolvedValueOnce(payload);

    const result = await cockpitList();

    expect(invokeMock).toHaveBeenCalledWith("cockpit_list", { req: {} });
    expect(result).toEqual(payload);
  });

  it("invokes cockpit_create with req wrapper", async () => {
    invokeMock.mockResolvedValueOnce(cockpit);

    const result = await cockpitCreate({ cockpit });

    expect(invokeMock).toHaveBeenCalledWith("cockpit_create", {
      req: { cockpit },
    });
    expect(result).toEqual(cockpit);
  });

  it("invokes cockpit_get and cockpit_save with the full graph", async () => {
    invokeMock.mockResolvedValue(cockpit);

    expect(await cockpitGet({ id: cockpit.id })).toEqual(cockpit);
    expect(invokeMock).toHaveBeenLastCalledWith("cockpit_get", {
      req: { id: cockpit.id },
    });
    expect(await cockpitSave({ cockpit })).toEqual(cockpit);
    expect(invokeMock).toHaveBeenLastCalledWith("cockpit_save", {
      req: { cockpit },
    });
  });

  it("rejects a node with an unknown role", async () => {
    invokeMock.mockResolvedValueOnce({
      ...cockpit,
      nodes: [{ ...cockpit.nodes[0], role: "observer" }],
    });

    await expect(cockpitGet({ id: cockpit.id })).rejects.toThrow(
      "cockpit response invalid: root.nodes[0].role must be one of leader, member",
    );
  });

  it("invokes cockpit_delete with req wrapper", async () => {
    invokeMock.mockResolvedValueOnce({ id: "con-103-main", removed: true });

    const result = await cockpitDelete({ id: "con-103-main" });

    expect(invokeMock).toHaveBeenCalledWith("cockpit_delete", {
      req: { id: "con-103-main" },
    });
    expect(result.removed).toBe(true);
  });

  it("rejects malformed cockpit_list response", async () => {
    invokeMock.mockResolvedValueOnce([
      {
        id: "con-103-main",
        title: "CON-103 cockpit",
        cwd: "/tmp/repo/.wt/con-103",
        taskId: "CON-103",
        member: 1,
      },
    ]);

    await expect(cockpitList()).rejects.toThrow(
      "cockpit response invalid: root[0].member must be string",
    );
  });

  it("rejects malformed cockpit_delete response", async () => {
    invokeMock.mockResolvedValueOnce({ id: "con-103-main", removed: "yes" });

    await expect(cockpitDelete({ id: "con-103-main" })).rejects.toThrow(
      "cockpit response invalid: root.removed must be boolean",
    );
  });
});
