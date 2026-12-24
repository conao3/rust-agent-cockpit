import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { RouterProvider, createMemoryHistory } from "@tanstack/react-router";
import {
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

function renderApp(initialPath = "/") {
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
  const testRouter = createAppRouter(
    createMemoryHistory({ initialEntries: [initialPath] }),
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

describe("CockpitListRoute", () => {
  it("shows loading state while cockpit_list is pending and empty state when resolved empty", async () => {
    let resolveList!: (rows: unknown[]) => void;
    mocks.invoke.mockImplementation((cmd: string) => {
      if (cmd === "cockpit_list") {
        return new Promise((resolve) => {
          resolveList = resolve;
        });
      }
      return Promise.resolve(null);
    });

    renderApp("/");

    expect(await screen.findByText("Loading cockpits...")).toBeTruthy();

    resolveList([]);

    expect(await screen.findByText("No cockpit entries found.")).toBeTruthy();
  });

  it("lists cockpits, filters rows, creates and deletes entries, and opens a cockpit", async () => {
    vi.spyOn(window, "confirm").mockReturnValue(true);
    let rows = [
      {
        id: "alpha-desk",
        title: "Alpha Workspace",
        cwd: "/tmp/alpha-desk",
        taskId: "CON-101",
        member: "MemberA",
        nodes: [],
        edges: [],
      },
      {
        id: "beta-desk",
        title: "Beta Lab",
        cwd: "/tmp/beta-desk",
        taskId: null,
        member: null,
        nodes: [],
        edges: [],
      },
    ];

    mocks.invoke.mockImplementation(async (cmd: string, args?: unknown) => {
      if (cmd === "cockpit_list") {
        return structuredClone(rows);
      }
      if (cmd === "cockpit_create") {
        const req = (args as { req: { cockpit: (typeof rows)[number] } }).req;
        const created = { ...req.cockpit, nodes: [], edges: [] };
        rows = [...rows, created];
        return structuredClone(created);
      }
      if (cmd === "cockpit_delete") {
        const req = (args as { req: { id: string } }).req;
        rows = rows.filter((entry) => entry.id !== req.id);
        return { id: req.id, removed: true };
      }
      return null;
    });

    const { testRouter } = renderApp("/");

    await screen.findByText("Alpha Workspace");
    expect(screen.getByText("Beta Lab")).toBeTruthy();
    expect(screen.getByRole("status").textContent).toBe("2 / 2");

    const searchInput = screen.getByPlaceholderText(
      "search by id, name, cwd, task, member",
    );
    fireEvent.change(searchInput, { target: { value: "Beta" } });

    await waitFor(() => {
      expect(screen.queryByText("Alpha Workspace")).toBeNull();
      expect(screen.getByText("Beta Lab")).toBeTruthy();
    });

    fireEvent.change(searchInput, { target: { value: "nonexistent" } });
    expect(
      await screen.findByText("No cockpits match this search."),
    ).toBeTruthy();

    fireEvent.change(searchInput, { target: { value: "" } });
    await screen.findByText("Alpha Workspace");

    fireEvent.click(screen.getByRole("button", { name: /new cockpit/i }));
    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledWith(
        "cockpit_create",
        expect.objectContaining({
          req: expect.objectContaining({
            cockpit: expect.objectContaining({
              title: expect.stringMatching(/^Cockpit /),
            }),
          }),
        }),
      );
    });
    await waitFor(() => {
      expect(screen.getByRole("status").textContent).toBe("3 / 3");
    });

    const betaRow = screen.getByText("Beta Lab").closest("tr") as HTMLElement;
    fireEvent.click(within(betaRow).getByRole("button", { name: /delete/i }));
    await waitFor(() => {
      expect(mocks.invoke).toHaveBeenCalledWith("cockpit_delete", {
        req: { id: "beta-desk" },
      });
    });
    await waitFor(() => {
      expect(screen.queryByText("Beta Lab")).toBeNull();
    });

    const alphaRow = screen
      .getByText("Alpha Workspace")
      .closest("tr") as HTMLElement;
    fireEvent.click(within(alphaRow).getByRole("button", { name: /open/i }));
    await waitFor(() => {
      expect(testRouter.state.location.pathname).toBe(
        "/agent-cockpit/alpha-desk",
      );
    });
  });

  it("displays an error alert when cockpit_list rejects", async () => {
    mocks.invoke.mockRejectedValue(new Error("cockpit directory unreadable"));

    renderApp("/");

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("cockpit directory unreadable");
  });

  it("preserves active $cockpit_id in RootLayout header navigation links and falls back to default on root", async () => {
    mocks.invoke.mockResolvedValue([]);

    const scopedView = renderApp("/agent-cockpit/team-alpha/messages");
    await screen.findByText("Cockpit: team-alpha");

    const nav = screen.getByRole("navigation", { name: "primary" });
    for (const label of ["settings", "tasks", "messages", "worktrees"]) {
      const link = within(nav).getByRole("link", { name: label });
      expect(link.getAttribute("href")).toBe(
        `/agent-cockpit/team-alpha/${label}`,
      );
    }

    scopedView.unmount();
    cleanup();

    renderApp("/");
    await screen.findByText("Cockpit List");
    const rootNav = screen.getByRole("navigation", { name: "primary" });
    expect(
      within(rootNav)
        .getByRole("link", { name: "settings" })
        .getAttribute("href"),
    ).toBe("/agent-cockpit/default/settings");
  });
});
