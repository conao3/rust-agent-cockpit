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

function renderInboxRoute(cockpitId = "team-alpha") {
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  const testRouter = createAppRouter(
    createMemoryHistory({
      initialEntries: [`/agent-cockpit/${cockpitId}/inbox`],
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
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("LinearInboxRoute", () => {
  it("renders cockpit context and submits webhook comment via useMutation", async () => {
    let resolveIngest!: (payload: unknown) => void;
    mocks.invoke.mockImplementation((cmd: string) => {
      if (cmd === "linear_ingest_webhook_comment") {
        return new Promise((resolve) => {
          resolveIngest = resolve;
        });
      }
      return Promise.resolve(null);
    });

    renderInboxRoute("team-alpha");

    expect(await screen.findByText("Linear Inbox")).toBeTruthy();
    expect(screen.getByText("Cockpit: team-alpha")).toBeTruthy();

    fireEvent.change(screen.getByPlaceholderText("ENG-123"), {
      target: { value: "CON-108" },
    });
    fireEvent.change(screen.getByPlaceholderText("Status update..."), {
      target: { value: "@MemberA: please check worktree status" },
    });
    fireEvent.change(screen.getByPlaceholderText("MemberA"), {
      target: { value: "MemberA" },
    });
    fireEvent.change(screen.getByPlaceholderText("lin_cmt_abc123"), {
      target: { value: "cmt-108" },
    });

    const submitButton = screen.getByRole("button", { name: "Ingest Comment" });
    fireEvent.click(submitButton);

    await waitFor(() => {
      expect(
        screen.getByRole("button", { name: "ingesting..." }),
      ).toHaveProperty("disabled", true);
    });

    expect(mocks.invoke).toHaveBeenCalledWith("linear_ingest_webhook_comment", {
      req: {
        issueId: "CON-108",
        commentId: "cmt-108",
        body: "@MemberA: please check worktree status",
        targetMember: "MemberA",
        source: "linear-webhook",
      },
    });

    resolveIngest({
      decision: "delivered",
      issueId: "CON-108",
      targetMember: "MemberA",
      normalizedBody: "please check worktree status",
      source: "linear-webhook",
      ptyId: "pty-1",
      eventKey: "CON-108:cmt-108",
    });

    expect(
      await screen.findByText(/"eventKey": "CON-108:cmt-108"/),
    ).toBeTruthy();
  });

  it("displays an error alert when linear_ingest_webhook_comment fails", async () => {
    mocks.invoke.mockRejectedValue(new Error("route target unavailable"));

    renderInboxRoute("team-alpha");

    await screen.findByText("Linear Inbox");
    fireEvent.change(screen.getByPlaceholderText("ENG-123"), {
      target: { value: "CON-109" },
    });
    fireEvent.change(screen.getByPlaceholderText("Status update..."), {
      target: { value: "ping" },
    });

    fireEvent.click(screen.getByRole("button", { name: "Ingest Comment" }));

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("route target unavailable");
  });
});
