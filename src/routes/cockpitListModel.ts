import { type CockpitDocument } from "../cockpitApi";

let cockpitSequence = 0;

function timestampToken(now: Date): string {
  const year = now.getFullYear();
  const month = String(now.getMonth() + 1).padStart(2, "0");
  const day = String(now.getDate()).padStart(2, "0");
  const hour = String(now.getHours()).padStart(2, "0");
  const minute = String(now.getMinutes()).padStart(2, "0");
  const second = String(now.getSeconds()).padStart(2, "0");
  const millisecond = String(now.getMilliseconds()).padStart(3, "0");
  return `${year}${month}${day}${hour}${minute}${second}${millisecond}`;
}

function nextUniqueSuffix(): string {
  cockpitSequence = (cockpitSequence + 1) % 1_679_616;
  const seqPart = cockpitSequence.toString(36).padStart(4, "0");
  const randPart = Math.floor(Math.random() * 1_679_616)
    .toString(36)
    .padStart(4, "0");
  return `${seqPart}${randPart}`;
}

export function buildNewCockpitDocument(now = new Date()): CockpitDocument {
  const id = `cockpit-${timestampToken(now)}-${nextUniqueSuffix()}`;
  return {
    id,
    title: `Cockpit ${now.toLocaleString()}`,
    cwd: `.wt/${id}`,
    taskId: null,
    member: null,
  };
}

export function filterCockpits(
  rows: CockpitDocument[],
  query: string,
): CockpitDocument[] {
  const terms = query.toLowerCase().split(/\s+/).filter(Boolean);
  if (terms.length === 0) return rows;

  return rows.filter((row) => {
    const fields = [row.id, row.title, row.cwd, row.taskId, row.member].map(
      (value) => (value ?? "").toLowerCase(),
    );
    return terms.every((term) => fields.some((field) => field.includes(term)));
  });
}
