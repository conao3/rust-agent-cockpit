import { invoke } from "@tauri-apps/api/core";
import { createPayloadParser } from "./parse";

export type AgentSettings = {
  id: string;
  name: string;
  command: string;
  systemPrompt: string | null;
  toolRestrictions: string[];
};

export type AgentSettingsDocument = {
  version: number;
  agents: AgentSettings[];
};

type AgentSettingsGetRequest = {
  cockpitId: string;
};

type AgentSettingsSaveRequest = {
  cockpitId: string;
  settings: AgentSettingsDocument;
};

const { fail, asRecord, asArray, asString, asStringOrNull } =
  createPayloadParser("agent settings response invalid");

function asStringList(value: unknown, path: string): string[] {
  return asArray(value, path).map((entry, index) =>
    asString(entry, `${path}[${index}]`),
  );
}

function parseAgentSettingsDocument(payload: unknown): AgentSettingsDocument {
  const root = asRecord(payload, "root");
  const version = root.version;
  if (
    typeof version !== "number" ||
    !Number.isFinite(version) ||
    version <= 0
  ) {
    return fail("root.version must be positive number");
  }
  const agents = asArray(root.agents, "root.agents");
  return {
    version: Math.floor(version),
    agents: agents.map((agent, index) => {
      const record = asRecord(agent, `root.agents[${index}]`);
      return {
        id: asString(record.id, `root.agents[${index}].id`),
        name: asString(record.name, `root.agents[${index}].name`),
        command: asString(record.command, `root.agents[${index}].command`),
        systemPrompt: asStringOrNull(
          record.systemPrompt,
          `root.agents[${index}].systemPrompt`,
        ),
        toolRestrictions: asStringList(
          record.toolRestrictions,
          `root.agents[${index}].toolRestrictions`,
        ),
      };
    }),
  };
}

export async function agentSettingsGet(
  req: AgentSettingsGetRequest,
): Promise<AgentSettingsDocument> {
  const payload = await invoke<unknown>("agent_settings_get", { req });
  return parseAgentSettingsDocument(payload);
}

export async function agentSettingsSave(
  req: AgentSettingsSaveRequest,
): Promise<AgentSettingsDocument> {
  const payload = await invoke<unknown>("agent_settings_save", { req });
  return parseAgentSettingsDocument(payload);
}
