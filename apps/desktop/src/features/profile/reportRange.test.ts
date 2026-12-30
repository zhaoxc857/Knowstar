import { describe, expect, it } from "vitest";
import { adjacentPeriod, reportRange } from "./reportRange";

describe("study report periods", () => {
  const today = "2025-01-01";
  const wholeYear = { from: "2024-01-01", to: "2024-12-31" };

  it("uses calendar weeks starting Monday across years and clips unfinished periods to today", () => {
    expect(reportRange("week", today, today, wholeYear)).toEqual({ from: "2024-12-30", to: today });
    expect(reportRange("week", "2024-03-10", today, wholeYear))
      .toEqual({ from: "2024-03-04", to: "2024-03-10" });
    expect(reportRange("year", today, today, wholeYear)).toEqual({ from: today, to: today });
  });

  it("handles leap months and never overflows the next month or leap year", () => {
    expect(reportRange("month", "2024-02-29", today, wholeYear))
      .toEqual({ from: "2024-02-01", to: "2024-02-29" });
    expect(reportRange("year", "2024-02-29", today, wholeYear)).toEqual(wholeYear);
    expect(adjacentPeriod("month", "2024-03-31", -1)).toBe("2024-02-01");
    expect(adjacentPeriod("year", "2024-02-29", 1)).toBe("2025-01-01");
    expect(adjacentPeriod("week", "2024-12-29", 1)).toBe("2024-12-30");
  });

  it("allows 366 inclusive civil days and blocks invalid ranges before querying or exporting", () => {
    expect(reportRange("custom", today, today, wholeYear)).toEqual(wholeYear);
    for (const custom of [
      { from: "2024-01-01", to: today }, { from: "2024-02-31", to: today },
      { from: "2024-12-29", to: "2025-01-02" }, { from: today, to: "2024-12-31" },
      { from: "", to: "" }, { from: "1899-12-31", to: "1900-01-01" },
    ]) expect(reportRange("custom", today, today, custom)).toBeNull();
    expect(reportRange("week", "", today, wholeYear)).toBeNull();
  });
});
