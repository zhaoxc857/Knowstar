export type PaperPdfBadgeState = "ready" | "parsing" | "metadata_only";

export interface PaperBylineMeta {
  authors?: readonly string[] | null;
  venue?: string | null;
  year?: number | null;
}

export interface PaperPdfStatusMeta {
  materialId?: string | null;
  materialParseStatus?: string | null;
}

export function sanitizeHttpPaperUrl(url: string | null | undefined): string | null {
  if (!url) {
    return null;
  }
  const trimmed = url.trim();
  if (!trimmed) {
    return null;
  }
  for (let i = 0; i < trimmed.length; i += 1) {
    const code = trimmed.charCodeAt(i);
    if (code <= 0x20 || code === 0x7f) {
      return null;
    }
  }
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
      return null;
    }
    if (parsed.username || parsed.password || !parsed.hostname) {
      return null;
    }
    return parsed.toString();
  } catch {
    return null;
  }
}

export function formatPaperAuthors(
  authors: readonly string[] | null | undefined,
  maxAuthors = 4,
  overflowSuffix = "",
): string {
  if (!authors || authors.length === 0) {
    return "";
  }
  const cleaned = authors.map((a) => a.trim()).filter(Boolean);
  if (cleaned.length === 0) {
    return "";
  }
  const cap = Math.max(1, Math.floor(maxAuthors));
  if (cleaned.length <= cap) {
    return cleaned.join(", ");
  }
  return `${cleaned.slice(0, cap).join(", ")}${overflowSuffix}`;
}

export function formatPaperByline(
  meta: PaperBylineMeta,
  maxAuthors = 4,
  overflowSuffix = "",
): string {
  const authorText = formatPaperAuthors(meta.authors, maxAuthors, overflowSuffix);
  const venueText = meta.venue?.trim() || null;
  const yearText =
    typeof meta.year === "number" && Number.isFinite(meta.year) && meta.year > 0
      ? String(meta.year)
      : null;

  return [authorText || null, venueText, yearText].filter(Boolean).join(" · ");
}

export function getPaperPdfBadgeState(
  paper: PaperPdfStatusMeta | null | undefined,
): PaperPdfBadgeState {
  if (!paper?.materialId) {
    return "metadata_only";
  }
  return paper.materialParseStatus === "ready" ? "ready" : "parsing";
}
