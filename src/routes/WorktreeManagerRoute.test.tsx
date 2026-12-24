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

const mocks = vi.hoisted(() => ({ invoke: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));

const row = {
  branch: "feature/a",
  worktreeDir: "/repo/.wt/feature-a",
  title: "feature/a",
};
let opened: boolean;

beforeEach(() => {
  vi.resetAllMocks();
  opened = true;
  mocks.invoke.mockImplementation(async (command) => {
    if (command === "worktree_list") {
      return [{ ...row, opened, exists: true }];
    }
    return { ...row, created: true, exists: true, opened, removed: true };
  });
  render(
    <QueryClientProvider
      client={
        new QueryClient({ defaultOptions: { queries: { retry: false } } })
      }
    >
      <RouterProvider
        router={createAppRouter(
          createMemoryHistory({
            initialEntries: ["/agent-cockpit/team/worktrees"],
          }),
        )}
      />
    </QueryClientProvider>,
  );
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("WorktreeManagerRoute", () => {
  it("opens a worktree with its hooks", async () => {
    fireEvent.change(await screen.findByLabelText("branch"), {
      target: { value: " feature/b " },
    });
    fireEvent.change(screen.getByLabelText("command to run before deletion"), {
      target: { value: "make clean" },
    });
    fireEvent.click(screen.getByRole("button", { name: "open worktree" }));

    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith("worktree_open", {
        req: {
          branch: "feature/b",
          basedir: ".wt",
          hook: undefined,
          deletehook: "make clean",
          copyignored: false,
        },
      }),
    );
  });

  it("closes an open worktree and reloads the list", async () => {
    const close = await screen.findByRole("button", { name: "close" });
    opened = false;
    fireEvent.click(close);
    await screen.findByRole("button", { name: "open" });
    expect(mocks.invoke).toHaveBeenCalledWith("worktree_close", {
      req: { branch: "feature/a", basedir: ".wt" },
    });
  });

  it("deletes only after confirmation", async () => {
    const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
    const remove = await screen.findByRole("button", { name: "delete" });
    fireEvent.click(remove);
    expect(mocks.invoke).not.toHaveBeenCalledWith(
      "worktree_delete",
      expect.anything(),
    );

    confirm.mockReturnValue(true);
    fireEvent.click(
      screen.getByLabelText("discard uncommitted changes when deleting"),
    );
    fireEvent.click(remove);
    await waitFor(() =>
      expect(mocks.invoke).toHaveBeenCalledWith("worktree_delete", {
        req: {
          branch: "feature/a",
          basedir: ".wt",
          deletehook: undefined,
          force: true,
        },
      }),
    );
  });
});
