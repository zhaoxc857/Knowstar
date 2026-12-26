import { isCustomColor, type AnnotationColor, type AnnotationPreset, type MaterialAnnotation } from "@/lib/materialAnnotationsIpc";

const DRAWING_TOOLS = ["pen", "marker", "line", "arrow", "rect", "ellipse", "text"] as const;
export type MarkupTool = (typeof DRAWING_TOOLS)[number] | "select" | "eraser";
export type PagePoint = [number, number];

// Coordinates are fractions of the page, independent of its current zoom and scroll offset.
// Stored in rectsJson alongside legacy selection highlights (arrays), never in the note text.
export interface PageMarkup {
  v: 1;
  tool: (typeof DRAWING_TOOLS)[number];
  width: 1 | 2 | 3;
  points: PagePoint[];
}

const MARKUP_COLORS: Record<AnnotationPreset, string> = {
  amber: "#f59e0b",
  emerald: "#059669",
  sky: "#1676db",
  rose: "#e33353",
};

export function annotationInk(color: AnnotationColor) {
  return isCustomColor(color) ? color : MARKUP_COLORS[color];
}

const MAX_POINTS = 4096;

export function parsePageMarkup(raw: string | null | undefined): PageMarkup | null {
  if (!raw || !raw.trimStart().startsWith("{")) return null;
  try {
    const mark = JSON.parse(raw) as PageMarkup;
    if (mark.v !== 1 || Object.keys(mark).length !== 4 ||
        !DRAWING_TOOLS.includes(mark.tool) || ![1, 2, 3].includes(mark.width)) return null;
    const { points, tool } = mark;
    if (!Array.isArray(points) || !points.length || points.length > MAX_POINTS) return null;
    if (tool !== "pen" && tool !== "marker" && points.length !== (tool === "text" ? 1 : 2)) return null;
    if (!points.every(p => Array.isArray(p) && p.length === 2 &&
      p.every(n => Number.isFinite(n) && n >= 0 && n <= 1))) return null;
    return mark;
  } catch {
    return null;
  }
}

// React Query retains unchanged records. Share their decoded paths between the sidebar
// and visible pages instead of reparsing the entire document on each new stroke.
const decoded = new WeakMap<MaterialAnnotation, PageMarkup | null>();

export function markupFor(item: MaterialAnnotation) {
  if (!decoded.has(item)) decoded.set(item, parsePageMarkup(item.rectsJson));
  return decoded.get(item) ?? null;
}

export function pagePoint(clientX: number, clientY: number, bounds: DOMRect): PagePoint {
  const unit = (n: number) => Math.round(Math.max(0, Math.min(1, n)) * 100000) / 100000;
  return [unit((clientX - bounds.left) / Math.max(1, bounds.width)),
    unit((clientY - bounds.top) / Math.max(1, bounds.height))];
}

export function extendStroke(mark: PageMarkup, end: PagePoint): PageMarkup {
  const { points, tool } = mark;
  const last = points[points.length - 1];
  if (last[0] === end[0] && last[1] === end[1]) return mark;
  if (tool !== "pen" && tool !== "marker") return { ...mark, points: [points[0], end] };
  // Downsample an exceptionally long continuous stroke instead of dropping its tail.
  const path = points.length < MAX_POINTS ? points : points.filter((_, i) => i % 2 === 0);
  return { ...mark, points: [...path, end] };
}

// Judge distance and angle on the displayed page, since x and y have different scales.
export function canStraighten(points: PagePoint[], bounds: DOMRect): boolean {
  const distance = (a: PagePoint, b: PagePoint) =>
    Math.hypot((a[0] - b[0]) * bounds.width, (a[1] - b[1]) * bounds.height);
  const span = distance(points[0], points.at(-1)!);
  if (span < 16) return false;
  // Ignore small tremors, but preserve handwriting that loops or doubles back.
  let previous = points[0];
  let length = 0;
  for (const point of points) {
    const step = distance(previous, point);
    if (step < 4) continue;
    length += step;
    if (length > span * 1.35) return false;
    previous = point;
  }
  return true;
}

export function straightStroke(mark: PageMarkup, end: PagePoint, bounds: DOMRect): PageMarkup {
  const start = mark.points[0];
  const dx = Math.abs(start[0] - end[0]) * bounds.width;
  const dy = Math.abs(start[1] - end[1]) * bounds.height;
  // Snap within about five degrees of either axis.
  const x = dx < dy * 0.085 ? start[0] : end[0];
  const y = dy < dx * 0.085 ? start[1] : end[1];
  return { ...mark, points: [start, [x, y]] };
}
