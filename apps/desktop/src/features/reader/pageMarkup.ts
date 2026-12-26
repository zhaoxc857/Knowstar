import type { AnnotationColor, MaterialAnnotation } from "@/lib/materialAnnotationsIpc";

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

export const MARKUP_COLORS: Record<AnnotationColor, string> = {
  amber: "#f59e0b",
  emerald: "#059669",
  sky: "#1676db",
  rose: "#e33353",
};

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
