import { afterEach, describe, expect, it } from "vitest";
import { BENTO_WIDGET_IDS } from "@/stores/uiStyleStore";
import {
  adjustPlacement, arrangeHome, HOME_LAYOUT_KEY, readHomeLayout,
  type HomeLayout, type TileId,
} from "./homeWidgetLayout";

const empty: HomeLayout = { placements: [], opacity: {} };
const all: TileId[] = ["hero", ...BENTO_WIDGET_IDS];
const start = { left: 100, top: 120, width: 320, height: 200 };

describe("home widget layout", () => {
  afterEach(() => localStorage.removeItem(HOME_LAYOUT_KEY));

  it("recovers damaged preferences and keeps only valid, bounded entries", () => {
    localStorage.setItem(HOME_LAYOUT_KEY, "{bad");
    expect(readHomeLayout()).toEqual(empty);
    localStorage.setItem(HOME_LAYOUT_KEY, JSON.stringify({
      opacity: { todayTasks: 125, studyPlans: -5, pomodoro: "80", other: 30 },
      placements: [
        null, { id: "hero", ...start }, { id: "studyPlans", ...start, width: 0 },
        { id: "todayTasks", left: -1, top: -5, width: 2, height: 12 },
        { id: "todayTasks", ...start },
      ],
    }));
    expect(readHomeLayout()).toEqual({
      opacity: { todayTasks: 100, studyPlans: 0 },
      placements: [{ id: "todayTasks", left: 0, top: 0, width: 1, height: 80 }],
    });
  });

  it("frames search with progress and the timer on wide screens", () => {
    const tiles = arrangeHome(1100, all, {}, empty);
    const hero = tiles.find(tile => tile.id === "hero")!;
    const pulse = tiles.find(tile => tile.id === "todayPulse")!;
    const timer = tiles.find(tile => tile.id === "pomodoro")!;
    expect(pulse.left + pulse.width).toBeLessThan(hero.left);
    expect(hero.left + hero.width).toBeLessThan(timer.left);
    expect([pulse.top, hero.top, timer.top]).toEqual([0, 0, 0]);
  });

  it("bounds drag and resize, retains explicit sizes on moves and restores hidden widgets", () => {
    const small = adjustPlacement(empty, 1000, "todayTasks", start, "resize", -1000, -1000);
    const [tile] = arrangeHome(1000, ["todayTasks"], {}, small);
    expect(tile).toMatchObject({ left: 100, top: 120, width: 272, height: 80 });
    const moved = adjustPlacement(small, 1000, "todayTasks", tile, "move", 2000, -1000);
    localStorage.setItem(HOME_LAYOUT_KEY, JSON.stringify({ ...moved, opacity: { todayTasks: 62 } }));
    const saved = readHomeLayout();
    expect(saved.opacity.todayTasks).toBe(62);
    expect(saved.placements).toHaveLength(1);
    expect(arrangeHome(1000, [], {}, saved)).toEqual([]);
    expect(arrangeHome(1000, ["todayTasks"], { todayTasks: 350 }, saved)[0])
      .toMatchObject({ left: 728, top: 0, width: 272, height: 80 });

    const large = adjustPlacement(empty, 1000, "pomodoro", start, "resize", 2000, 2000);
    expect(arrangeHome(1000, ["pomodoro"], {}, large)[0])
      .toMatchObject({ left: 100, top: 120, width: 900, height: 1200 });
  });

  it("keeps a custom width and horizontal position after a vertical nudge in a narrow workspace", () => {
    const layout = adjustPlacement(empty, 1120, "todayTasks", start, "resize", -48, 0);
    const [constrained] = arrangeHome(375, ["todayTasks"], {}, layout);
    const adjusted = adjustPlacement(layout, 375, "todayTasks", constrained, "move", 0, 16);
    expect(arrangeHome(1120, ["todayTasks"], {}, adjusted)[0])
      .toMatchObject({ width: 272, left: start.left, top: start.top + 16 });
  });

  it.each([180, 375, 599, 600, 979, 980, 1120, 1600])(
    "fits all tiles without overlap after competing moves at %i px",
    area => {
      const moved = adjustPlacement(empty, 1120, "pomodoro", start, "move", 0, 0);
      const layout = adjustPlacement(moved, 1120, "studyPlans", start, "move", 0, 0);
      const heights = { studyPlans: 430, todayTasks: 301, hero: 281 };
      const tiles = arrangeHome(area, all, heights, layout);
      expect(tiles.map(tile => tile.id).sort()).toEqual([...all].sort());
      expect(tiles.find(tile => tile.id === "studyPlans")?.height).toBe(430);
      for (const [index, tile] of tiles.entries()) {
        expect(tile.left).toBeGreaterThanOrEqual(0);
        expect(tile.top).toBeGreaterThanOrEqual(0);
        expect(tile.left + tile.width).toBeLessThanOrEqual(area);
        for (const other of tiles.slice(0, index)) {
          expect(tile.left + tile.width <= other.left || other.left + other.width <= tile.left ||
            tile.top + tile.height <= other.top || other.top + other.height <= tile.top).toBe(true);
        }
      }
      expect(arrangeHome(1120, ["pomodoro"], { pomodoro: start.height }, layout)[0]).toMatchObject(start);
    },
  );
});
