import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CockpitNode } from "../cockpitApi";
import { CockpitSessionContext } from "../cockpitSession";
import type { NodeActivity } from "../nodeActivityApi";
import type { LaunchContext } from "../ptyContext";
import { AgentNode, type AgentNodeData } from "./AgentNode";

type FlowNode = { id: string; data: AgentNodeData };

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
  unlisten: vi.fn(),
  setNodes: vi.fn(),
  write: vi.fn(),
  writeln: vi.fn(),
  dispose: vi.fn(),
  onData: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("reactflow", () => ({
  Handle: () => null,
  Position: { Top: "top", Bottom: "bottom" },
  useReactFlow: () => ({ setNodes: mocks.setNodes }),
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
    onData = mocks.onData;
    loadAddon() {}
    open() {}
    focus() {}
  },
}));

const activity = {
  cockpitId: "team",
  nodeId: "fixture",
  ptyId: "fixture-pty",
  state: "running",
  ended: false,
  exitCode: null,
  updatedAtMs: 1,
} satisfies NodeActivity;

const savedNode = {
  id: "fixture",
  label: "Fixture agent",
  role: "member",
  position: { x: 0, y: 0 },
  agentId: null,
  cwd: null,
  taskId: null,
  member: null,
} satisfies CockpitNode;

type FixtureProps = {
  activities?: NodeActivity[];
  launch?: LaunchContext | null;
  expanded?: boolean;
  savedNodes?: CockpitNode[] | null;
};

function Fixture({
  activities = [],
  launch = null,
  expanded = true,
  savedNodes = [savedNode],
}: FixtureProps) {
  const [node, setNode] = useState<FlowNode>({
    id: "fixture",
    data: {
      label: "Fixture agent",
      role: "member",
      agentId: null,
      cwd: null,
      taskId: null,
      member: null,
      expanded,
    },
  });
  mocks.setNodes.mockImplementation(
    (update: (nodes: FlowNode[]) => FlowNode[]) =>
      setNode((current) => update([current])[0]),
  );
  return (
    <CockpitSessionContext.Provider
      value={{ cockpitId: "team", activities, launch, savedNodes }}
    >
      <AgentNode
        id="fixture"
        data={node.data}
        type="agent"
        selected={false}
        isConnectable
        zIndex={1}
        xPos={0}
        yPos={0}
        dragging={false}
      />
    </CockpitSessionContext.Provider>
  );
}

function openNode(props: FixtureProps = {}) {
  const client = new QueryClient();
  const tree = (next: FixtureProps) => (
    <QueryClientProvider client={client}>
      <Fixture {...next} />
    </QueryClientProvider>
  );
  const view = render(tree(props));
  return { ...view, update: (next: FixtureProps) => view.rerender(tree(next)) };
}

function mockSession(session: { id: string; scrollback: string; seq: number }) {
  mocks.invoke.mockImplementation((command) =>
    Promise.resolve(command === "pty_create" ? session : undefined),
  );
}

function callsOf(command: string) {
  return mocks.invoke.mock.calls.filter(([name]) => name === command);
}

beforeEach(() => {
  vi.resetAllMocks();
  mocks.listen.mockResolvedValue(mocks.unlisten);
  mocks.onData.mockReturnValue({ dispose: vi.fn() });
  mockSession({ id: "fixture-pty", scrollback: "", seq: 0 });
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
  it("combines the snapshot with live output without repeating a chunk", async () => {
    mocks.invoke.mockImplementation((command) => {
      if (command !== "pty_create") return Promise.resolve();
      const onOutput = mocks.listen.mock.calls[0]?.[1];
      onOutput({ payload: { id: "other", seq: 9, data: "unrelated" } });
      onOutput({ payload: { id: "fixture-pty", seq: 2, data: "in snapshot" } });
      onOutput({ payload: { id: "fixture-pty", seq: 3, data: "after" } });
      return Promise.resolve({ id: "fixture-pty", scrollback: "past", seq: 2 });
    });
    openNode();

    await screen.findByText("Terminal attached");
    expect(mocks.write.mock.calls.map(([data]) => data)).toEqual([
      "past",
      "after",
    ]);
    expect(callsOf("pty_create")).toEqual([
      [
        "pty_create",
        {
          req: { cockpitId: "team", nodeId: "fixture", cols: 80, rows: 24 },
        },
      ],
    ]);
  });

  it("does not forward terminal replies to replayed output", async () => {
    mockSession({ id: "fixture-pty", scrollback: "past", seq: 1 });
    openNode();
    await screen.findByText("Terminal attached");
    const [input] = mocks.onData.mock.calls[0];

    input("reply");
    expect(callsOf("pty_write")).toEqual([]);

    mocks.write.mock.calls[0][1]();
    input("typed");
    await waitFor(() =>
      expect(callsOf("pty_write")).toEqual([
        ["pty_write", { req: { id: "fixture-pty", data: "typed" } }],
      ]),
    );
  });

  it("keeps the terminal mounted while the node is collapsed", async () => {
    openNode({ activities: [activity] });
    const status = await screen.findByText("Terminal attached");

    fireEvent.click(screen.getByRole("button", { name: "collapse" }));
    expect(screen.getByText("Terminal attached")).toBe(status);
    expect(status.closest(".hidden")).not.toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "terminal" }));
    expect(status.closest(".hidden")).toBeNull();
    expect(callsOf("pty_create")).toHaveLength(1);
    expect(callsOf("pty_close")).toHaveLength(0);
    expect(mocks.dispose).not.toHaveBeenCalled();
  });

  it("detaches without ending the session when the node unmounts", async () => {
    const node = openNode();
    await screen.findByText("Terminal attached");
    node.unmount();

    expect(mocks.unlisten).toHaveBeenCalledOnce();
    expect(mocks.dispose).toHaveBeenCalledOnce();
    expect(callsOf("pty_close")).toHaveLength(0);
  });

  it("ends the session only through the terminate button", async () => {
    openNode({ activities: [activity], expanded: false });
    expect(callsOf("pty_create")).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: "terminate" }));
    await waitFor(() =>
      expect(callsOf("pty_close")).toEqual([
        ["pty_close", { req: { id: "fixture-pty" } }],
      ]),
    );
  });

  it("starts a new session after the process ended", async () => {
    const node = openNode({ activities: [activity] });
    await screen.findByText("Terminal attached");
    expect(screen.queryByRole("button", { name: "restart" })).toBeNull();

    node.update({
      activities: [{ ...activity, state: "exited", ended: true }],
    });
    expect(screen.queryByRole("button", { name: "terminate" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "restart" }));
    await waitFor(() => expect(callsOf("pty_create")).toHaveLength(2));
  });

  it.each([
    ["is not saved", []],
    ["was saved with another agent", [{ ...savedNode, agentId: "claude" }]],
    ["is being saved", null],
  ])("starts only after saving a node that %s", async (_case, savedNodes) => {
    const node = openNode({ savedNodes });
    await screen.findByText("Waiting for this node to be saved...");
    expect(callsOf("pty_create")).toHaveLength(0);

    node.update({ savedNodes: [{ ...savedNode, position: { x: 9, y: 9 } }] });
    await screen.findByText("Terminal attached");
    expect(callsOf("pty_create")).toHaveLength(1);

    node.update({ savedNodes });
    expect(screen.getByText("Terminal attached")).toBeTruthy();
    expect(mocks.dispose).not.toHaveBeenCalled();
  });

  it("attaches to a running session of an unsaved node", async () => {
    openNode({ savedNodes: [], activities: [activity] });
    await screen.findByText("Terminal attached");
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
    await act(async () => resolveListen(mocks.unlisten));

    expect(mocks.unlisten).toHaveBeenCalledOnce();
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
  });

  it("forwards the launch options that name this node only", async () => {
    const options = {
      cwd: ".wt/con-101",
      taskId: "CON-101",
      member: "MemberA",
    };
    const node = openNode({ launch: { nodeId: "fixture", ...options } });
    await screen.findByText("Terminal attached");
    expect(callsOf("pty_create")[0][1].req).toMatchObject(options);
    node.unmount();

    mocks.invoke.mockClear();
    openNode({ launch: { nodeId: "other", ...options } });
    await screen.findByText("Terminal attached");
    expect(callsOf("pty_create")[0][1].req.cwd).toBeUndefined();
  });
});

describe("agent node border", () => {
  it.each([
    [undefined, "border-slate-600", "not started"],
    ["input_wait", "border-amber-400", "waiting for input"],
    ["running", "border-emerald-400", "running"],
    ["error", "border-red-500", "error"],
    ["exited", "border-violet-400", "process exited"],
  ] as const)("shows %s as %s", (state, border, label) => {
    openNode({
      expanded: false,
      activities: state ? [{ ...activity, state }] : [],
    });
    const node = screen.getByTestId("agent-node-fixture");
    expect(node.classList.contains(border)).toBe(true);
    expect(node.textContent).toContain(label);
  });
});
