import { describe, expect, it } from "vitest";
import {
  mergeNodeActivities,
  parseNodeActivity,
  type NodeActivity,
} from "./nodeActivityApi";

const running = {
  cockpitId: "default",
  nodeId: "leader",
  ptyId: "1",
  state: "running",
  ended: false,
  exitCode: null,
  updatedAtMs: 10,
} satisfies NodeActivity;

describe("nodeActivityApi", () => {
  it("parses a payload and rejects unknown states", () => {
    expect(parseNodeActivity({ ...running, exitCode: 0 })).toEqual({
      ...running,
      exitCode: 0,
    });
    expect(() => parseNodeActivity({ ...running, state: "idle" })).toThrow(
      "node activity invalid: root.state must be one of",
    );
  });

  it("keeps the latest activity of each node", () => {
    const waiting: NodeActivity = {
      ...running,
      state: "input_wait",
      updatedAtMs: 20,
    };
    const other: NodeActivity = { ...running, nodeId: "member-a" };

    expect(mergeNodeActivities([running], [waiting, other])).toEqual([
      waiting,
      other,
    ]);
    expect(mergeNodeActivities([waiting], [running])).toEqual([waiting]);
    expect(
      mergeNodeActivities([running], [{ ...running, state: "error" }])[0].state,
    ).toBe("error");
  });
});
