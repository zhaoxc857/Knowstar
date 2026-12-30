import { BENTO_WIDGET_IDS, type BentoWidgetId } from "@/stores/uiStyleStore";

export const HOME_LAYOUT_KEY = "knowstar.home.widgets.v1";
export const DEFAULT_OPACITY = 75;
const GAP = 16;
const MAX_TOP = 4000;
const MAX_HEIGHT = 1200;

export type TileId = BentoWidgetId | "hero";
export type Frame = Pick<DOMRect, "left" | "top" | "width" | "height">;
export type Tile = Frame & { id: TileId };
export type Gesture = "move" | "resize";

// Horizontal coordinates include the gutter and are fractions of the workspace.
// An omitted height keeps a card responsive to changes in its content.
interface Placement {
  id: BentoWidgetId;
  left: number;
  top: number;
  width: number;
  height?: number;
}

export interface HomeLayout {
  placements: Placement[];
  opacity: Partial<Record<BentoWidgetId, number>>;
  widgetOpacity?: Partial<Record<BentoWidgetId, number>>;
}

export function readHomeLayout(): HomeLayout {
  const result: HomeLayout = { placements: [], opacity: {} };
  try {
    const raw = JSON.parse(localStorage.getItem(HOME_LAYOUT_KEY) ?? "null");
    for (const id of BENTO_WIDGET_IDS) {
      const value = raw?.opacity?.[id];
      if (Number.isFinite(value)) result.opacity[id] = clamp(value, 0, 100);
      const overall = raw?.widgetOpacity?.[id];
      if (Number.isFinite(overall)) {
        result.widgetOpacity ??= {};
        result.widgetOpacity[id] = clamp(overall, 10, 100);
      }
    }
    if (Array.isArray(raw?.placements)) {
      for (const item of raw.placements) {
        if (!BENTO_WIDGET_IDS.includes(item?.id) || result.placements.some(p => p.id === item.id)) continue;
        const { id, left, top, width, height } = item;
        if (![left, top, width].every(Number.isFinite) || width <= 0) continue;
        result.placements.push({
          id, left: clamp(left, 0, 1), top: clamp(top, 0, MAX_TOP), width: Math.min(1, width),
          height: Number.isFinite(height) ? clamp(height, 80, MAX_HEIGHT) : undefined,
        });
      }
    }
  } catch {
    // A damaged or unavailable WebView store should not prevent opening Home.
  }
  return result;
}

function clamp(value: number, min: number, max: number) {
  return Math.min(max, Math.max(min, value));
}

function minWidth(id: BentoWidgetId) {
  return id === "studyPlans" || id === "todayTasks" ? 272 : 204;
}

export function adjustPlacement(
  layout: HomeLayout, area: number, id: BentoWidgetId, start: Frame,
  gesture: Gesture, dx: number, dy: number,
): HomeLayout {
  const resize = gesture === "resize";
  const width = resize ? clamp(start.width + dx, minWidth(id), area - start.left) : start.width;
  const previous = layout.placements.find(item => item.id === id);
  // A temporarily narrow window may clamp both the width and the left edge.
  // Moving the card vertically must not turn those constraints into preferences.
  const item = {
    id,
    left: !dx && previous ? previous.left
      : (resize ? start.left : clamp(start.left + dx, 0, area - width)) / (area + GAP),
    top: resize ? start.top : clamp(start.top + dy, 0, MAX_TOP),
    width: (!resize || !dx) && previous ? previous.width : (width + GAP) / (area + GAP),
    height: resize ? clamp(start.height + dy, 80, MAX_HEIGHT) : previous?.height,
  };
  return { ...layout, placements: [item, ...layout.placements.filter(p => p.id !== id)] };
}

const right = (r: Frame) => r.left + r.width + GAP;
const below = (r: Frame) => r.top + r.height + GAP;

// Prefer a nearby free edge over covering another card or the search box.
// Only the user's own placements are persisted, never temporary displacement.
function fit(tile: Tile, placed: Tile[], area: number) {
  const free = (x: number, y: number) => placed.every(other =>
    x >= right(other) || x + tile.width + GAP <= other.left ||
    y >= below(other) || y + tile.height + GAP <= other.top);
  if (free(tile.left, tile.top)) return tile;

  const xs = [tile.left, 0, area - tile.width];
  const ys = [tile.top, 0];
  for (const other of placed) {
    xs.push(right(other), other.left - GAP - tile.width);
    ys.push(below(other), other.top - GAP - tile.height);
  }
  let best = Infinity;
  let next = tile;
  for (const top of ys) {
    for (const left of xs) {
      if (left < 0 || left + tile.width > area || top < 0) continue;
      const score = Math.abs(left - tile.left) + Math.abs(top - tile.top);
      if (score < best && free(left, top)) {
        best = score;
        next = { ...tile, left, top };
      }
    }
  }
  return next;
}

export function arrangeHome(
  area: number, visible: TileId[], heights: Partial<Record<TileId, number>>, layout: HomeLayout,
): Tile[] {
  function naturalHeight(id: TileId) {
    return heights[id] ?? (id === "hero" ? 232 : id === "pomodoro" ? 180 : 108);
  }
  const tiles: Tile[] = [];
  const automatic = new Set(visible);
  for (const p of layout.placements) {
    if (!automatic.delete(p.id)) continue;
    const width = clamp(Math.round(p.width * (area + GAP)) - GAP, minWidth(p.id), area);
    const left = Math.min(area - width, Math.round(p.left * (area + GAP)));
    const height = p.height ?? naturalHeight(p.id);
    tiles.push(fit({ id: p.id, left, top: p.top, width, height }, tiles, area));
  }

  // Default stacks frame the composer on wide windows and reflow beside a docked tutor.
  function stack(ids: TileId[], left: number, top: number, width: number) {
    for (const id of ids) {
      if (!automatic.has(id)) continue;
      const height = naturalHeight(id);
      const tile = fit({ id, left, top, width, height }, tiles, area);
      tiles.push(tile);
      top = below(tile);
    }
    return top;
  }

  const split = Math.floor((area - GAP) / 2);
  let top: number;
  // Without the progress stack, keep the composer centred and give tasks the first row.
  if (area >= 600 && !automatic.has("todayPulse") && !automatic.has("modelQuota") && automatic.has("hero")) {
    top = stack(["hero"], 0, 0, area);
    const left = stack(["todayTasks", "studyPlans", "libraryTelemetry"], 0, top, split);
    const right = stack(["pomodoro"], split + GAP, top, area - split - GAP);
    stack(["activePipeline"], left < right ? 0 : split + GAP, Math.min(left, right), left < right ? split : area - split - GAP);
    return tiles;
  }
  if (area >= 980) {
    const side = Math.round(area * 0.24);
    const flank = side + GAP;
    const centered = visible.some(id => id === "todayPulse" || id === "modelQuota" || id === "pomodoro");
    const inset = centered ? flank : 0;
    top = Math.max(
      stack(["hero"], inset, 0, area - 2 * inset),
      stack(["todayPulse", "modelQuota"], 0, 0, side),
      stack(["pomodoro"], area - side, 0, side),
    );
  } else if (area >= 600) {
    top = stack(["hero"], 0, 0, area);
    top = Math.max(
      stack(["todayPulse", "modelQuota"], 0, top, split),
      stack(["pomodoro"], split + GAP, top, area - split - GAP),
    );
  } else {
    stack(["hero", "todayPulse", "pomodoro", "todayTasks", "studyPlans", "libraryTelemetry", "modelQuota", "activePipeline"], 0, 0, area);
    return tiles;
  }
  stack(["todayTasks", "libraryTelemetry"], 0, top, split);
  stack(["studyPlans", "activePipeline"], split + GAP, top, area - split - GAP);
  return tiles;
}
