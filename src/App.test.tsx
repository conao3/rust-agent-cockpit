import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import App from "./App";
import type { CockpitDocument } from "./cockpitApi";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));

vi.mock("./components/EmbeddedTerminal", () => ({
  EmbeddedTerminal: () => <div>terminal opened</div>,
}));

const common = { agentId: null, cwd: null, taskId: null, member: null };
const cockpit: CockpitDocument = {
  id: "team",
  title: "Team",
  cwd: ".",
  taskId: null,
  member: null,
  nodes: [
    {
      ...common,
      id: "boss",
      label: "Boss",
      role: "leader",
      position: { x: 0, y: 0 },
    },
    {
      ...common,
      id: "helper",
      label: "Helper",
      role: "member",
      position: { x: 0, y: 200 },
    },
  ],
  edges: [{ id: "boss--helper", source: "boss", target: "helper" }],
};

function savedCockpits(): CockpitDocument[] {
  return mocks.invoke.mock.calls
    .filter(([command]) => command === "cockpit_save")
    .map(([, args]) => args.req.cockpit);
}

function createClient() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

async function renderApp(client = createClient()) {
  render(
    <QueryClientProvider client={client}>
      <App cockpitId="team" search={{}} />
    </QueryClientProvider>,
  );
  return screen.findByTestId("agent-node-boss");
}

function select(node: HTMLElement) {
  fireEvent.keyDown(node.closest(".react-flow__node") as HTMLElement, {
    key: "Enter",
  });
}

beforeEach(() => {
  vi.resetAllMocks();
  mocks.listen.mockResolvedValue(() => {});
  mocks.invoke.mockImplementation(async (command, args) => {
    switch (command) {
      case "cockpit_get":
        return structuredClone(cockpit);
      case "cockpit_save":
        return structuredClone(args.req.cockpit);
      case "node_activity_list":
        return [];
      case "agent_settings_get":
        return {
          version: 1,
          agents: [
            {
              id: "claude",
              name: "Claude",
              command: "claude",
              systemPrompt: null,
              toolRestrictions: [],
            },
          ],
        };
    }
  });
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("cockpit graph", () => {
  it("loads the graph of the requested cockpit and saves added nodes", async () => {
    await renderApp();
    expect(mocks.invoke).toHaveBeenCalledWith("cockpit_get", {
      req: { id: "team" },
    });
    expect(screen.getByTestId("agent-node-helper")).toBeTruthy();
    expect(savedCockpits()).toEqual([]);

    fireEvent.click(screen.getByRole("button", { name: "add node" }));
    await waitFor(() => expect(savedCockpits()).toHaveLength(1));
    const [saved] = savedCockpits();
    expect(saved.nodes.map((node) => node.id)).toEqual([
      "boss",
      "helper",
      "agent-3",
    ]);
    expect(saved.edges).toEqual(cockpit.edges);
  });

  it("edits a node through the inspector", async () => {
    select(await renderApp());
    const form = await screen.findByRole("form", { name: "node settings" });
    await within(form).findByRole("option", { name: "Claude" });

    fireEvent.change(within(form).getByLabelText("agent"), {
      target: { value: "claude" },
    });
    fireEvent.change(within(form).getByLabelText("label"), {
      target: { value: "Chief" },
    });
    fireEvent.submit(form);

    await waitFor(() => expect(savedCockpits()).toHaveLength(1));
    expect(savedCockpits()[0].nodes[0]).toEqual({
      ...cockpit.nodes[0],
      label: "Chief",
      agentId: "claude",
    });
  });

  it("deletes a node with its edges after confirmation", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    select(await renderApp());
    const remove = await screen.findByRole("button", { name: "delete node" });

    fireEvent.click(remove);
    expect(savedCockpits()).toEqual([]);

    confirm.mockReturnValue(true);
    fireEvent.click(remove);
    await waitFor(() => expect(savedCockpits()).toHaveLength(1));
    expect(savedCockpits()[0].nodes.map((node) => node.id)).toEqual(["helper"]);
    expect(savedCockpits()[0].edges).toEqual([]);
  });

  it("recolours a node when the backend reports its activity", async () => {
    const node = await renderApp();
    const onActivity = mocks.listen.mock.calls.find(
      ([event]) => event === "node-activity",
    )?.[1];
    const payload = {
      cockpitId: "team",
      nodeId: "boss",
      ptyId: "1",
      state: "input_wait",
      ended: false,
      exitCode: null,
      updatedAtMs: 1,
    };

    act(() => onActivity({ payload: { ...payload, cockpitId: "other" } }));
    expect(node.classList.contains("border-slate-600")).toBe(true);
    act(() => onActivity({ payload }));
    await waitFor(() =>
      expect(
        screen
          .getByTestId("agent-node-boss")
          .classList.contains("border-amber-400"),
      ).toBe(true),
    );
  });

  it("keeps a failed save visible after navigation and launches once it is stored", async () => {
    const respond = mocks.invoke.getMockImplementation();
    const client = createClient();
    select(await renderApp(client));
    const form = await screen.findByRole("form", { name: "node settings" });
    await within(form).findByRole("option", { name: "Claude" });
    mocks.invoke.mockImplementation(async (command, args) => {
      if (command === "cockpit_save") throw new Error("disk full");
      return respond?.(command, args);
    });
    fireEvent.change(within(form).getByLabelText("agent"), {
      target: { value: "claude" },
    });
    fireEvent.submit(form);
    await screen.findByRole("alert");

    cleanup();
    const boss = await renderApp(client);
    expect(screen.getByRole("alert").textContent).toContain("disk full");
    expect(boss.textContent).toContain("claude");
    fireEvent.click(within(boss).getByText("terminal"));
    expect(boss.textContent).toContain("Waiting for this node to be saved");
    const helper = screen.getByTestId("agent-node-helper");
    fireEvent.click(within(helper).getByText("terminal"));
    expect(helper.textContent).toContain("terminal opened");

    mocks.invoke.mockImplementation(respond ?? (() => undefined));
    fireEvent.click(screen.getByRole("button", { name: "add node" }));
    await within(boss).findByText("terminal opened");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(savedCockpits().pop()?.nodes[0].agentId).toBe("claude");
  });

  it("keeps a queued edit when an earlier save fails", async () => {
    const saves: { resolve: () => void; reject: (error: Error) => void }[] = [];
    const respond = mocks.invoke.getMockImplementation();
    mocks.invoke.mockImplementation((command, args) =>
      command === "cockpit_save"
        ? new Promise((resolve, reject) => {
            saves.push({ resolve: () => resolve(args.req.cockpit), reject });
          })
        : respond?.(command, args),
    );
    const client = createClient();
    await renderApp(client);
    const add = screen.getByRole("button", { name: "add node" });
    fireEvent.click(add);
    fireEvent.click(add);
    await waitFor(() => expect(saves).toHaveLength(1));
    await act(async () => saves[0].reject(new Error("disk full")));
    await waitFor(() => expect(saves).toHaveLength(2));
    expect(screen.queryByRole("alert")).toBeNull();

    cleanup();
    await renderApp(client);
    const added = screen.getByTestId("agent-node-agent-4");
    fireEvent.click(within(added).getByText("terminal"));
    expect(added.textContent).toContain("Waiting for this node to be saved");
    await act(async () => saves[1].resolve());
    await within(added).findByText("terminal opened");
  });

  it("reports a cockpit that cannot be loaded or saved", async () => {
    await renderApp();
    mocks.invoke.mockRejectedValue(new Error("disk full"));
    fireEvent.click(screen.getByRole("button", { name: "add node" }));
    expect((await screen.findByRole("alert")).textContent).toContain(
      "disk full",
    );
  });
});
