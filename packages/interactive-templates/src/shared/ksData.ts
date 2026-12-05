export function readKsData<T extends object>(fallback: T, validator?: (raw: Record<string, unknown>) => boolean): T {
  if (typeof document === "undefined") {
    return fallback;
  }

  const el = document.getElementById("ks-data");
  if (!el) {
    return fallback;
  }

  const rawText = el.textContent?.trim() ?? "";
  if (!rawText || rawText === "{}") {
    return fallback;
  }

  try {
    const parsed: unknown = JSON.parse(rawText);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return fallback;
    }
    const record = parsed as Record<string, unknown>;
    if (Object.keys(record).length === 0) {
      return fallback;
    }
    if (validator && !validator(record)) {
      return fallback;
    }
    return { ...fallback, ...record } as T;
  } catch {
    return fallback;
  }
}
