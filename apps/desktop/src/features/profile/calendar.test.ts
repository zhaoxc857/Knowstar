import { describe, it, expect } from "vitest";
import { calendarDays, reportDay } from "./calendar";

describe("study calendar", () => {
  it("pads out Monday to Sunday without exposing adjacent years", () => {
    const ordinary = calendarDays(2025);
    expect(ordinary).toHaveLength(53 * 7);
    expect(ordinary.slice(0, 3)).toEqual(["", "", "2025-01-01"]);
    expect(ordinary.slice(-5)).toEqual(["2025-12-31", "", "", "", ""]);
    expect(ordinary.filter(Boolean)).toHaveLength(365);
    const leap = calendarDays(2012);
    expect(leap).toHaveLength(54 * 7);
    expect(leap[6]).toBe("2012-01-01");
    expect(leap[65]).toBe("2012-02-29");
    expect(leap[371]).toBe("2012-12-31");
    expect(leap.filter(Boolean)).toHaveLength(366);
  });

  it("uses report timezone when selecting the default year and day", () => {
    const now = Date.parse("2024-01-01T00:10:00Z");
    expect(reportDay("America/Los_Angeles", now)).toBe("2023-12-31");
    expect(reportDay("Asia/Shanghai", now)).toBe("2024-01-01");
  });
});
