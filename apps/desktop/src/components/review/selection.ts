import type { ReviewPart, ReviewStyle, SourceRange, SourceSummary } from "@/lib/reviewIpc";

// The source store retains per-slide reader navigation after preparing an
// AI outline. Manual ranges and genuine local sections are still selectable.
export function outlineChapters(row: SourceSummary) {
  const local = row.chapters.filter((ch) => ch.origin === "local");
  if (local.length === row.pageCount && local.every((ch) => ch.startPage === ch.endPage)) {
    return row.chapters.filter((ch) => ch.origin !== "local");
  }
  return row.chapters;
}

export function hasBitWidthMismatch(page?: SourceSummary["pages"][number]) {
  return !!page?.recognized && page.warnings.includes("bit_width_mismatch");
}

// A vector warning means the text layer was read, not that a vision request
// failed. A returned result can still carry separate warnings to check.
export function partialLabel(page?: SourceSummary["pages"][number]) {
  if (page?.state === "partial") {
    if (page.recognized) return "readCheck";
    if (page.warnings.includes("vector_graphics") &&
      page.warnings.every((w) => ["vector_graphics", "pdf_page_render", "page_render"].includes(w)))
      return "vectorRead";
  }
  return "partial";
}

export function pageRanges(pages: readonly number[]) {
  const spans: { from: number; to: number }[] = [];
  for (const n of [...new Set(pages)].sort((a, b) => a - b)) {
    const last = spans.at(-1);
    if (last && last.to + 1 === n) last.to = n;
    else spans.push({ from: n, to: n });
  }
  return spans.map(({ from, to }) => (from === to ? String(from) : from + "–" + to)).join(", ");
}

export const styles = ["layered", "primer", "cram", "exam"] as const;

export function intersection(a: SourceRange, b: SourceRange) {
  if (a.materialId !== b.materialId || a.revision !== b.revision) return;
  const startPage = Math.max(a.startPage, b.startPage);
  const endPage = Math.min(a.endPage, b.endPage);
  if (startPage <= endPage) return { ...a, startPage, endPage };
}

export function covered(parts: ReviewPart[], target: SourceRange) {
  let remaining = target.endPage - target.startPage + 1;
  for (const part of parts) {
    const overlap = intersection(part.range, target);
    if (overlap) remaining -= overlap.endPage - overlap.startPage + 1;
  }
  return remaining === 0;
}

export function subtract(a: SourceRange, b: SourceRange): SourceRange[] {
  if (
    a.materialId !== b.materialId ||
    a.revision !== b.revision ||
    a.endPage < b.startPage ||
    a.startPage > b.endPage
  )
    return [a];
  const result: SourceRange[] = [];
  if (a.startPage < b.startPage) result.push({ ...a, endPage: b.startPage - 1 });
  if (a.endPage > b.endPage) result.push({ ...a, startPage: b.endPage + 1 });
  return result;
}

export function orderParts(parts: ReviewPart[], materialIds: string[]) {
  const order = new Map(materialIds.map((id, index) => [id, index]));
  const result: ReviewPart[] = [];
  for (const part of [...parts].sort(
    ({ range: a }, { range: b }) =>
      (order.get(a.materialId) ?? Infinity) - (order.get(b.materialId) ?? Infinity) ||
      a.startPage - b.startPage,
  )) {
    const prev = result.at(-1);
    const next = part.range;
    if (
      prev &&
      prev.range.materialId === next.materialId &&
      prev.range.revision === next.revision &&
      prev.style === part.style &&
      prev.range.endPage + 1 === next.startPage
    ) {
      result[result.length - 1] = { ...prev, range: { ...prev.range, endPage: next.endPage } };
    } else result.push(part);
  }
  return result;
}

// The editor validates page bounds before substituting a single range.
export function replaceRange(
  parts: ReviewPart[],
  range: SourceRange,
  style: ReviewStyle | null,
  materialIds: string[],
) {
  const remaining = parts.flatMap((part) =>
    subtract(part.range, range).map((range) => ({ ...part, range })),
  );
  if (style) remaining.push({ range, style });
  return orderParts(remaining, materialIds);
}

// A style override changes only selected pages, including disconnected runs.
export function restyleSelected(
  parts: ReviewPart[],
  target: SourceRange,
  style: ReviewStyle,
  materialIds: string[],
) {
  const result = parts.flatMap((part) => {
    const range = intersection(part.range, target);
    if (!range || part.style === style) return [part];
    return [...subtract(part.range, target).map((range) => ({ ...part, range })), { range, style }];
  });
  return orderParts(result, materialIds);
}

// Filling gaps must not overwrite a more specific chapter or page style.
export function addMissing(
  parts: ReviewPart[],
  target: SourceRange,
  style: ReviewStyle,
  materialIds: string[],
) {
  const missing: ReviewPart[] = [];
  let startPage = target.startPage;
  for (const part of orderParts(parts, materialIds)) {
    const overlap = intersection(part.range, target);
    if (!overlap) continue;
    if (startPage < overlap.startPage)
      missing.push({ range: { ...target, startPage, endPage: overlap.startPage - 1 }, style });
    startPage = overlap.endPage + 1;
  }
  if (startPage <= target.endPage) missing.push({ range: { ...target, startPage }, style });
  return orderParts([...parts, ...missing], materialIds);
}

export function whole({ materialId, revision, pageCount }: SourceSummary): SourceRange {
  return { materialId, revision, startPage: 1, endPage: pageCount };
}
export function readable(source: SourceSummary, range = whole(source)) {
  return source.pages
    .slice(range.startPage - 1, range.endPage)
    .filter((p) => p.state === "ready" || p.state === "partial").length;
}
