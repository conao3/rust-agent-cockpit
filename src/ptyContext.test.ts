import { describe, expect, it } from "vitest";
import type { CockpitNode } from "./cockpitApi";
import { resolveLaunchContext } from "./ptyContext";

function node(id: string, overrides: Partial<CockpitNode> = {}): CockpitNode {
  return {
    id,
    label: id,
    role: "member",
    position: { x: 0, y: 0 },
    agentId: null,
    cwd: null,
    taskId: null,
    member: null,
    ...overrides,
  };
}

const nodes = [
  node("member-a", { label: "Member A" }),
  node("lead", { role: "leader" }),
  node("n3", { member: "MemberB" }),
];

describe("resolveLaunchContext", () => {
  it.each([
    ["MemberA", "member-a"],
    ["MemberB", "n3"],
    ["unknown", "lead"],
  ])("gives the options for agent %s to node %s", (agent, nodeId) => {
    expect(
      resolveLaunchContext({ pty: "CON-28", agent, cwd: ".wt/con-28" }, nodes),
    ).toEqual({ nodeId, taskId: "CON-28", member: agent, cwd: ".wt/con-28" });
  });

  it("accepts aliases, ignores blank values, and defaults to the leader", () => {
    expect(
      resolveLaunchContext({ taskId: " CON-28 ", member: " ", cwd: "" }, nodes),
    ).toEqual({
      nodeId: "lead",
      taskId: "CON-28",
      member: undefined,
      cwd: undefined,
    });
  });

  it("returns null without options or nodes", () => {
    expect(resolveLaunchContext({}, nodes)).toBeNull();
    expect(resolveLaunchContext({ pty: "CON-28" }, [])).toBeNull();
  });
});
