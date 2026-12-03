export type BboxTuple = [number, number, number, number];

export interface CssRect {
  left: number;
  top: number;
  width: number;
  height: number;
}

function isValidBox(box: unknown): box is BboxTuple {
  if (!Array.isArray(box) || box.length !== 4) return false;
  const [x0, y0, x1, y1] = box;
  return (
    typeof x0 === "number" &&
    typeof y0 === "number" &&
    typeof x1 === "number" &&
    typeof y1 === "number" &&
    Number.isFinite(x0) &&
    Number.isFinite(y0) &&
    Number.isFinite(x1) &&
    Number.isFinite(y1) &&
    x1 > x0 &&
    y1 > y0
  );
}

/**
 * Safely parses `bbox_json` (`[{"page": N, "bbox": [x0, y0, x1, y1]}]` or bare `[x0, y0, x1, y1]`)
 * for a target 1-based page.
 */
export function parseChunkBboxes(
  bboxJson: string | null | undefined,
  page: number,
): BboxTuple[] {
  if (!bboxJson || !bboxJson.trim()) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(bboxJson);
  } catch {
    return [];
  }

  if (isValidBox(parsed)) {
    return [parsed];
  }

  if (!Array.isArray(parsed)) return [];

  const boxes: BboxTuple[] = [];
  for (const item of parsed) {
    if (isValidBox(item)) {
      boxes.push(item);
      continue;
    }
    if (item && typeof item === "object" && "bbox" in item) {
      const entry = item as { page?: unknown; bbox?: unknown };
      if (
        entry.page !== undefined &&
        entry.page !== null &&
        Number(entry.page) !== page
      ) {
        continue;
      }
      if (isValidBox(entry.bbox)) {
        boxes.push(entry.bbox);
      }
    }
  }
  return boxes;
}

/**
 * Converts PDF-point boxes (72 DPI top-left origin) OR normalized `[0..1]` boxes
 * into clamped CSS pixel rectangles matching the rendered canvas viewport.
 */
export function bboxesToCssRects(
  boxes: BboxTuple[],
  viewportWidth: number,
  viewportHeight: number,
  zoom: number,
): CssRect[] {
  if (viewportWidth <= 0 || viewportHeight <= 0 || zoom <= 0) return [];

  const rects: CssRect[] = [];
  for (const [x0, y0, x1, y1] of boxes) {
    const isNormalized = x0 >= 0 && y0 >= 0 && x1 <= 1 && y1 <= 1;
    const rawLeft = isNormalized ? x0 * viewportWidth : x0 * zoom;
    const rawTop = isNormalized ? y0 * viewportHeight : y0 * zoom;
    const rawRight = isNormalized ? x1 * viewportWidth : x1 * zoom;
    const rawBottom = isNormalized ? y1 * viewportHeight : y1 * zoom;

    const left = Math.max(0, Math.min(viewportWidth, rawLeft));
    const top = Math.max(0, Math.min(viewportHeight, rawTop));
    const right = Math.max(0, Math.min(viewportWidth, rawRight));
    const bottom = Math.max(0, Math.min(viewportHeight, rawBottom));

    const width = right - left;
    const height = bottom - top;
    if (width > 0 && height > 0) {
      rects.push({ left, top, width, height });
    }
  }
  return rects;
}
