import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider, createMemoryHistory } from "@tanstack/react-router";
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
import { createAppRouter } from "../router";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: mocks.invoke,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: mocks.listen,
}));

function renderTasksRoute(cockpitId = "team-alpha") {
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  const testRouter = createAppRouter(
    createMemoryHistory({
      initialEntries: [`/agent-cockpit/${cockpitId}/tasks`],
    }),
  );
  return {
    client,
    testRouter,
    ...render(
      <QueryClientProvider client={client}>
        <RouterProvider router={testRouter} />
      </QueryClientProvider>,
    ),
  };
}

beforeEach(() => {
  vi.resetAllMocks();
  mocks.listen.mockResolvedValue(() => {});
  mocks.invoke.mockResolvedValue(null);
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("TaskLifecycleRoute", () => {
  it("renders empty initial state without hardcoded CON-107", async () => {
    renderTasksRoute("team-alpha");

    expect(await screen.findByText("cockpit: team-alpha")).toBeTruthy();
    expect(screen.getByText("no tracked tasks yet")).toBeTruthy();
    expect(screen.queryByText("CON-107")).toBeNull();
  });

  it("registers a task, transitions lifecycle state via mutations, and filters rows", async () => {
    let currentState: "sent" | "in_progress" | null = null;
    let historyLen = 0;

    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "task_register_definition") {
        return {
          taskId: "CON-101",
          member: "MemberA",
          title: "Implement PTY hooks",
          dedupeKey: null,
          state: null,
          lastEventId: null,
          updatedAtMs: null,
          historyLen: 0,
        };
      }
      if (cmd === "task_get_lifecycle") {
        return {
          taskId: "CON-101",
          member: "MemberA",
          title: "Implement PTY hooks",
          dedupeKey: null,
          state: currentState,
          lastEventId: currentState ? "evt-1" : null,
          updatedAtMs: currentState ? Date.now() : null,
          historyLen,
        };
      }
      if (cmd === "task_transition_lifecycle") {
        currentState = "sent";
        historyLen = 1;
        return {
          taskId: "CON-101",
          member: "MemberA",
          title: "Implement PTY hooks",
          dedupeKey: null,
          state: "sent",
          lastEventId: "evt-1",
          updatedAtMs: Date.now(),
          historyLen: 1,
        };
      }
      return null;
    });

    renderTasksRoute("team-alpha");

    await screen.findByText("Task Lifecycle Monitor");

    fireEvent.change(screen.getByLabelText("task id"), {
      target: { value: "CON-101" },
    });
    fireEvent.change(screen.getByPlaceholderText("MemberA"), {
      target: { value: "MemberA" },
    });
    fireEvent.change(screen.getByLabelText("title"), {
      target: { value: "Implement PTY hooks" },
    });

    fireEvent.click(screen.getByRole("button", { name: "register" }));

    await screen.findByText("registered");
    expect(mocks.invoke).toHaveBeenCalledWith("task_register_definition", {
      req: {
        taskId: "CON-101",
        member: "MemberA",
        title: "Implement PTY hooks",
        dedupeKey: null,
      },
    });

    const row = (await screen.findByText("CON-101")).closest(
      "tr",
    ) as HTMLElement;
    expect(within(row).getByText(/queued/)).toBeTruthy();

    fireEvent.click(within(row).getByRole("button", { name: "sent" }));

    await screen.findByText("transitioned CON-101/MemberA -> sent");
    expect(mocks.invoke).toHaveBeenCalledWith("task_transition_lifecycle", {
      req: {
        taskId: "CON-101",
        member: "MemberA",
        state: "sent",
        messageId: null,
        dedupeKey: null,
        source: "ui_task_lifecycle_monitor",
      },
    });

    fireEvent.change(screen.getByLabelText("status filter"), {
      target: { value: "done" },
    });
    expect(
      await screen.findByText("no tasks match active filters"),
    ).toBeTruthy();

    fireEvent.change(screen.getByLabelText("status filter"), {
      target: { value: "sent" },
    });
    expect(await screen.findByText("CON-101")).toBeTruthy();
  });

  it("applies realtime monitoring-lifecycle events, protects terminal states from lastEventId substrings, and checks 10m/20m SLA thresholds", async () => {
    let listener: ((event: { payload: unknown }) => void) | null = null;
    mocks.listen.mockImplementation(
      async (
        eventName: string,
        handler: (event: { payload: unknown }) => void,
      ) => {
        if (eventName === "monitoring-lifecycle") {
          listener = handler;
        }
        return () => {};
      },
    );
    mocks.invoke.mockRejectedValue(new Error("unregistered"));

    renderTasksRoute("team-alpha");

    await waitFor(() => expect(listener).not.toBeNull());

    const elevenMinutesAgo = Date.now() - 11 * 60_000;
    await act(async () => {
      listener?.({
        payload: {
          decision: "applied",
          taskId: "CON-201",
          member: "MemberA",
          currentState: "sent",
          eventKey: "logs/codex/CON-201/queued.jsonl:0",
          updatedAtMs: elevenMinutesAgo,
        },
      });
    });

    expect(await screen.findByText("1 active")).toBeTruthy();
    expect(screen.getByText(/threshold 10m \(events: 1\)/)).toBeTruthy();

    await act(async () => {
      listener?.({
        payload: {
          decision: "duplicate",
          taskId: "CON-201",
          member: "MemberA",
          currentState: "sent",
          eventKey: "logs/codex/CON-201/queued.jsonl:0",
          updatedAtMs: elevenMinutesAgo,
        },
      });
    });
    expect(screen.getByText(/threshold 10m \(events: 1\)/)).toBeTruthy();

    const sixteenMinutesAgo = Date.now() - 16 * 60_000;
    await act(async () => {
      listener?.({
        payload: {
          decision: "applied",
          taskId: "CON-201",
          member: "MemberA",
          currentState: "in_progress",
          eventKey: "logs/codex/CON-201/in_review.jsonl:42",
          updatedAtMs: sixteenMinutesAgo,
        },
      });
    });

    const reviewRow = screen.getByText("CON-201").closest("tr") as HTMLElement;
    expect(within(reviewRow).getByText(/in_review/)).toBeTruthy();
    expect(within(reviewRow).getByText("warning")).toBeTruthy();
    expect(screen.getByText(/threshold 20m \(events: 2\)/)).toBeTruthy();

    await act(async () => {
      listener?.({
        payload: {
          decision: "applied",
          taskId: "CON-201",
          member: "MemberA",
          currentState: "done",
          eventKey: "logs/codex/CON-201/in_review-queued.jsonl:99",
          updatedAtMs: Date.now(),
        },
      });
    });

    const doneRow = screen.getByText("CON-201").closest("tr") as HTMLElement;
    expect(within(doneRow).getByText("✓ done")).toBeTruthy();
    expect(within(doneRow).queryByText(/in_review/)).toBeNull();
    expect(screen.getByText("no active SLA alerts")).toBeTruthy();
  });

  it("handles fallback monitoring_get_lifecycle_state rejection without unhandled rejections", async () => {
    const unhandled: unknown[] = [];
    function onUnhandled(event: PromiseRejectionEvent) {
      unhandled.push(event.reason);
    }
    window.addEventListener("unhandledrejection", onUnhandled);

    try {
      mocks.invoke.mockImplementation(async (cmd: string) => {
        if (cmd === "task_register_definition") {
          return {
            taskId: "CON-301",
            member: "MemberB",
            title: "Fallback Check",
            dedupeKey: null,
            state: null,
            lastEventId: null,
            updatedAtMs: null,
            historyLen: 0,
          };
        }
        throw new Error("backend offline");
      });

      renderTasksRoute("team-alpha");

      await screen.findByText("Task Lifecycle Monitor");
      fireEvent.change(screen.getByLabelText("task id"), {
        target: { value: "CON-301" },
      });
      fireEvent.click(screen.getByRole("button", { name: "register" }));
      await screen.findByText("CON-301");

      fireEvent.click(screen.getByRole("button", { name: "refresh" }));
      await waitFor(() => {
        expect(
          mocks.invoke.mock.calls.some(
            (call) => call[0] === "monitoring_get_lifecycle_state",
          ),
        ).toBe(true);
      });

      expect(unhandled).toHaveLength(0);
    } finally {
      window.removeEventListener("unhandledrejection", onUnhandled);
    }
  });

  it("calls unlisten immediately when unmounted before listen resolves", async () => {
    let resolveListen!: (unlisten: () => void) => void;
    mocks.listen.mockImplementation(
      () =>
        new Promise<() => void>((resolve) => {
          resolveListen = resolve;
        }),
    );

    const view = renderTasksRoute("team-alpha");
    await screen.findByText("Task Lifecycle Monitor");

    view.unmount();

    const unlistenSpy = vi.fn();
    await act(async () => {
      resolveListen(unlistenSpy);
      await Promise.resolve();
    });

    expect(unlistenSpy).toHaveBeenCalledTimes(1);
  });
});
