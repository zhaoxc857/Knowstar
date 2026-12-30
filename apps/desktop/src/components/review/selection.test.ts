import { describe, expect, it } from "vitest";
import { replaceRange, restyleSelected, addMissing } from "./selection";
import type { ReviewPart, SourceRange } from "@/lib/reviewIpc";

const ids = ["beta", "alpha"];
const range = (
  startPage: number,
  endPage: number,
  materialId = "alpha",
  revision = "1",
): SourceRange => ({ materialId, revision, startPage, endPage });
const part = (start: number, end: number, materialId = "alpha"): ReviewPart => ({
  range: range(start, end, materialId),
  style: "layered",
});

describe("physical page selection", () => {
  it("restyles only selected intersections and fills gaps without overriding previous choices", () => {
    const parts = [part(1, 10), part(16, 20)];
    const next = restyleSelected(parts, range(8, 17), "exam", ids);
    expect(next.map((p) => [p.range.startPage, p.range.endPage, p.style])).toEqual([
      [1, 7, "layered"],
      [8, 10, "exam"],
      [16, 17, "exam"],
      [18, 20, "layered"],
    ]);
    expect(addMissing(next, range(1, 20), "primer", ids)).toEqual([
      ...next.slice(0, 2),
      { range: range(11, 15), style: "primer" },
      ...next.slice(2),
    ]);
    expect(restyleSelected(next, range(1, 20, "alpha", "2"), "cram", ids)).toEqual(next);
  });
  it("splits styled overrides, removes only the overlap and merges adjacent identical styles", () => {
    const middle = range(21, 34);
    const split = replaceRange([part(1, 50)], middle, "primer", ids);
    expect(split).toEqual([part(1, 20), { range: middle, style: "primer" }, part(35, 50)]);
    expect(replaceRange(split, middle, null, ids)).toEqual([part(1, 20), part(35, 50)]);
    expect(replaceRange(split, middle, "layered", ids)).toEqual([part(1, 50)]);
    expect(replaceRange(split, range(1, 50), null, ids)).toEqual([]);
  });
  it("orders by input file and does not subtract or merge different revisions", () => {
    const p = replaceRange([part(2, 4)], range(1, 2, "beta"), "layered", ids);
    expect(p).toEqual([part(1, 2, "beta"), part(2, 4)]);
    expect(replaceRange(p, range(2, 2, "alpha", "2"), null, ids)).toEqual(p);
    expect(replaceRange(p, range(5, 5, "alpha", "2"), "layered", ids)).toHaveLength(3);
  });
});
