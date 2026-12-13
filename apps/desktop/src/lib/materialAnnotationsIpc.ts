/**
 * Typed Tauri IPC wrappers for KnowStar P0-2 Material Annotations
 * (persistent multi-color highlights, margin notes, and page bookmarks)
 * plus `ks-material://` HTTP 206 Range streaming URL helpers.
 * Keep in sync with `src-tauri/src/materials/annotations.rs`.
 */
import { invoke } from "@tauri-apps/api/core";

export type AnnotationKind = "highlight" | "note" | "bookmark";

export type AnnotationColor = "amber" | "emerald" | "sky" | "rose";

export const ANNOTATION_COLORS: readonly AnnotationColor[] = [
  "amber",
  "emerald",
  "sky",
  "rose",
] as const;

export interface NormalizedRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface MaterialAnnotation {
  id: string;
  materialId: string;
  page: number;
  kind: AnnotationKind;
  color: string;
  quoteText: string;
  noteText: string;
  rectsJson: string | null;
  createdAt: number;
  updatedAt: number;
}

export interface MaterialAnnotationCreateInput {
  materialId: string;
  page: number;
  kind: AnnotationKind;
  color?: AnnotationColor | null;
  quoteText?: string | null;
  noteText?: string | null;
  rectsJson?: string | null;
}

export interface MaterialAnnotationUpdateInput {
  id: string;
  color?: AnnotationColor | null;
  quoteText?: string | null;
  noteText?: string | null;
  rectsJson?: string | null;
  page?: number | null;
}

export function normalizeAnnotationColor(raw: string | null | undefined): AnnotationColor {
  const lower = (raw ?? "").trim().toLowerCase();
  if (lower === "emerald" || lower === "sky" || lower === "rose" || lower === "amber") {
    return lower;
  }
  return "amber";
}

export function parseAnnotationRects(rectsJson: string | null | undefined): NormalizedRect[] {
  if (!rectsJson || !rectsJson.trim()) return [];
  let parsed: unknown;
  try {
    parsed = JSON.parse(rectsJson);
  } catch {
    return [];
  }
  if (!Array.isArray(parsed)) return [];

  const rects: NormalizedRect[] = [];
  for (const item of parsed) {
    if (Array.isArray(item) && item.length === 4) {
      const [x0, y0, x1, y1] = item;
      if (
        typeof x0 === "number" &&
        typeof y0 === "number" &&
        typeof x1 === "number" &&
        typeof y1 === "number" &&
        Number.isFinite(x0) &&
        Number.isFinite(y0) &&
        Number.isFinite(x1) &&
        Number.isFinite(y1) &&
        x1 > x0 &&
        y1 > y0 &&
        x0 >= 0 &&
        y0 >= 0 &&
        x1 <= 1.001 &&
        y1 <= 1.001
      ) {
        rects.push({
          x: Math.max(0, Math.min(1, x0)),
          y: Math.max(0, Math.min(1, y0)),
          width: Math.max(0, Math.min(1, x1 - x0)),
          height: Math.max(0, Math.min(1, y1 - y0)),
        });
      }
      continue;
    }

    if (item && typeof item === "object") {
      const rec = item as { x?: unknown; y?: unknown; width?: unknown; height?: unknown; w?: unknown; h?: unknown };
      const x = rec.x;
      const y = rec.y;
      const width = rec.width ?? rec.w;
      const height = rec.height ?? rec.h;
      if (
        typeof x === "number" &&
        typeof y === "number" &&
        typeof width === "number" &&
        typeof height === "number" &&
        Number.isFinite(x) &&
        Number.isFinite(y) &&
        Number.isFinite(width) &&
        Number.isFinite(height) &&
        width > 0 &&
        height > 0 &&
        x >= 0 &&
        y >= 0 &&
        x + width <= 1.002 &&
        y + height <= 1.002
      ) {
        rects.push({
          x: Math.max(0, Math.min(1, x)),
          y: Math.max(0, Math.min(1, y)),
          width: Math.max(0, Math.min(1, width)),
          height: Math.max(0, Math.min(1, height)),
        });
      }
    }
  }
  return rects;
}

/**
 * Builds the `ks-material://` HTTP 206 Range streaming URL for a stored material.
 * On Windows WebView2 (or http://tauri.localhost), Tauri maps custom schemes to
 * `http://<scheme>.localhost/...`.
 */
export function getKsMaterialUrl(materialId: string): string {
  const encodedId = encodeURIComponent(materialId);
  const isWindows = typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);
  const isHttpTauriLocalhost =
    typeof window !== "undefined" &&
    window.location?.protocol === "http:" &&
    window.location?.hostname === "tauri.localhost";
  if (isWindows || isHttpTauriLocalhost) {
    return `http://ks-material.localhost/file/${encodedId}`;
  }
  return `ks-material://localhost/file/${encodedId}`;
}

/**
 * Returns true when running inside a real Tauri WebView where custom URI schemes
 * (`ks-material://`) are handled natively. Returns false in jsdom / Vitest tests
 * so PDF loading transparently uses `api.materialReadBytes`.
 */
export function isTauriProtocolRuntime(): boolean {
  if (typeof window === "undefined") return false;
  if (typeof navigator !== "undefined" && /jsdom/i.test(navigator.userAgent)) {
    return false;
  }
  const win = window as unknown as {
    __TAURI_INTERNALS__?: { invoke?: unknown };
  };
  return typeof win.__TAURI_INTERNALS__?.invoke === "function";
}

export const materialAnnotationsApi = {
  list: (materialId: string) =>
    invoke<MaterialAnnotation[]>("material_annotations_list", { materialId }),

  create: (input: MaterialAnnotationCreateInput) =>
    invoke<MaterialAnnotation>("material_annotation_create", { input }),

  update: (input: MaterialAnnotationUpdateInput) =>
    invoke<MaterialAnnotation>("material_annotation_update", { input }),

  delete: (id: string) =>
    invoke<boolean>("material_annotation_delete", { id }),
};
