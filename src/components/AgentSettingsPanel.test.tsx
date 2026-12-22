import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  agentSettingsGet,
  agentSettingsSave,
  type AgentSettingsDocument,
} from "../agentSettingsApi";
import { AgentSettingsPanel } from "./AgentSettingsPanel";

vi.mock("../agentSettingsApi", () => ({
  agentSettingsGet: vi.fn(),
  agentSettingsSave: vi.fn(),
}));

const getMock = vi.mocked(agentSettingsGet);
const saveMock = vi.mocked(agentSettingsSave);

function createTestClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: { retry: false },
      mutations: { retry: false },
    },
  });
}

function renderPanel(cockpitId = "default", client = createTestClient()) {
  function Wrapper({ children }: { children: ReactNode }) {
    return (
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    );
  }
  return {
    client,
    ...render(<AgentSettingsPanel cockpitId={cockpitId} />, {
      wrapper: Wrapper,
    }),
  };
}

afterEach(() => {
  cleanup();
  getMock.mockReset();
  saveMock.mockReset();
});

describe("AgentSettingsPanel", () => {
  it("loads existing settings and saves edited values", async () => {
    const initialDoc: AgentSettingsDocument = {
      version: 1,
      agents: [
        {
          id: "leader",
          name: "Leader",
          command: "codex",
          systemPrompt: "coordinate",
          toolRestrictions: ["git", "cargo"],
        },
      ],
    };
    const savedDoc: AgentSettingsDocument = {
      version: 1,
      agents: [
        {
          id: "leader",
          name: "Leader Updated",
          command: "codex --fast",
          systemPrompt: "coordinate better",
          toolRestrictions: ["git"],
        },
      ],
    };
    getMock.mockResolvedValue(initialDoc);
    saveMock.mockResolvedValue(savedDoc);

    renderPanel("default");

    await screen.findByDisplayValue("leader");

    fireEvent.change(screen.getByLabelText("agent 1 name"), {
      target: { value: "Leader Updated" },
    });
    fireEvent.change(screen.getByLabelText("agent 1 command"), {
      target: { value: "codex --fast" },
    });
    fireEvent.change(screen.getByLabelText("agent 1 system prompt"), {
      target: { value: "coordinate better" },
    });
    fireEvent.change(screen.getByLabelText("agent 1 tool restrictions"), {
      target: { value: "git" },
    });

    fireEvent.click(screen.getByRole("button", { name: "save" }));

    await waitFor(() => {
      expect(saveMock).toHaveBeenCalledWith({
        cockpitId: "default",
        settings: savedDoc,
      });
    });

    expect(getMock).toHaveBeenCalledWith({ cockpitId: "default" });
    expect(await screen.findByText("settings saved")).toBeTruthy();
  });

  it("keeps the same id input mounted and focused during character-by-character typing", async () => {
    getMock.mockResolvedValue({
      version: 1,
      agents: [
        {
          id: "member",
          name: "Primary Member",
          command: "codex",
          systemPrompt: null,
          toolRestrictions: [],
        },
      ],
    });

    renderPanel("default");

    const idInput = await screen.findByLabelText("agent 1 id");
    idInput.focus();
    expect(document.activeElement).toBe(idInput);

    for (const typed of ["member-", "member-1", "member-10"]) {
      fireEvent.change(idInput, { target: { value: typed } });
      const current = screen.getByLabelText("agent 1 id");
      expect(current).toBe(idInput);
      expect(idInput.isConnected).toBe(true);
      expect(document.activeElement).toBe(idInput);
    }
  });

  it("preserves newlines and commas in tool restrictions while typing and normalizes on save", async () => {
    getMock.mockResolvedValue({
      version: 1,
      agents: [
        {
          id: "member-1",
          name: "Member 1",
          command: "codex",
          systemPrompt: null,
          toolRestrictions: ["git"],
        },
      ],
    });
    saveMock.mockImplementation(async ({ settings }) => settings);

    renderPanel("default");

    const textarea = (await screen.findByLabelText(
      "agent 1 tool restrictions",
    )) as HTMLTextAreaElement;

    for (const raw of ["git", "git\n", "git\ncargo,", "git\ncargo, npm\n"]) {
      fireEvent.change(textarea, { target: { value: raw } });
      expect(textarea.value).toBe(raw);
    }

    fireEvent.click(screen.getByRole("button", { name: "save" }));

    await waitFor(() => {
      expect(saveMock).toHaveBeenCalledWith({
        cockpitId: "default",
        settings: {
          version: 1,
          agents: [
            {
              id: "member-1",
              name: "Member 1",
              command: "codex",
              systemPrompt: null,
              toolRestrictions: ["git", "cargo", "npm"],
            },
          ],
        },
      });
    });
  });

  it("protects dirty unsaved edits during background refetch and resets on reload", async () => {
    let serverDoc: AgentSettingsDocument = {
      version: 1,
      agents: [
        {
          id: "member-1",
          name: "Member 1",
          command: "codex",
          systemPrompt: null,
          toolRestrictions: ["git"],
        },
      ],
    };
    getMock.mockImplementation(async () => structuredClone(serverDoc));

    const { client } = renderPanel("default");

    const idInput = (await screen.findByLabelText(
      "agent 1 id",
    )) as HTMLInputElement;
    fireEvent.change(idInput, { target: { value: "local-dirty-id" } });
    expect(idInput.value).toBe("local-dirty-id");

    serverDoc = {
      version: 2,
      agents: [
        {
          id: "server-updated-id",
          name: "Server Member",
          command: "claude",
          systemPrompt: null,
          toolRestrictions: ["cargo"],
        },
      ],
    };

    await client.invalidateQueries({ queryKey: ["agentSettings", "default"] });
    await waitFor(() => expect(getMock).toHaveBeenCalledTimes(2));
    expect(
      (screen.getByLabelText("agent 1 id") as HTMLInputElement).value,
    ).toBe("local-dirty-id");

    fireEvent.click(screen.getByRole("button", { name: "reload" }));
    await screen.findByDisplayValue("server-updated-id");
  });

  it("allows adding and removing agent rows and shows backend error on load failure", async () => {
    getMock.mockResolvedValue({ version: 1, agents: [] });
    saveMock.mockImplementation(async ({ settings }) => settings);

    const view = renderPanel("default");

    await waitFor(() => expect(getMock).toHaveBeenCalledTimes(1));
    await screen.findByText("agents: 0");
    fireEvent.click(screen.getByRole("button", { name: "add agent" }));

    fireEvent.change(await screen.findByLabelText("agent 1 id"), {
      target: { value: "agent-1" },
    });
    fireEvent.change(screen.getByLabelText("agent 1 name"), {
      target: { value: "Member A" },
    });

    fireEvent.click(screen.getByRole("button", { name: "save" }));
    await waitFor(() => expect(saveMock).toHaveBeenCalledTimes(1));

    const row = screen.getByText("agent 1").closest("article") as HTMLElement;
    fireEvent.click(within(row).getByRole("button", { name: "remove" }));
    expect(screen.queryByText("agent 1")).toBeNull();

    view.unmount();
    cleanup();

    getMock.mockReset();
    getMock.mockRejectedValueOnce(new Error("load failed"));
    renderPanel("broken");
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toContain("load failed");
  });
});
