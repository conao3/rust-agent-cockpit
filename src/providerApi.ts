import { invoke } from "@tauri-apps/api/core";
import { createPayloadParser } from "./parse";

const { asArray, asRecord, asString, asNumber, asOneOf, asStringOrNull, fail } =
  createPayloadParser("provider response invalid");

function parseSample(value: unknown) {
  const row = asRecord(value, "sample");
  const remaining = asNumber(row.remaining, "remaining");
  if (remaining < 0 || remaining > 100) fail("invalid quota");
  const provider = asString(row.provider, "provider");
  const binary = asString(row.binary, "binary");
  const period = asString(row.period, "period");
  return {
    key: JSON.stringify([provider, binary, period]),
    provider,
    binary,
    remaining,
    label: asString(row.label, "label"),
    observed: Date.parse(asString(row.observed, "observed")),
    start: Date.parse(asStringOrNull(row.start, "start") ?? ""),
    reset: Date.parse(asStringOrNull(row.reset, "reset") ?? ""),
  };
}

type Sample = ReturnType<typeof parseSample>;

function meter(current: Sample, previous?: Sample) {
  const comparable =
    previous &&
    previous.remaining >= current.remaining &&
    Object.is(previous.reset, current.reset) &&
    Object.is(previous.start, current.start);
  const start = comparable ? previous.observed : current.start;
  const spent = (comparable ? previous.remaining : 100) - current.remaining;
  const rate =
    start < current.observed
      ? (spent * 3600000) / (current.observed - start)
      : null;
  const hoursLeft = (current.reset - current.observed) / 3600000;
  const warning = rate !== null && rate * hoursLeft > current.remaining;
  return { ...current, rate, warning };
}

function meters(samples: unknown[]) {
  const latest = new Map<string, Sample>();
  const previous = new Map<string, Sample>();
  for (const sample of samples
    .map(parseSample)
    .filter((s) => Number.isFinite(s.observed))
    .sort((a, b) => a.observed - b.observed)) {
    const last = latest.get(sample.key);
    if (last && last.observed < sample.observed) previous.set(sample.key, last);
    latest.set(sample.key, sample);
  }
  return Array.from(latest.values(), (s) => meter(s, previous.get(s.key)));
}

export async function providerSnapshot(sessionId: string | null) {
  const root = asRecord(
    await invoke<unknown>("provider_snapshot", { req: { sessionId } }),
    "root",
  );
  return {
    meters: meters(asArray(root.samples, "samples")),
    sessions: asArray(root.sessions, "sessions").map((value) => {
      const session = asRecord(value, "session");
      return {
        id: asString(session.id, "id"),
        cwd: asString(session.cwd, "cwd"),
        pid: asNumber(session.pid, "pid"),
        status: asOneOf(
          session.status,
          ["running", "stale", "unknown"],
          "status",
        ),
      };
    }),
    events: asArray(root.events, "events").map((event) =>
      asString(event, "event"),
    ),
  };
}
