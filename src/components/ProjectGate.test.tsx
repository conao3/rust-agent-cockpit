import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { projectSelect, projectStatus } from "../projectApi";
import { ProjectGate } from "./ProjectGate";

vi.mock("../projectApi", () => ({
  projectSelect: vi.fn(),
  projectStatus: vi.fn(),
}));

const statusMock = vi.mocked(projectStatus);
const selectMock = vi.mocked(projectSelect);

function renderGate() {
  render(
    <QueryClientProvider
      client={
        new QueryClient({ defaultOptions: { queries: { retry: false } } })
      }
    >
      <ProjectGate>app content</ProjectGate>
    </QueryClientProvider>,
  );
}

async function openProject(path: string) {
  fireEvent.change(await screen.findByLabelText("project path"), {
    target: { value: path },
  });
  fireEvent.click(screen.getByRole("button", { name: "open project" }));
}

beforeEach(() => {
  vi.resetAllMocks();
});
afterEach(cleanup);

describe("ProjectGate", () => {
  it("asks for a project before it shows the app", async () => {
    statusMock.mockResolvedValue({
      root: null,
      error: "COCKPIT_ROOT is not usable",
    });
    renderGate();
    expect((await screen.findByRole("alert")).textContent).toContain(
      "COCKPIT_ROOT is not usable",
    );
    expect(screen.queryByText("app content")).toBeNull();

    selectMock.mockResolvedValue({ root: "/repo", restartRequired: false });
    statusMock.mockResolvedValue({ root: "/repo", error: null });
    await openProject(" /repo ");

    await screen.findByText("app content");
    expect(selectMock.mock.calls[0][0]).toEqual({ path: "/repo" });
  });

  it("keeps the current project until a restart", async () => {
    statusMock.mockResolvedValue({ root: "/repo", error: null });
    selectMock.mockResolvedValue({ root: "/other", restartRequired: true });
    renderGate();

    fireEvent.click(
      await screen.findByRole("button", { name: "change project" }),
    );
    await openProject("/other");
    await waitFor(() =>
      expect(screen.getByRole("status").textContent).toContain("/other"),
    );
    expect(screen.getByText("app content")).toBeTruthy();
  });
});
