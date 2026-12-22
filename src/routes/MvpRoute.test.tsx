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

function renderMvpRoute() {
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  const testRouter = createAppRouter(
    createMemoryHistory({ initialEntries: ["/bootstrap"] }),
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

describe("MvpRoute", () => {
  it("shows loading and empty states for worktrees", async () => {
    let resolveWorktrees!: (rows: unknown[]) => void;
    mocks.invoke.mockImplementation((cmd: string) => {
      if (cmd === "worktree_list") {
        return new Promise((resolve) => {
          resolveWorktrees = resolve;
        });
      }
      return Promise.resolve(null);
    });

    renderMvpRoute();

    expect(await screen.findByText("Loading worktrees...")).toBeTruthy();

    resolveWorktrees([]);

    expect(
      await screen.findByText("No worktrees detected under .wt"),
    ).toBeTruthy();
  });

  it("populates cwd from detected worktrees, validates member selection, and navigates via Router Link", async () => {
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "worktree_list") {
        return [
          {
            branch: "conao3/con-31-mvp",
            worktreeDir: "./.wt/con-31-mvp",
            title: "con-31-mvp",
            opened: true,
            exists: true,
          },
        ];
      }
      return null;
    });

    const { testRouter } = renderMvpRoute();

    await screen.findByText("conao3/con-31-mvp");
    expect(screen.getByText("1 item(s)")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "use cwd" }));
    expect((screen.getByLabelText("cwd") as HTMLInputElement).value).toBe(
      "./.wt/con-31-mvp",
    );

    fireEvent.change(screen.getByLabelText("task id"), {
      target: { value: "CON-31" },
    });

    const memberSelect = screen.getByLabelText("member") as HTMLSelectElement;
    fireEvent.change(memberSelect, { target: { value: "InvalidRole" } });
    expect(memberSelect.value).toBe("MemberA");

    fireEvent.change(memberSelect, { target: { value: "Leader" } });
    expect(memberSelect.value).toBe("Leader");

    const startLink = screen.getByRole("link", {
      name: "start cockpit session",
    });
    expect(startLink.getAttribute("href")).toContain("/agent-cockpit/default");
    expect(startLink.getAttribute("href")).toContain("pty=CON-31");
    expect(startLink.getAttribute("href")).toContain("agent=Leader");

    fireEvent.click(startLink);

    await waitFor(() => {
      expect(testRouter.state.location.pathname).toBe("/agent-cockpit/default");
      expect(testRouter.state.location.search).toEqual({
        pty: "CON-31",
        agent: "Leader",
        cwd: "./.wt/con-31-mvp",
      });
    });
  });

  it("renders error alert when worktree_list fails and allows manual reload", async () => {
    let shouldFail = true;
    mocks.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "worktree_list") {
        if (shouldFail) {
          throw new Error("git worktree list failed");
        }
        return [];
      }
      return null;
    });

    renderMvpRoute();

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("git worktree list failed");

    shouldFail = false;
    fireEvent.click(screen.getByRole("button", { name: "reload worktrees" }));

    await waitFor(() => {
      expect(screen.queryByRole("alert")).toBeNull();
    });
  });
});
