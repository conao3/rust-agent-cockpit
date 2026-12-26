import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { invoke } from "@tauri-apps/api/core";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { providerSnapshot } from "../providerApi";
import { ProviderPanel } from "./ProviderPanel";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
const request = vi.mocked(invoke);
const empty = { samples: [], sessions: [], events: [] };
const sample = {
  provider: "codex",
  binary: "codex.work",
  period: "weekly",
  label: "Weekly",
  remaining: 40,
  observed: "2026-01-01T02:00:00Z",
  start: null,
  reset: "2026-01-01T06:00:00Z",
};

afterEach(() => {
  cleanup();
  request.mockReset();
});

function openPanel() {
  render(
    <QueryClientProvider
      client={
        new QueryClient({ defaultOptions: { queries: { retry: false } } })
      }
    >
      <ProviderPanel />
    </QueryClientProvider>,
  );
  expect(request).not.toHaveBeenCalled();
  fireEvent.click(screen.getByText("Quota & sessions"));
}

it("keeps providers optional", async () => {
  request.mockResolvedValue(empty);
  openPanel();
  await screen.findByText("No local sessions.");
  screen.getByText("No llm-quota samples.");
});

it("shows the latest measurement, estimates burn and inspects only the chosen log", async () => {
  const snapshot = {
    ...empty,
    samples: [
      sample,
      { ...sample, observed: "2026-01-01T01:00:00Z", remaining: 55 },
    ],
    sessions: [{ id: "worker", pid: 45, status: "running", cwd: "/work" }],
  };
  request
    .mockResolvedValueOnce(snapshot)
    .mockResolvedValueOnce({ ...snapshot, events: ['{"type":"done"}'] });
  openPanel();
  await screen.findByText("40%");
  expect(screen.getAllByRole("meter")).toHaveLength(1);
  screen.getByText("Burn: 15.00 points/h");
  screen.getByText(/runs out before reset/);
  expect(request).toHaveBeenCalledWith("provider_snapshot", {
    req: { sessionId: null },
  });
  fireEvent.click(screen.getByText("Inspect events"));
  await screen.findByText('{"type":"done"}');
  expect(request).toHaveBeenLastCalledWith("provider_snapshot", {
    req: { sessionId: "worker" },
  });
});

it("separates accounts, skips invalid dates and never measures across resets", async () => {
  request.mockResolvedValue({
    ...empty,
    samples: [
      {
        ...sample,
        observed: "2026-01-01T01:00:00Z",
        remaining: 90,
        reset: "2026-01-01T02:00:00Z",
      },
      sample,
      sample,
      {
        ...sample,
        binary: "codex.home",
        start: "2026-01-01T00:00:00Z",
        remaining: 96,
      },
      { ...sample, observed: "invalid", remaining: 0 },
    ],
  });
  expect((await providerSnapshot(null)).meters).toMatchObject([
    { rate: null, warning: false },
    { rate: 2, warning: false },
  ]);
});

it("rejects malformed IPC values", async () => {
  request.mockResolvedValue({
    ...empty,
    samples: [{ ...sample, remaining: -1 }],
  });
  await expect(providerSnapshot(null)).rejects.toThrow("invalid quota");
});
