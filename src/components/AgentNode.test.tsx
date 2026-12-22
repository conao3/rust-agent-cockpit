import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AgentNode, type AgentNodeData } from "./AgentNode";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
  unlisten: vi.fn(),
  write: vi.fn(),
  writeln: vi.fn(),
  dispose: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("reactflow", () => ({
  Handle: () => null,
  Position: { Top: "top", Bottom: "bottom" },
  useReactFlow: () => ({ setNodes: vi.fn() }),
}));
vi.mock("@xterm/addon-fit", () => ({
  FitAddon: class {
    fit() {}
  },
}));
vi.mock("xterm", () => ({
  Terminal: class {
    cols = 80;
    rows = 24;
    write = mocks.write;
    writeln = mocks.writeln;
    dispose = mocks.dispose;
    loadAddon() {}
    open() {}
    focus() {}
    onData() {
      return { dispose: vi.fn() };
    }
  },
}));

function openNode(overrides: Partial<AgentNodeData> = {}) {
  const data = {
    label: "Fixture agent",
    role: "member",
    status: "idle",
    expanded: true,
    ...overrides,
  } satisfies AgentNodeData;

  return render(
    <QueryClientProvider client={new QueryClient()}>
      <AgentNode
        id="fixture"
        data={data}
        type="agent"
        selected={false}
        isConnectable
        zIndex={1}
        xPos={0}
        yPos={0}
        dragging={false}
      />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.resetAllMocks();
  mocks.listen.mockResolvedValue(mocks.unlisten);
  mocks.invoke.mockResolvedValue(undefined);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("agent terminal", () => {
  it("subscribes before creating and displays only output for its session", async () => {
    mocks.invoke.mockImplementation((command) => {
      if (command !== "pty_create") return Promise.resolve();
      const onOutput = mocks.listen.mock.calls[0]?.[1];
      onOutput({ payload: { id: "other", data: "unrelated" } });
      onOutput({ payload: "unscoped" });
      onOutput({ payload: { id: "fixture-pty", data: "first output" } });
      return Promise.resolve({ id: "fixture-pty" });
    });
    const node = openNode();

    expect((await screen.findByRole("status")).textContent).toMatch(
      /terminal/i,
    );
    await screen.findByText("Terminal attached");
    expect(mocks.write.mock.calls).toEqual([["first output"]]);
    expect(mocks.invoke).toHaveBeenCalledWith("pty_create", {
      req: expect.objectContaining({ cols: 80, rows: 24 }),
    });

    node.unmount();
    expect(mocks.unlisten).toHaveBeenCalledOnce();
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith("pty_close", {
        req: { id: "fixture-pty" },
      }),
    );
  });

  it("closes a session that finishes creating after the node unmounts", async () => {
    let resolveCreation!: (session: { id: string }) => void;
    const pending = new Promise<{ id: string }>((resolve) => {
      resolveCreation = resolve;
    });
    mocks.invoke.mockImplementation((command) =>
      command === "pty_create" ? pending : Promise.resolve(),
    );
    const node = openNode();
    await waitFor(() => expect(mocks.invoke).toHaveBeenCalledOnce());
    node.unmount();
    resolveCreation({ id: "late" });

    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith("pty_close", {
        req: { id: "late" },
      }),
    );
    expect(mocks.unlisten).toHaveBeenCalledOnce();
    expect(mocks.write).not.toHaveBeenCalled();
  });

  it("releases a late listener without starting a terminal", async () => {
    let resolveListen!: (unlisten: typeof mocks.unlisten) => void;
    mocks.listen.mockReturnValue(
      new Promise((resolve) => {
        resolveListen = resolve;
      }),
    );
    const node = openNode();
    node.unmount();
    resolveListen(mocks.unlisten);

    await waitFor(() => expect(mocks.unlisten).toHaveBeenCalledOnce());
    expect(mocks.invoke).not.toHaveBeenCalled();
  });

  it("shows an attach error and releases the listener on startup failure", async () => {
    mocks.invoke.mockRejectedValue(new Error("fixture spawn error"));
    openNode();

    await screen.findByText("Could not attach terminal");
    expect(mocks.writeln).toHaveBeenCalledWith(
      expect.stringContaining("fixture spawn error"),
    );
    expect(mocks.unlisten).toHaveBeenCalledOnce();
    expect(mocks.invoke).toHaveBeenCalledOnce();
  });

  it("forwards camelCase taskId, member, and cwd in pty_create payload", async () => {
    mocks.invoke.mockImplementation((command) =>
      command === "pty_create"
        ? Promise.resolve({ id: "routed-pty" })
        : Promise.resolve(),
    );
    const node = openNode({
      cwd: ".wt/con-101",
      taskId: "CON-101",
      member: "MemberA",
    });

    await screen.findByText("Terminal attached");
    expect(mocks.invoke).toHaveBeenCalledWith("pty_create", {
      req: {
        cols: 80,
        rows: 24,
        cwd: ".wt/con-101",
        taskId: "CON-101",
        member: "MemberA",
      },
    });
    node.unmount();
  });
});
