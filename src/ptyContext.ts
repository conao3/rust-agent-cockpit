export function resolvePtyCreateContext(search: string) {
  const params = new URLSearchParams(search);
  function firstNonEmpty(...values: Array<string | null>): string | undefined {
    for (const value of values) {
      if (value) {
        const trimmed = value.trim();
        if (trimmed.length > 0) {
          return trimmed;
        }
      }
    }
    return undefined;
  }
  return {
    cwd: firstNonEmpty(params.get("cwd")),
    taskId: firstNonEmpty(
      params.get("pty"),
      params.get("task_id"),
      params.get("taskId"),
    ),
    member: firstNonEmpty(params.get("agent"), params.get("member")),
  };
}
