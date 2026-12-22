type PayloadParser = {
  fail: (message: string) => never;
  asRecord: (value: unknown, path: string) => Record<string, unknown>;
  asArray: (value: unknown, path: string) => unknown[];
  asString: (value: unknown, path: string) => string;
  asStringOrNull: (value: unknown, path: string) => string | null;
  asBoolean: (value: unknown, path: string) => boolean;
  asNumber: (value: unknown, path: string) => number;
};

export function createPayloadParser(contextLabel: string): PayloadParser {
  function fail(message: string): never {
    throw new Error(`${contextLabel}: ${message}`);
  }

  function asRecord(value: unknown, path: string): Record<string, unknown> {
    if (!value || typeof value !== "object" || Array.isArray(value)) {
      return fail(`${path} must be object`);
    }
    return value as Record<string, unknown>;
  }

  function asArray(value: unknown, path: string): unknown[] {
    if (!Array.isArray(value)) {
      return fail(`${path} must be array`);
    }
    return value;
  }

  function asString(value: unknown, path: string): string {
    if (typeof value !== "string") {
      return fail(`${path} must be string`);
    }
    return value;
  }

  function asStringOrNull(value: unknown, path: string): string | null {
    if (value === null) {
      return null;
    }
    return asString(value, path);
  }

  function asBoolean(value: unknown, path: string): boolean {
    if (typeof value !== "boolean") {
      return fail(`${path} must be boolean`);
    }
    return value;
  }

  function asNumber(value: unknown, path: string): number {
    if (typeof value !== "number" || !Number.isFinite(value)) {
      return fail(`${path} must be finite number`);
    }
    return value;
  }

  return {
    fail,
    asRecord,
    asArray,
    asString,
    asStringOrNull,
    asBoolean,
    asNumber,
  };
}
