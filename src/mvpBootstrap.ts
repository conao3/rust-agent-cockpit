type BootstrapValues = {
  taskId: string;
  member: string;
  cwd: string;
};

type CockpitBootstrapSearchParams = {
  pty?: string;
  agent?: string;
  cwd?: string;
};

function sanitize(value: string): string {
  return value.trim();
}

export function buildCockpitSearchParams(
  values: BootstrapValues,
): CockpitBootstrapSearchParams {
  const next: CockpitBootstrapSearchParams = {};
  const taskId = sanitize(values.taskId);
  const member = sanitize(values.member);
  const cwd = sanitize(values.cwd);
  if (taskId) {
    next.pty = taskId;
  }
  if (member) {
    next.agent = member;
  }
  if (cwd) {
    next.cwd = cwd;
  }
  return next;
}

export function buildCockpitSearch(values: BootstrapValues): string {
  const resolved = buildCockpitSearchParams(values);
  const params = new URLSearchParams();
  if (resolved.pty) {
    params.set("pty", resolved.pty);
  }
  if (resolved.agent) {
    params.set("agent", resolved.agent);
  }
  if (resolved.cwd) {
    params.set("cwd", resolved.cwd);
  }
  const query = params.toString();
  return query ? `?${query}` : "";
}
