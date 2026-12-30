export type ReportMode = "week" | "month" | "year" | "custom";
export type ReportRange = { from: string; to: string };
export const FIRST_DAY = "1900-01-01";

const iso = (date: Date) => date.toISOString().slice(0, 10);
function valid(day: string, today: string) {
  return /^\d{4}-\d{2}-\d{2}$/.test(day) && day >= FIRST_DAY && day <= today
    && Number.isFinite(Date.parse(day)) && iso(new Date(day)) === day;
}

// UTC represents only the civil labels. All interval durations come from SQLite.
export function adjacentPeriod(mode: Exclude<ReportMode, "custom">, day: string, direction: number) {
  const date = new Date(day);
  if (mode === "week") date.setUTCDate(date.getUTCDate() - (date.getUTCDay() + 6) % 7 + direction * 7);
  if (mode === "month") date.setUTCMonth(date.getUTCMonth() + direction, 1);
  if (mode === "year") date.setUTCFullYear(date.getUTCFullYear() + direction, 0, 1);
  return iso(date);
}

export function reportRange(mode: ReportMode, anchor: string, today: string, custom: ReportRange): ReportRange | null {
  if (mode === "custom") {
    const { from, to } = custom;
    if (!valid(from, today) || !valid(to, today) || to < from) return null;
    const last = new Date(from);
    last.setUTCDate(last.getUTCDate() + 365);
    return iso(last) < to ? null : custom;
  }
  if (!valid(anchor, today)) return null;
  const from = adjacentPeriod(mode, anchor, 0);
  const end = new Date(adjacentPeriod(mode, anchor, 1));
  end.setUTCDate(end.getUTCDate() - 1);
  return { from, to: iso(end) < today ? iso(end) : today };
}
