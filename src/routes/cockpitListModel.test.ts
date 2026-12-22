import * as fc from "fast-check";
import { describe, expect, it } from "vitest";
import { type CockpitDocument } from "../cockpitApi";
import { buildNewCockpitDocument, filterCockpits } from "./cockpitListModel";

const cockpitArb: fc.Arbitrary<CockpitDocument> = fc.record({
  id: fc.stringMatching(/^[A-Za-z0-9._-]{1,24}$/),
  title: fc.string({ minLength: 1, maxLength: 40 }),
  cwd: fc.string({ minLength: 1, maxLength: 40 }),
  taskId: fc.option(fc.string({ maxLength: 20 }), { nil: null }),
  member: fc.option(fc.string({ maxLength: 20 }), { nil: null }),
});

describe("cockpitListModel", () => {
  it("builds distinct valid cockpit IDs even for the same Date instance", () => {
    const now = new Date(2026, 2, 7, 10, 11, 12, 345);
    const first = buildNewCockpitDocument(now);
    const second = buildNewCockpitDocument(now);

    expect(first.id).toMatch(/^cockpit-20260307101112345-[a-z0-9]{8}$/);
    expect(second.id).toMatch(/^cockpit-20260307101112345-[a-z0-9]{8}$/);
    expect(first.id).not.toBe(second.id);
    expect(first.title).toContain("2026");
    expect(first.cwd).toBe(`.wt/${first.id}`);
    expect(first.taskId).toBeNull();
    expect(first.member).toBeNull();
  });

  it("filters cockpit rows by free text", () => {
    const rows = [
      {
        id: "cockpit-1",
        title: "Alpha",
        cwd: ".wt/cockpit-1",
        taskId: "CON-101",
        member: "MemberA",
      },
      {
        id: "cockpit-2",
        title: "Beta",
        cwd: ".wt/cockpit-2",
        taskId: null,
        member: null,
      },
    ];

    expect(filterCockpits(rows, "membera")).toEqual([rows[0]]);
    expect(filterCockpits(rows, "beta")).toEqual([rows[1]]);
    expect(filterCockpits(rows, "con-101")).toEqual([rows[0]]);
    expect(filterCockpits(rows, "  MEMBERA   alpha CON-101 ")).toEqual([
      rows[0],
    ]);
    expect(filterCockpits(rows, "alpha beta")).toEqual([]);
    expect(filterCockpits(rows, "   ")).toBe(rows);
  });

  it("satisfies filterCockpits invariants under arbitrary rows and queries", () => {
    fc.assert(
      fc.property(
        fc.array(cockpitArb, { maxLength: 20 }),
        fc.string(),
        (rows, query) => {
          const filtered = filterCockpits(rows, query);
          expect(filtered.length).toBeLessThanOrEqual(rows.length);

          const swappedCase = filterCockpits(rows, query.toUpperCase());
          expect(filtered).toEqual(swappedCase);

          if (query.trim().length === 0) {
            expect(filtered).toEqual(rows);
          }

          const reversedQuery = query
            .split(/\s+/)
            .filter(Boolean)
            .reverse()
            .join(" ");
          expect(filterCockpits(rows, reversedQuery)).toEqual(filtered);
        },
      ),
      { seed: 20261223, numRuns: 100 },
    );
  });
});
