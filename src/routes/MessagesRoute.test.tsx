import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider, createMemoryHistory } from "@tanstack/react-router";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createAppRouter } from "../router";

const mocks = vi.hoisted(() => ({ invoke: vi.fn(), listen: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));

const node = {
  role: "member",
  position: { x: 0, y: 0 },
  agentId: null,
  cwd: null,
  taskId: null,
  member: null,
};
const cockpit = {
  id: "team",
  title: "Team",
  cwd: ".",
  taskId: null,
  member: null,
  nodes: [
    { ...node, id: "boss", label: "Boss" },
    { ...node, id: "helper", label: "Helper" },
  ],
  edges: [{ id: "boss--helper", source: "boss", target: "helper" }],
};
const held = {
  id: "m1",
  from: "boss",
  to: "helper",
  body: "review this",
  status: "pending",
  reason: null,
  createdAtMs: 1,
  updatedAtMs: 1,
};

let messages: unknown[];
let edges: typeof cockpit.edges;

function renderRoute() {
  render(
    <QueryClientProvider
      client={
        new QueryClient({ defaultOptions: { queries: { retry: false } } })
      }
    >
      <RouterProvider
        router={createAppRouter(
          createMemoryHistory({
            initialEntries: ["/agent-cockpit/team/messages"],
          }),
        )}
      />
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.resetAllMocks();
  messages = [held];
  edges = cockpit.edges;
  mocks.listen.mockResolvedValue(() => {});
  mocks.invoke.mockImplementation(async (command) => {
    if (command === "cockpit_get") return { ...cockpit, edges };
    if (command === "cockpit_message_list") return messages;
    return held;
  });
});
afterEach(cleanup);

describe("MessagesRoute", () => {
  it("sends along an edge of the graph", async () => {
    renderRoute();
    await screen.findByRole("option", { name: "Boss to Helper" });
    const input = screen.getByLabelText("message") as HTMLTextAreaElement;
    fireEvent.change(input, { target: { value: "please check" } });
    fireEvent.click(screen.getByRole("button", { name: "send" }));

    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith("cockpit_message_send", {
        req: {
          cockpitId: "team",
          from: "boss",
          to: "helper",
          body: "please check",
        },
      }),
    );
    await waitFor(() => expect(input.value).toBe(""));
  });

  it.each([
    ["deliver now", "cockpit_message_deliver"],
    ["cancel", "cockpit_message_cancel"],
  ])("offers %s for a held message", async (name, command) => {
    renderRoute();
    fireEvent.click(await screen.findByRole("button", { name }));
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith(command, {
        req: { cockpitId: "team", messageId: "m1" },
      }),
    );
  });

  it("reloads the list when the backend reports a change", async () => {
    renderRoute();
    await screen.findByText("pending");
    messages = [{ ...held, status: "rejected", reason: "no edge" }];
    const [, onChange] = mocks.listen.mock.calls.find(
      ([event]) => event === "cockpit-messages",
    ) as [string, (event: unknown) => void];
    onChange({ payload: { cockpitId: "team" } });

    await screen.findByText("rejected");
    expect(screen.getByText("no edge")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "deliver now" })).toBeNull();
  });

  it("asks for an edge when the graph has none", async () => {
    edges = [];
    messages = [];
    renderRoute();
    await screen.findByText("Connect two nodes in the graph to send messages.");
    expect(screen.queryByRole("button", { name: "send" })).toBeNull();
  });
});
