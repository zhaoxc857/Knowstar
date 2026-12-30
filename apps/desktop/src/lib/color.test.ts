import { describe, expect, it } from "vitest";
import { contrastInk, hexToHsv, hsvToHex, isHex, mixHex, type Hex } from "./color";

describe("paper colors", () => {
  it("round trips RGB primaries, grayscale and arbitrary colors without rounding drift", () => {
    for (const hex of ["#000000", "#ffffff", "#777777", "#ff0000", "#00ff00", "#0000ff",
      "#ff33aa", "#011afe", "#a0e889", "#ff00ff", "#fefffe"] satisfies Hex[]) {
      expect(hsvToHex(hexToHsv(hex))).toBe(hex);
    }
    expect(hexToHsv("#808080", 280).h).toBe(280);
    expect(hsvToHex({ h: 360, s: 1, v: 1 })).toBe("#ff0000");
  });

  it("preserves the original light and dark preset tints and chooses ink on either side of mid-gray", () => {
    expect(mixHex("#ffda61", "#ffffff", 0.31)).toBe("#fff4ce");
    expect(mixHex("#ffda61", "#201f1e", 0.18)).toBe("#48412a");
    expect(contrastInk("#757575")).toBe("#ffffff");
    expect(contrastInk("#777777")).toBe("#000000");
  });

  it("accepts only opaque six-digit hex colors from local preferences", () => {
    expect(isHex("#b0E001")).toBe(true);
    for (const input of [null, {}, ["#fffaaa"], 7, "blue", "#fff", "#11223344", "#abcdeh", "url(test)"]) {
      expect(isHex(input)).toBe(false);
    }
  });
});
