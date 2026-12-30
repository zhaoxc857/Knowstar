import { readerShortcut } from "@/features/studyCapture/areas";
import {
  memo,
  useCallback,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type CSSProperties,
  type FormEvent,
} from "react";
import { createPortal } from "react-dom";
import { useQuery } from "@tanstack/react-query";
import {
  Bookmark,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  ChevronUp,
  FileText,
  Maximize2,
  MoveHorizontal,
  RotateCcw,
  ScrollText,
  Search,
  StickyNote,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import {
  isCustomColor,
  type AnnotationPreset,
  getKsMaterialUrl,
  isTauriProtocolRuntime,
  normalizeAnnotationColor,
  parseAnnotationRects,
  type AnnotationColor,
  type MaterialAnnotation,
  type NormalizedRect,
} from "@/lib/materialAnnotationsIpc";
import { loadPdfDocument, type PdfDocumentProxy, type PdfRenderTask } from "@/lib/pdf";
import { cn } from "@/lib/utils";
import { bboxesToCssRects, parseChunkBboxes } from "./citationUtils";
import { AnnotationColorPicker } from "./AnnotationColorPicker";
import { MarkupToggle, MarkupToolbar } from "./MarkupToolbar";
import { PageMarkupLayer } from "./PageMarkupLayer";
import { usePageMarkup } from "./usePageMarkup";
import { isPageArrow, readerOwnsKey } from "./readerShortcuts";

export interface PdfCitationHighlight {
  chunkId: string;
  pageStart: number;
  pageEnd: number;
  bboxJson: string | null;
}

export interface PdfHighlightCreatePayload {
  page: number;
  color: AnnotationColor;
  quoteText: string;
  noteText: string;
  rectsJson: string;
}

interface PdfViewerProps {
  materialId: string;
  page: number;
  totalPages: number;
  activeCitation?: PdfCitationHighlight | null;
  annotations?: MaterialAnnotation[];
  focusedAnnotationId?: string | null;
  onPageChange: (page: number) => void;
  onDocumentLoaded?: (numPages: number) => void;
  onDocumentError?: () => void;
  onCreateHighlight?: (payload: PdfHighlightCreatePayload) => Promise<unknown> | void;
  onToggleBookmark?: (page: number) => Promise<unknown> | void;
  onAnnotationClick?: (annotation: MaterialAnnotation) => void;
}

type PdfViewMode = "continuous" | "single";
type PdfFitMode = "auto" | "custom" | "fit-width" | "fit-page";

interface PdfFindMatch {
  id: string;
  page: number;
  rect: NormalizedRect;
}

interface CachedPageTextItem {
  str: string;
  transform?: number[];
  width?: number;
  height?: number;
}

interface CachedPageText {
  items: CachedPageTextItem[];
  baseWidth: number;
  baseHeight: number;
}

interface PendingHighlightState {
  page: number;
  quoteText: string;
  rects: NormalizedRect[];
  top: number;
  left: number;
  showNoteInput: boolean;
  noteText: string;
  selectedColor: AnnotationColor;
}

const MIN_ZOOM = 0.5;
const MAX_ZOOM = 2.5;
const ZOOM_STEP = 0.25;
const VIRTUAL_BUFFER_PAGES = 2;
const DEFAULT_PAGE_SIZE = { width: 600, height: 800 };
const PAGE_INSET = 24;

// Fit each sheet separately in mixed landscape/portrait decks. Measuring
// against the active page alone can leave a wider neighbour overflowing.
function autoScale(width: number, pageWidth: number) {
  if (width <= PAGE_INSET * 2 || pageWidth <= 0) return 1;
  return Math.min(1, (width - PAGE_INSET * 2) / pageWidth);
}
const EMPTY_ANNOTATIONS: MaterialAnnotation[] = [];
const EMPTY_MATCHES: PdfFindMatch[] = [];

const HIGHLIGHT_OVERLAY_CLASSES: Record<AnnotationPreset, string> = {
  amber: "bg-amber-300",
  emerald: "bg-emerald-300",
  sky: "bg-sky-300",
  rose: "bg-rose-300",
};

function keepHighlightDraft(prev: PendingHighlightState | null) {
  return prev && (prev.showNoteInput || isCustomColor(prev.selectedColor)) ? prev : null;
}

const PDF_TEXT_LAYER_CSS = `
.ks-pdf-text-layer {
  position: absolute;
  inset: 0;
  overflow: clip;
  text-align: initial;
  line-height: 1;
  letter-spacing: normal;
  word-spacing: normal;
  text-size-adjust: none;
  transform-origin: 0 0;
  pointer-events: auto;
  z-index: 1;
  --min-font-size: 1;
  --text-scale-factor: calc(var(--total-scale-factor, var(--scale-factor, 1)) * var(--min-font-size));
  --min-font-size-inv: calc(1 / var(--min-font-size));
}
.ks-pdf-text-layer :is(span, br) {
  color: transparent;
  position: absolute;
  white-space: pre;
  cursor: text;
  transform-origin: 0% 0%;
  user-select: text;
}
.ks-pdf-text-layer > :not(.markedContent),
.ks-pdf-text-layer .markedContent span:not(.markedContent) {
  z-index: 1;
  --font-height: 0;
  font-size: calc(var(--text-scale-factor) * var(--font-height));
  --scale-x: 1;
  --rotate: 0deg;
  transform: rotate(var(--rotate)) scaleX(var(--scale-x)) scale(var(--min-font-size-inv));
}
.ks-pdf-text-layer .markedContent {
  display: contents;
}
.ks-pdf-text-layer ::selection {
  background: rgba(59, 130, 246, 0.28);
  color: transparent;
}
`;

function clamp01(v: number): number {
  if (!Number.isFinite(v)) return 0;
  return Math.max(0, Math.min(1, v));
}

function computeNormalizedRectForTextMatch(
  item: CachedPageTextItem,
  matchStart: number,
  matchLen: number,
  baseWidth: number,
  baseHeight: number,
): NormalizedRect {
  const safeW = baseWidth > 0 ? baseWidth : DEFAULT_PAGE_SIZE.width;
  const safeH = baseHeight > 0 ? baseHeight : DEFAULT_PAGE_SIZE.height;
  const tr = item.transform;
  if (!Array.isArray(tr) || tr.length < 6) {
    return { x: 0.05, y: 0.08, width: 0.3, height: 0.025 };
  }
  const tx = Number(tr[4]) || 0;
  const ty = Number(tr[5]) || 0;
  const fontH = Math.max(
    6,
    Number(item.height) || Math.hypot(Number(tr[2]) || 0, Number(tr[3]) || 0) || 12,
  );
  const totalItemWidth = Math.max(8, Number(item.width) || item.str.length * (fontH * 0.55));
  const totalChars = Math.max(1, item.str.length);
  const startRatio = matchStart / totalChars;
  const spanRatio = Math.max(0.05, matchLen / totalChars);

  const leftPx = tx + totalItemWidth * startRatio;
  const widthPx = Math.max(6, totalItemWidth * spanRatio);
  // PDF coordinates have origin at bottom-left
  const topPx = safeH - ty - fontH;

  const x = clamp01(leftPx / safeW);
  const y = clamp01(topPx / safeH);
  const width = clamp01(Math.min(1 - x, Math.max(0.015, widthPx / safeW)));
  const height = clamp01(Math.min(1 - y, Math.max(0.015, (fontH * 1.2) / safeH)));
  return { x, y, width, height };
}

function findAncestorTextLayerPage(node: Node | null): HTMLElement | null {
  let cur: Node | null = node;
  while (cur) {
    if (cur instanceof HTMLElement && cur.hasAttribute("data-pdf-text-layer-page")) {
      return cur;
    }
    cur = cur.parentNode;
  }
  return null;
}

interface PdfPageViewProps {
  pdfDoc: PdfDocumentProxy;
  pageNumber: number;
  isActivePage: boolean;
  scale: number;
  estimatedSize: { width: number; height: number };
  activeCitation: PdfCitationHighlight | null;
  pageAnnotations: MaterialAnnotation[];
  focusedAnnotationId: string | null;
  pageMatches: PdfFindMatch[];
  activeMatchId: string | null;
  onMeasureBaseSize: (pageNumber: number, size: { width: number; height: number }) => void;
  onPageRenderError: (pdfDoc: PdfDocumentProxy, pageNumber: number, message: string) => void;
  onAnnotationClick?: (annotation: MaterialAnnotation) => void;
  bookmarkedLabel: string;
}

const PdfPageView = memo(function PdfPageView({
  pdfDoc,
  pageNumber,
  isActivePage,
  scale,
  estimatedSize,
  activeCitation,
  pageAnnotations,
  focusedAnnotationId,
  pageMatches,
  activeMatchId,
  onMeasureBaseSize,
  onPageRenderError,
  onAnnotationClick,
  bookmarkedLabel,
}: PdfPageViewProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const textLayerRef = useRef<HTMLDivElement | null>(null);
  const retryFailedRender = useRef<(() => void) | null>(null);
  const [viewportSize, setViewportSize] = useState<{ width: number; height: number } | null>(null);

  const reportMeasuredBaseSize = useEffectEvent(
    (measuredPage: number, size: { width: number; height: number }) => {
      onMeasureBaseSize(measuredPage, size);
    },
  );

  const reportPageRenderError = useEffectEvent(
    (doc: PdfDocumentProxy, failedPage: number, message: string) => {
      onPageRenderError(doc, failedPage, message);
    },
  );

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!pdfDoc || !canvas) return;

    let cancelled = false;
    let renderTask: PdfRenderTask | null = null;
    let textLayer: { render: () => Promise<void>; cancel: () => void } | null = null;
    const textLayerEl = textLayerRef.current;
    textLayerEl?.replaceChildren();

    const render = () => pdfDoc
      .getPage(pageNumber)
      .then(async (pdfPage) => {
        if (cancelled) return;
        const baseViewport = pdfPage.getViewport({ scale: 1 });
        if (baseViewport.width > 0 && baseViewport.height > 0) {
          reportMeasuredBaseSize(pageNumber, {
            width: baseViewport.width,
            height: baseViewport.height,
          });
        }

        const viewport = pdfPage.getViewport({ scale });
        const dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;
        const cssWidth = Math.floor(viewport.width);
        const cssHeight = Math.floor(viewport.height);

        canvas.width = Math.floor(viewport.width * dpr);
        canvas.height = Math.floor(viewport.height * dpr);
        canvas.style.width = `${cssWidth}px`;
        canvas.style.height = `${cssHeight}px`;
        setViewportSize({ width: cssWidth, height: cssHeight });

        const transform = dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : undefined;
        renderTask = pdfPage.render({
          canvas,
          viewport,
          transform,
        });
        await renderTask.promise;
        if (!cancelled) canvas.dataset.noteSurface = String(pageNumber);

        if (!cancelled && typeof pdfPage.getTextContent === "function" && textLayerRef.current) {
          const textEl = textLayerRef.current;
          textEl.replaceChildren();
          textEl.style.setProperty("--scale-factor", String(scale));
          textEl.style.setProperty("--total-scale-factor", String(scale));
          const [textContent, pdfjs] = await Promise.all([
            pdfPage.getTextContent(),
            import("@/lib/pdfRuntime"),
          ]);
          if (cancelled) return;
          const TextLayerCtor = pdfjs.TextLayer;
          if (typeof TextLayerCtor === "function") {
            textLayer = new TextLayerCtor({
              textContentSource: textContent,
              container: textEl,
              viewport,
            });
            await textLayer.render();
          }
        }
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        if (
          typeof err === "object" &&
          err !== null &&
          "name" in err &&
          ((err as { name: string }).name === "RenderingCancelledException" ||
            (err as { name: string }).name === "AbortException")
        ) {
          return;
        }
        textLayerRef.current?.replaceChildren();
        setViewportSize(null);
        retryFailedRender.current = render;
        const msg = err instanceof Error ? err.message : String(err);
        reportPageRenderError(pdfDoc, pageNumber, msg);
      });

    void render();
    return () => {
      cancelled = true;
      retryFailedRender.current = null;
      delete canvas.dataset.noteSurface;
      renderTask?.cancel();
      textLayer?.cancel();
      textLayerEl?.replaceChildren();
    };
  }, [pageNumber, pdfDoc, scale]);

  // Background errors are hidden while reading another page. Retry only a
  // failed render on return, leaving successful and in-flight pages alone.
  useEffect(() => {
    if (!isActivePage) return;
    retryFailedRender.current?.();
    retryFailedRender.current = null;
  }, [isActivePage]);

  const citationRects = useMemo(() => {
    if (!activeCitation || !viewportSize) return [];
    const rangeEnd = Math.max(activeCitation.pageStart, activeCitation.pageEnd);
    if (pageNumber < activeCitation.pageStart || pageNumber > rangeEnd) {
      return [];
    }
    const boxes = parseChunkBboxes(activeCitation.bboxJson, pageNumber);
    return bboxesToCssRects(boxes, viewportSize.width, viewportSize.height, scale);
  }, [activeCitation, pageNumber, scale, viewportSize]);

  const highlightAnnotations = useMemo(
    () =>
      pageAnnotations
        .map((ann) => ({
          annotation: ann,
          color: normalizeAnnotationColor(ann.color),
          rects: parseAnnotationRects(ann.rectsJson),
        }))
        .filter((entry) => entry.rects.length > 0),
    [pageAnnotations],
  );

  const hasBookmark = useMemo(
    () => pageAnnotations.some((ann) => ann.kind === "bookmark"),
    [pageAnnotations],
  );

  // Rendered pages and placeholders must resize in the same layout pass.
  // viewportSize still describes the previous canvas while PDF.js repaints.
  const boxWidth = Math.floor(estimatedSize.width * scale);
  const boxHeight = Math.floor(estimatedSize.height * scale);

  return (
    <div
      className="relative inline-block"
      data-pdf-page-box={pageNumber}
      style={{ width: `${boxWidth}px`, height: `${boxHeight}px` }}
    >
      <canvas
        ref={canvasRef}
        data-testid={isActivePage ? "pdf-canvas" : `pdf-canvas-${pageNumber}`}
        className="block rounded-sm bg-white shadow-sm"
      />
      <div
        ref={textLayerRef}
        data-testid={isActivePage ? "pdf-text-layer" : `pdf-text-layer-${pageNumber}`}
        data-pdf-text-layer-page={pageNumber}
        className="textLayer ks-pdf-text-layer pointer-events-auto absolute inset-0 select-text"
        style={
          {
            "--scale-factor": scale,
            "--total-scale-factor": scale,
          } as CSSProperties
        }
      />

      {/* Persisted Highlights Layer */}
      {highlightAnnotations.length > 0 && (
        <div
          className="pointer-events-none absolute inset-0 z-[2]"
          data-testid={`pdf-annotations-layer-${pageNumber}`}
        >
          {highlightAnnotations.map(({ annotation, color, rects }) =>
            rects.map((rect, idx) => (
              <button
                key={`${annotation.id}-${idx}`}
                type="button"
                data-testid={
                  idx === 0
                    ? `pdf-annotation-highlight-${annotation.id}`
                    : `pdf-annotation-highlight-${annotation.id}-${idx}`
                }
                title={annotation.noteText || annotation.quoteText}
                aria-label={annotation.quoteText || annotation.noteText || `Highlight p.${pageNumber}`}
                onClick={(e) => {
                  const sel = typeof window !== "undefined" ? window.getSelection() : null;
                  if (sel && !sel.isCollapsed && sel.toString().trim().length > 0) {
                    return;
                  }
                  e.stopPropagation();
                  onAnnotationClick?.(annotation);
                }}
                className={cn(
                  "pointer-events-auto absolute cursor-pointer rounded-[2px] border-0 shadow-none outline-none transition-opacity hover:opacity-50 focus-visible:opacity-60",
                  !isCustomColor(color) && HIGHLIGHT_OVERLAY_CLASSES[color],
                  focusedAnnotationId === annotation.id ? "opacity-50" : "opacity-35",
                )}
                style={{
                  backgroundColor: isCustomColor(color) ? color : undefined,
                  left: `${rect.x * 100}%`,
                  top: `${rect.y * 100}%`,
                  width: `${rect.width * 100}%`,
                  height: `${rect.height * 100}%`,
                }}
              />
            )),
          )}
        </div>
      )}

      {/* Citation BBox Highlight Layer */}
      {citationRects.length > 0 && (
        <div
          className="pointer-events-none absolute inset-0 z-[3]"
          data-testid="pdf-bbox-layer"
        >
          {citationRects.map((rect, idx) => (
            <div
              key={idx}
              data-testid="pdf-bbox-highlight"
              className="absolute rounded-xs bg-amber-400/25 ring-2 ring-amber-500/80"
              style={{
                left: `${rect.left}px`,
                top: `${rect.top}px`,
                width: `${rect.width}px`,
                height: `${rect.height}px`,
              }}
            />
          ))}
        </div>
      )}

      {/* In-PDF Ctrl+F Search Match Layer */}
      {pageMatches.length > 0 && (
        <div
          className="pointer-events-none absolute inset-0 z-[3]"
          data-testid={`pdf-find-layer-${pageNumber}`}
        >
          {pageMatches.map((match) => {
            const isCurrent = match.id === activeMatchId;
            return (
              <div
                key={match.id}
                data-testid="pdf-find-highlight"
                data-active={isCurrent ? "true" : "false"}
                className={cn(
                  "absolute rounded-[2px]",
                  isCurrent
                    ? "bg-orange-400/45 ring-2 ring-orange-500"
                    : "bg-yellow-300/40 ring-1 ring-yellow-500/60",
                )}
                style={{
                  left: `${match.rect.x * 100}%`,
                  top: `${match.rect.y * 100}%`,
                  width: `${match.rect.width * 100}%`,
                  height: `${match.rect.height * 100}%`,
                }}
              />
            );
          })}
        </div>
      )}

      {viewportSize && boxWidth > 0 && boxHeight > 0 && (
        <PageMarkupLayer
          page={pageNumber}
          aspectRatio={boxWidth / boxHeight}
          annotations={pageAnnotations}
          focusedAnnotationId={focusedAnnotationId}
        />
      )}

      {/* Page Bookmark Indicator */}
      {hasBookmark && (
        <div
          data-testid={`pdf-page-bookmark-badge-${pageNumber}`}
          title={bookmarkedLabel}
          className="pointer-events-none absolute top-2 right-2 z-[4] flex items-center gap-1 rounded-full bg-amber-500/90 px-2 py-0.5 text-[10px] font-medium text-white shadow-sm"
        >
          <Bookmark className="size-3 fill-current" />
          <span>{pageNumber}</span>
        </div>
      )}
    </div>
  );
});

export function PdfViewer({
  materialId,
  page,
  totalPages,
  activeCitation = null,
  annotations = EMPTY_ANNOTATIONS,
  focusedAnnotationId = null,
  onPageChange,
  onDocumentLoaded,
  onDocumentError,
  onCreateHighlight,
  onToggleBookmark,
  onAnnotationClick,
}: PdfViewerProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();

  const scrollContainerRef = useRef<HTMLDivElement | null>(null);
  const findInputRef = useRef<HTMLInputElement | null>(null);
  const pageWrapperRefs = useRef<Map<number, HTMLDivElement>>(new Map());
  const pageTextCacheRef = useRef<Map<number, CachedPageText>>(new Map());
  const lastScrollTopRef = useRef<number | null>(null);
  const scrollTriggeredPageRef = useRef<number | null>(null);

  const [viewMode, setViewMode] = useState<PdfViewMode>("continuous");
  const [fitMode, setFitMode] = useState<PdfFitMode>("auto");
  const [zoom, setZoom] = useState(1);
  const [pdfDoc, setPdfDoc] = useState<PdfDocumentProxy | null>(null);
  const [renderError, setRenderError] = useState<string | null>(null);
  const [streamFallback, setStreamFallback] = useState(false);
  const [streamLoading, setStreamLoading] = useState(false);

  const [defaultBaseSize, setDefaultBaseSize] = useState(DEFAULT_PAGE_SIZE);
  const [pageBaseSizes, setPageBaseSizes] = useState<
    Record<number, { width: number; height: number }>
  >({});
  const [containerMetrics, setContainerMetrics] = useState({ width: 0, height: 0 });
  const [observedVisiblePages, setObservedVisiblePages] = useState<number[]>([]);

  // In-PDF Ctrl+F search state
  const [findOpen, setFindOpen] = useState(false);
  const [findQuery, setFindQuery] = useState("");
  const [findMatches, setFindMatches] = useState<PdfFindMatch[]>([]);
  const [findActiveIndex, setFindActiveIndex] = useState(0);
  const [findSearching, setFindSearching] = useState(false);

  // Text selection highlight swatch popover state
  const [pendingHighlight, setPendingHighlight] = useState<PendingHighlightState | null>(null);
  const [savingHighlight, setSavingHighlight] = useState(false);

  const canStreamUrl = isTauriProtocolRuntime();
  const useUrlStreaming = canStreamUrl && !streamFallback;

  const effectiveTotal = Math.max(1, pdfDoc?.numPages ?? totalPages);
  const safePage = Math.min(Math.max(1, page), effectiveTotal);
  const [pageInput, setPageInput] = useState(String(safePage));

  const safePageRef = useRef(safePage);
  const pdfDocRef = useRef(pdfDoc);
  useLayoutEffect(() => {
    safePageRef.current = safePage;
    pdfDocRef.current = pdfDoc;
  }, [pdfDoc, safePage]);

  // Reset per-material state if materialId prop changes without remount
  useEffect(() => {
    setStreamFallback(false);
    setRenderError(null);
    setPageBaseSizes({});
    setDefaultBaseSize(DEFAULT_PAGE_SIZE);
    setFitMode("auto");
    setZoom(1);
    setObservedVisiblePages([]);
    lastScrollTopRef.current = null;
    scrollTriggeredPageRef.current = null;
    setFindMatches([]);
    setFindActiveIndex(0);
    setPendingHighlight(null);
    pageTextCacheRef.current.clear();
  }, [materialId]);

  const bytesQuery = useQuery({
    queryKey: ["material-bytes", materialId],
    queryFn: () => api.materialReadBytes(materialId),
    enabled: !useUrlStreaming,
  });

  useEffect(() => {
    setPageInput(String(safePage));
  }, [safePage]);

  // Clear stale page-level render error when switching pages
  useEffect(() => {
    setRenderError(null);
  }, [safePage]);

  useEffect(() => {
    if (!useUrlStreaming && bytesQuery.isError) {
      onDocumentError?.();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bytesQuery.isError, useUrlStreaming]);

  // Stream PDF via ks-material:// HTTP 206 Range protocol in Tauri runtime;
  // automatically fall back to api.materialReadBytes if protocol loading fails.
  useEffect(() => {
    if (!useUrlStreaming) return;

    let cancelled = false;
    setStreamLoading(true);
    setRenderError(null);

    const url = getKsMaterialUrl(materialId);
    const loadingTask = loadPdfDocument({
      url,
      disableAutoFetch: true,
      disableStream: false,
      rangeChunkSize: 65536,
    });

    loadingTask.promise
      .then((doc) => {
        if (cancelled) {
          void doc.cleanup();
          return;
        }
        setPdfDoc(doc);
        setStreamLoading(false);
        setRenderError(null);
        onDocumentLoaded?.(doc.numPages);
      })
      .catch(() => {
        if (!cancelled) {
          setStreamLoading(false);
          setStreamFallback(true);
        }
      });

    return () => {
      cancelled = true;
      setStreamLoading(false);
      setPdfDoc(null);
      void loadingTask.destroy();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [materialId, useUrlStreaming]);

  // Bytes fallback (Vitest/jsdom or protocol fallback)
  useEffect(() => {
    if (useUrlStreaming) return;
    const raw = bytesQuery.data;
    if (!raw) return;

    let cancelled = false;
    const loadingTask = loadPdfDocument(raw);

    loadingTask.promise
      .then((doc) => {
        if (cancelled) {
          void doc.cleanup();
          return;
        }
        setPdfDoc(doc);
        setRenderError(null);
        onDocumentLoaded?.(doc.numPages);
      })
      .catch((err) => {
        if (!cancelled) {
          setRenderError(errorText(err));
          onDocumentError?.();
        }
      });

    return () => {
      cancelled = true;
      setPdfDoc(null);
      void loadingTask.destroy();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bytesQuery.data, materialId, useUrlStreaming]);

  const syncContainerMetrics = useCallback(() => {
    const el = scrollContainerRef.current;
    if (!el) return;
    setContainerMetrics((prev) => {
      const width = el.clientWidth;
      const height = el.clientHeight;
      if (prev.width === width && prev.height === height) return prev;
      return { width, height };
    });
  }, []);

  // Track scroll container dimensions for fit-width / fit-page and virtualization
  useEffect(() => {
    const el = scrollContainerRef.current;
    if (!el) return;

    syncContainerMetrics();

    if (typeof ResizeObserver !== "undefined") {
      const ro = new ResizeObserver(syncContainerMetrics);
      ro.observe(el);
      return () => ro.disconnect();
    }
    return undefined;
  }, [syncContainerMetrics]);

  // Keyboard shortcuts: Left/Right page nav + Ctrl/Cmd+F search bar
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "f" && readerOwnsKey(e)) {
        e.preventDefault();
        setFindOpen(true);
        window.setTimeout(() => {
          findInputRef.current?.focus();
          findInputRef.current?.select();
        }, 0);
        return;
      }

      if (e.key === "Escape" && findOpen && readerOwnsKey(e)) {
        e.preventDefault();
        setFindOpen(false);
        setFindMatches([]);
        return;
      }

      if (!isPageArrow(e)) return;
      if (e.key === "ArrowLeft" && safePage > 1) {
        readerShortcut(e, materialId);
        onPageChange(safePage - 1);
      } else if (e.key === "ArrowRight" && safePage < effectiveTotal) {
        readerShortcut(e, materialId);
        onPageChange(safePage + 1);
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [effectiveTotal, findOpen, materialId, onPageChange, safePage]);

  const activeBaseSize = pageBaseSizes[safePage] ?? defaultBaseSize;

  const effectiveScale = useMemo(() => {
    if (fitMode === "auto") return autoScale(containerMetrics.width, activeBaseSize.width);
    if (fitMode === "fit-width" && containerMetrics.width > 64) {
      const fit = (containerMetrics.width - PAGE_INSET * 2) / Math.max(1, activeBaseSize.width);
      return Math.min(MAX_ZOOM, fit);
    }
    if (fitMode === "fit-page" && containerMetrics.width > 64 && containerMetrics.height > 64) {
      const fitW = (containerMetrics.width - PAGE_INSET * 2) / Math.max(1, activeBaseSize.width);
      const fitH = (containerMetrics.height - PAGE_INSET * 2) / Math.max(1, activeBaseSize.height);
      return Math.min(MAX_ZOOM, fitW, fitH);
    }
    return zoom;
  }, [
    activeBaseSize.height,
    activeBaseSize.width,
    containerMetrics.height,
    containerMetrics.width,
    fitMode,
    zoom,
  ]);

  const isLoading = useUrlStreaming ? streamLoading : bytesQuery.isLoading;
  const loadError = !useUrlStreaming ? bytesQuery.error : null;

  // Observe page wrappers with IntersectionObserver in continuous scroll mode
  useEffect(() => {
    if (viewMode !== "continuous" || isLoading || loadError || renderError) {
      return;
    }
    if (typeof IntersectionObserver === "undefined") {
      return;
    }
    const root = scrollContainerRef.current;
    if (!root) return;

    const visibleSet = new Set<number>();
    const observer = new IntersectionObserver(
      (entries) => {
        let changed = false;
        for (const entry of entries) {
          const rawPage = (entry.target as HTMLElement).getAttribute("data-page-number");
          const pageNum = rawPage ? Number.parseInt(rawPage, 10) : Number.NaN;
          if (!Number.isFinite(pageNum)) continue;
          if (entry.isIntersecting) {
            if (!visibleSet.has(pageNum)) {
              visibleSet.add(pageNum);
              changed = true;
            }
          } else if (visibleSet.has(pageNum)) {
            visibleSet.delete(pageNum);
            changed = true;
          }
        }
        if (changed) {
          const sorted = Array.from(visibleSet).sort((a, b) => a - b);
          setObservedVisiblePages(sorted);
        }
      },
      {
        root,
        threshold: [0, 0.25],
      },
    );

    for (const el of pageWrapperRefs.current.values()) {
      observer.observe(el);
    }

    return () => {
      observer.disconnect();
    };
  }, [effectiveTotal, isLoading, loadError, pdfDoc, renderError, viewMode]);

  const scrollPageIntoView = useCallback((targetPage: number, block: "start" | "center") => {
    const el = pageWrapperRefs.current.get(targetPage);
    if (typeof el?.scrollIntoView !== "function") return;
    try {
      el.scrollIntoView({ behavior: "auto", block });
      // Ignore only the matching scroll event, never subsequent user movement.
      lastScrollTopRef.current = scrollContainerRef.current?.scrollTop ?? null;
    } catch {
      // The wrapper may have detached during navigation.
    }
  }, []);

  // Re-anchor after the first measured page replaces the 600 × 800 placeholders.
  // Otherwise a landscape deck can display the wrong slide on a deep link.
  useLayoutEffect(() => {
    if (viewMode !== "continuous" || isLoading || loadError || renderError || !pdfDoc) return;
    if (scrollTriggeredPageRef.current === safePage) {
      scrollTriggeredPageRef.current = null;
      return;
    }
    scrollPageIntoView(safePage, "start");
  }, [defaultBaseSize.height, effectiveScale, isLoading, loadError, pdfDoc, renderError, safePage, scrollPageIntoView, viewMode]);

  const handleContainerScroll = useCallback(() => {
    if (viewMode !== "continuous") return;
    const container = scrollContainerRef.current;
    if (!container || container.clientHeight <= 0) return;

    const { scrollTop, scrollHeight, clientHeight } = container;
    if (scrollTop === lastScrollTopRef.current) return;
    lastScrollTopRef.current = scrollTop;

    const targetY = scrollTop + clientHeight * 0.35;
    let closestPage = safePage;
    let bestDist = Number.POSITIVE_INFINITY;

    for (const [pageNum, el] of pageWrapperRefs.current.entries()) {
      const top = el.offsetTop;
      const height = el.offsetHeight || defaultBaseSize.height * effectiveScale;
      if (targetY >= top && targetY <= top + height) {
        closestPage = pageNum;
        break;
      }
      const center = top + height / 2;
      const dist = Math.abs(center - targetY);
      if (dist < bestDist) {
        bestDist = dist;
        closestPage = pageNum;
      }
    }

    // At either end a short slide can be fully visible outside the reading position.
    if (scrollTop <= 1) closestPage = 1;
    else if (scrollHeight > clientHeight && scrollHeight - clientHeight - scrollTop <= 1) {
      closestPage = effectiveTotal;
    }
    if (closestPage !== safePage) {
      scrollTriggeredPageRef.current = closestPage;
      onPageChange(closestPage);
    }
  }, [defaultBaseSize.height, effectiveScale, effectiveTotal, onPageChange, safePage, viewMode]);

  const editingPage = usePageMarkup()?.editingPage;
  const renderedPageSet = useMemo(() => {
    if (viewMode === "single") {
      return new Set<number>([safePage]);
    }
    const set = new Set<number>([safePage]);
    // Keep the focused text draft alive while the user scrolls to another page.
    if (editingPage) set.add(editingPage);
    if (observedVisiblePages.length > 0) {
      const minVis = Math.min(...observedVisiblePages);
      const maxVis = Math.max(...observedVisiblePages);
      const start = Math.max(1, minVis - VIRTUAL_BUFFER_PAGES);
      const end = Math.min(effectiveTotal, maxVis + VIRTUAL_BUFFER_PAGES);
      for (let p = start; p <= end; p++) {
        set.add(p);
      }
      return set;
    }
    if (containerMetrics.height > 0) {
      const start = Math.max(1, safePage - VIRTUAL_BUFFER_PAGES);
      const end = Math.min(effectiveTotal, safePage + VIRTUAL_BUFFER_PAGES);
      for (let p = start; p <= end; p++) {
        set.add(p);
      }
      return set;
    }
    return set;
  }, [
    containerMetrics.height,
    editingPage,
    effectiveTotal,
    observedVisiblePages,
    safePage,
    viewMode,
  ]);

  // Cross-page in-PDF search (Ctrl+F)
  useEffect(() => {
    const trimmed = findQuery.trim();
    if (!findOpen || !trimmed || !pdfDoc) {
      setFindMatches([]);
      setFindActiveIndex(0);
      setFindSearching(false);
      return;
    }

    let cancelled = false;
    // Never let Enter or the arrow buttons navigate the previous query during debounce.
    setFindMatches([]);
    setFindActiveIndex(0);
    setFindSearching(true);
    const timer = window.setTimeout(() => {
      const needle = trimmed.toLowerCase();

      void (async () => {
        const matches: PdfFindMatch[] = [];
        for (let p = 1; p <= effectiveTotal; p++) {
          if (cancelled) return;
          let cached = pageTextCacheRef.current.get(p);
          if (!cached) {
            try {
              const pdfPage = await pdfDoc.getPage(p);
              const vp = pdfPage.getViewport({ scale: 1 });
              const rawText =
                typeof pdfPage.getTextContent === "function"
                  ? await pdfPage.getTextContent()
                  : { items: [] };
              const items: CachedPageTextItem[] = [];
              for (const rawItem of rawText.items ?? []) {
                if (rawItem && typeof rawItem === "object" && "str" in rawItem) {
                  const typed = rawItem as CachedPageTextItem;
                  if (typeof typed.str === "string" && typed.str.length > 0) {
                    items.push({
                      str: typed.str,
                      transform: typed.transform,
                      width: typed.width,
                      height: typed.height,
                    });
                  }
                }
              }
              cached = {
                items,
                baseWidth: vp.width || DEFAULT_PAGE_SIZE.width,
                baseHeight: vp.height || DEFAULT_PAGE_SIZE.height,
              };
              if (cancelled) return;
              pageTextCacheRef.current.set(p, cached);
            } catch {
              cached = {
                items: [],
                baseWidth: DEFAULT_PAGE_SIZE.width,
                baseHeight: DEFAULT_PAGE_SIZE.height,
              };
            }
          }

          let itemIdx = 0;
          for (const item of cached.items) {
            const hay = item.str.toLowerCase();
            let offset = 0;
            while (offset <= hay.length - needle.length) {
              const idx = hay.indexOf(needle, offset);
              if (idx === -1) break;
              matches.push({
                id: `p${p}-i${itemIdx}-o${idx}`,
                page: p,
                rect: computeNormalizedRectForTextMatch(
                  item,
                  idx,
                  needle.length,
                  cached.baseWidth,
                  cached.baseHeight,
                ),
              });
              offset = idx + Math.max(1, needle.length);
            }
            itemIdx += 1;
          }
        }

        if (cancelled) return;
        setFindMatches(matches);
        setFindActiveIndex(0);
        setFindSearching(false);
        if (matches.length > 0 && matches[0].page !== safePageRef.current) {
          onPageChange(matches[0].page);
        }
      })();
    }, 60);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [effectiveTotal, findOpen, findQuery, pdfDoc]);

  const navigateFindMatch = useCallback(
    (delta: number) => {
      if (findMatches.length === 0) return;
      const nextIdx = (findActiveIndex + delta + findMatches.length) % findMatches.length;
      setFindActiveIndex(nextIdx);
      const target = findMatches[nextIdx];
      if (target) {
        onPageChange(target.page);
        scrollPageIntoView(target.page, "center");
      }
    },
    [findActiveIndex, findMatches, onPageChange, scrollPageIntoView],
  );

  // Detect text selection on PDF text layer to offer multi-color highlight swatches
  const inspectSelectionForHighlight = useCallback(() => {
    if (!onCreateHighlight || typeof window === "undefined") {
      setPendingHighlight(null);
      return;
    }
    const sel = window.getSelection();
    if (!sel || sel.rangeCount === 0 || sel.isCollapsed) {
      setPendingHighlight(keepHighlightDraft);
      return;
    }
    const text = sel.toString().trim();
    if (!text) {
      setPendingHighlight(keepHighlightDraft);
      return;
    }

    const layerEl =
      findAncestorTextLayerPage(sel.anchorNode) ?? findAncestorTextLayerPage(sel.focusNode);
    if (!layerEl) {
      setPendingHighlight(keepHighlightDraft);
      return;
    }

    const pageNum = Number.parseInt(layerEl.getAttribute("data-pdf-text-layer-page") ?? "", 10);
    if (!Number.isFinite(pageNum) || pageNum < 1) return;

    const pageBoxEl = layerEl.parentElement;
    if (!pageBoxEl) return;

    const range = sel.getRangeAt(0);
    const boxRect = pageBoxEl.getBoundingClientRect();
    const fallbackSize = pageBaseSizes[pageNum] ?? defaultBaseSize;
    const boxW = boxRect.width > 0 ? boxRect.width : fallbackSize.width * effectiveScale;
    const boxH = boxRect.height > 0 ? boxRect.height : fallbackSize.height * effectiveScale;

    const rawClientRects =
      typeof range.getClientRects === "function" ? Array.from(range.getClientRects()) : [];
    const bounding = range.getBoundingClientRect();
    const candidates = rawClientRects.length > 0 ? rawClientRects : [bounding];

    const normalized: NormalizedRect[] = [];
    for (const r of candidates) {
      if (r.width <= 0.5 || r.height <= 0.5) continue;
      const x = clamp01((r.left - boxRect.left) / Math.max(1, boxW));
      const y = clamp01((r.top - boxRect.top) / Math.max(1, boxH));
      const width = clamp01(Math.min(1 - x, r.width / Math.max(1, boxW)));
      const height = clamp01(Math.min(1 - y, r.height / Math.max(1, boxH)));
      if (width > 0.002 && height > 0.002) {
        normalized.push({ x, y, width, height });
      }
    }

    const rects: NormalizedRect[] =
      normalized.length > 0
        ? normalized.slice(0, 64)
        : [{ x: 0.08, y: 0.12, width: 0.5, height: 0.03 }];

    const hasBounding = bounding.width > 0 || bounding.height > 0 || bounding.bottom > 0;
    const maxWidth = typeof window !== "undefined" ? window.innerWidth : 1024;
    const maxHeight = typeof window !== "undefined" ? window.innerHeight : 768;
    const anchorLeft = hasBounding ? bounding.left + bounding.width / 2 : boxRect.left + 160;
    const anchorTop = hasBounding ? bounding.bottom + 8 : boxRect.top + 80;

    setPendingHighlight({
      page: pageNum,
      quoteText: text,
      rects,
      left: Math.min(Math.max(180, anchorLeft), Math.max(180, maxWidth - 180)),
      top: Math.min(Math.max(64, anchorTop), Math.max(64, maxHeight - 104)),
      showNoteInput: false,
      noteText: "",
      selectedColor: "amber",
    });
  }, [defaultBaseSize, effectiveScale, onCreateHighlight, pageBaseSizes]);

  useEffect(() => {
    const container = scrollContainerRef.current;
    if (!container || !onCreateHighlight) return;

    const handleMouseUp = () => {
      window.setTimeout(inspectSelectionForHighlight, 0);
    };
    const handleKeyUp = () => {
      inspectSelectionForHighlight();
    };
    const handleSelectionChange = () => {
      const sel = window.getSelection();
      if (!sel || sel.isCollapsed || !sel.toString().trim()) {
        setPendingHighlight(keepHighlightDraft);
      }
    };

    container.addEventListener("mouseup", handleMouseUp);
    container.addEventListener("keyup", handleKeyUp);
    document.addEventListener("selectionchange", handleSelectionChange);
    return () => {
      container.removeEventListener("mouseup", handleMouseUp);
      container.removeEventListener("keyup", handleKeyUp);
      document.removeEventListener("selectionchange", handleSelectionChange);
    };
  }, [inspectSelectionForHighlight, onCreateHighlight]);

  const handleSaveHighlight = async (color: AnnotationColor, noteText: string) => {
    if (!pendingHighlight || !onCreateHighlight || savingHighlight) return;
    setSavingHighlight(true);
    try {
      await onCreateHighlight({
        page: pendingHighlight.page,
        color,
        quoteText: pendingHighlight.quoteText,
        noteText: noteText.trim(),
        rectsJson: JSON.stringify(pendingHighlight.rects),
      });
      setPendingHighlight(null);
      window.getSelection()?.removeAllRanges();
    } finally {
      setSavingHighlight(false);
    }
  };

  const handleMeasureBaseSize = useCallback(
    (pageNum: number, size: { width: number; height: number }) => {
      setDefaultBaseSize((prev) =>
        prev === DEFAULT_PAGE_SIZE ? size : prev,
      );
      setPageBaseSizes((prev) => {
        const existing = prev[pageNum];
        if (existing && existing.width === size.width && existing.height === size.height) {
          return prev;
        }
        return { ...prev, [pageNum]: size };
      });
    },
    [],
  );

  const handlePageRenderError = useCallback(
    (doc: PdfDocumentProxy, pageNum: number, msg: string) => {
      if (doc === pdfDocRef.current && pageNum === safePageRef.current) {
        setRenderError(msg);
      }
    },
    [],
  );

  const annotationsByPage = useMemo(() => {
    const map = new Map<number, MaterialAnnotation[]>();
    for (const ann of annotations) {
      const list = map.get(ann.page);
      if (list) {
        list.push(ann);
      } else {
        map.set(ann.page, [ann]);
      }
    }
    return map;
  }, [annotations]);

  const matchesByPage = useMemo(() => {
    const map = new Map<number, PdfFindMatch[]>();
    for (const m of findMatches) {
      const list = map.get(m.page);
      if (list) {
        list.push(m);
      } else {
        map.set(m.page, [m]);
      }
    }
    return map;
  }, [findMatches]);

  const activeMatchId = findMatches[findActiveIndex]?.id ?? null;
  const isCurrentPageBookmarked = useMemo(
    () => annotations.some((a) => a.kind === "bookmark" && a.page === safePage),
    [annotations, safePage],
  );

  const handlePageJump = (e: FormEvent) => {
    e.preventDefault();
    const parsed = Number.parseInt(pageInput, 10);
    if (!Number.isNaN(parsed)) {
      const clamped = Math.min(Math.max(1, parsed), effectiveTotal);
      onPageChange(clamped);
      setPageInput(String(clamped));
    } else {
      setPageInput(String(safePage));
    }
  };

  const handleZoomDelta = (delta: number) => {
    const base = fitMode === "custom" ? zoom : effectiveScale;
    setFitMode("custom");
    setZoom(Math.max(MIN_ZOOM, Math.min(MAX_ZOOM, Number((base + delta).toFixed(2)))));
  };

  const pageNumbers = useMemo(
    () =>
      viewMode === "single"
        ? [safePage]
        : Array.from({ length: effectiveTotal }, (_, idx) => idx + 1),
    [effectiveTotal, safePage, viewMode],
  );

  const highlightPopover =
    pendingHighlight && onCreateHighlight ? (
      <div
        role="toolbar"
        aria-label={t("reader.annotations.highlightToolbarLabel")}
        data-testid="pdf-highlight-toolbar"
        style={{
          top: `${pendingHighlight.top}px`,
          left: `${pendingHighlight.left}px`,
          transform: "translateX(-50%)",
        }}
        className="ks-glass-dense fixed z-50 flex flex-col gap-2 rounded-xl border border-border p-2 shadow-lg"
        onMouseDown={(e) => {
          if ((e.target as HTMLElement).tagName !== "INPUT") {
            e.preventDefault();
          }
        }}
      >
        <div className="flex items-center gap-1.5">
          <span className="text-[11px] font-medium text-muted-foreground">
            {t("reader.annotations.highlightAction")}
          </span>
          <AnnotationColorPicker
            id="pdf-highlight-swatch"
            value={pendingHighlight.selectedColor}
            disabled={savingHighlight}
            quickApply={!pendingHighlight.showNoteInput}
            onChange={color => {
              // A native color dialog emits intermediate values as the cursor moves.
              if (pendingHighlight.showNoteInput || isCustomColor(color)) {
                setPendingHighlight(prev => prev && { ...prev, selectedColor: color });
              } else {
                void handleSaveHighlight(color, "");
              }
            }}
          />
          {!pendingHighlight.showNoteInput && isCustomColor(pendingHighlight.selectedColor) && (
            <Button type="button" size="sm" className="h-6 px-2 text-xs"
              data-testid="pdf-highlight-apply" disabled={savingHighlight}
              onClick={() => void handleSaveHighlight(pendingHighlight.selectedColor, "")}>
              {t("reader.annotations.saveAction")}
            </Button>
          )}
          <div className="mx-0.5 h-4 w-px bg-border" />
          <button
            type="button"
            data-testid="pdf-highlight-add-note-btn"
            onClick={() =>
              setPendingHighlight((prev) =>
                prev ? { ...prev, showNoteInput: !prev.showNoteInput } : prev,
              )
            }
            className="inline-flex items-center gap-1 rounded-md px-2 py-0.5 text-xs font-medium text-foreground hover:bg-accent"
          >
            <StickyNote className="size-3.5 text-primary" />
            {t("reader.annotations.addNoteAction")}
          </button>
          <button
            type="button"
            aria-label={t("common.close")}
            onClick={() => setPendingHighlight(null)}
            className="rounded p-0.5 text-muted-foreground hover:bg-accent hover:text-foreground"
          >
            <X className="size-3.5" />
          </button>
        </div>

        {pendingHighlight.showNoteInput && (
          <form
            className="flex items-center gap-1.5"
            onSubmit={(e) => {
              e.preventDefault();
              void handleSaveHighlight(pendingHighlight.selectedColor, pendingHighlight.noteText);
            }}
          >
            <Input
              data-testid="pdf-highlight-note-input"
              value={pendingHighlight.noteText}
              onChange={(e) =>
                setPendingHighlight((prev) =>
                  prev ? { ...prev, noteText: e.target.value } : prev,
                )
              }
              placeholder={t("reader.annotations.notePlaceholder")}
              className="h-7 w-52 text-xs"
            />
            <Button
              type="submit"
              size="sm"
              disabled={savingHighlight}
              data-testid="pdf-highlight-note-save"
              className="h-7 px-2.5 text-xs"
            >
              {t("reader.annotations.saveAction")}
            </Button>
          </form>
        )}
      </div>
    ) : null;

  return (
    <div className="flex h-full flex-col overflow-hidden" data-testid="pdf-viewer">
      <style>{PDF_TEXT_LAYER_CSS}</style>
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-1 border-b border-foreground/8 bg-background/90 px-3 py-1.5 text-foreground/85 [&_button]:px-2 @max-[620px]/document:px-1.5 @max-[620px]/document:[&_button]:px-1.5">
        <div className="flex flex-wrap items-center gap-1 @max-[620px]/document:gap-0.5">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("reader.prevPage")}
            disabled={safePage <= 1}
            onClick={() => onPageChange(Math.max(1, safePage - 1))}
          >
            <ChevronLeft className="size-4" />
          </Button>
          <form onSubmit={handlePageJump} className="flex flex-wrap items-center gap-1 @max-[620px]/document:gap-0.5">
            <input
              type="number"
              min={1}
              max={effectiveTotal}
              value={pageInput}
              onChange={(e) => setPageInput(e.target.value)}
              aria-label={t("reader.pageInputLabel")}
              className="h-7 w-11 rounded-md bg-foreground/6 text-center text-[13px] tabular-nums outline-none focus:ring-1 focus:ring-ring [&::-webkit-inner-spin-button]:appearance-none"
            />
            <span className="text-xs text-muted-foreground">
              {t("reader.totalPagesSlash", { total: effectiveTotal })}
            </span>
          </form>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("reader.nextPage")}
            disabled={safePage >= effectiveTotal}
            onClick={() => onPageChange(Math.min(effectiveTotal, safePage + 1))}
          >
            <ChevronRight className="size-4" />
          </Button>

          <div className="mx-1 h-4 w-px bg-border" />

          <Button
            type="button"
            variant={viewMode === "continuous" ? "secondary" : "ghost"}
            size="sm"
            data-testid="pdf-view-mode-toggle"
            aria-label={
              viewMode === "continuous"
                ? t("reader.pdfControls.switchToSinglePage")
                : t("reader.pdfControls.switchToContinuous")
            }
            title={
              viewMode === "continuous"
                ? t("reader.pdfControls.continuousMode")
                : t("reader.pdfControls.singlePageMode")
            }
            onClick={() =>
              setViewMode((m) => {
                const next = m === "continuous" ? "single" : "continuous";
                if (next === "single") {
                  setObservedVisiblePages([]);
                }
                return next;
              })
            }
          >
            {viewMode === "continuous" ? (
              <ScrollText className="size-3.5" />
            ) : (
              <FileText className="size-3.5" />
            )}
            <span className="hidden text-xs @min-[780px]/document:inline">
              {viewMode === "continuous"
                ? t("reader.pdfControls.continuousMode")
                : t("reader.pdfControls.singlePageMode")}
            </span>
          </Button>

          <MarkupToggle />
          {onToggleBookmark && (
            <Button
              type="button"
              variant={isCurrentPageBookmarked ? "secondary" : "ghost"}
              size="sm"
              data-testid="pdf-bookmark-toggle"
              aria-pressed={isCurrentPageBookmarked}
              aria-label={
                isCurrentPageBookmarked
                  ? t("reader.annotations.removeBookmark")
                  : t("reader.annotations.addBookmark")
              }
              title={
                isCurrentPageBookmarked
                  ? t("reader.annotations.removeBookmark")
                  : t("reader.annotations.addBookmark")
              }
              onClick={() => void onToggleBookmark(safePage)}
            >
              <Bookmark
                className={cn(
                  "size-3.5",
                  isCurrentPageBookmarked && "fill-amber-500 text-amber-500",
                )}
              />
            </Button>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-1 @max-[620px]/document:gap-0.5">
          <Button
            type="button"
            variant={findOpen ? "secondary" : "ghost"}
            size="sm"
            data-testid="pdf-find-toggle"
            aria-label={t("reader.pdfControls.findInDoc")}
            title={t("reader.pdfControls.findInDoc")}
            onClick={() => {
              setFindOpen((prev) => {
                const next = !prev;
                if (next) {
                  window.setTimeout(() => findInputRef.current?.focus(), 0);
                } else {
                  setFindMatches([]);
                }
                return next;
              });
            }}
          >
            <Search className="size-3.5" />
          </Button>

          <div className="mx-0.5 h-4 w-px bg-border" />

          <Button
            type="button"
            variant={fitMode === "fit-width" ? "secondary" : "ghost"}
            size="sm"
            data-testid="pdf-fit-width-btn"
            aria-label={t("reader.pdfControls.fitWidth")}
            title={t("reader.pdfControls.fitWidth")}
            onClick={() => {
              syncContainerMetrics();
              setFitMode((m) => (m === "fit-width" ? "custom" : "fit-width"));
            }}
          >
            <MoveHorizontal className="size-3.5" />
          </Button>
          <Button
            type="button"
            variant={fitMode === "fit-page" ? "secondary" : "ghost"}
            size="sm"
            data-testid="pdf-fit-page-btn"
            aria-label={t("reader.pdfControls.fitPage")}
            title={t("reader.pdfControls.fitPage")}
            onClick={() => {
              syncContainerMetrics();
              setFitMode((m) => (m === "fit-page" ? "custom" : "fit-page"));
            }}
          >
            <Maximize2 className="size-3.5" />
          </Button>

          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("reader.zoomOut")}
            disabled={effectiveScale <= MIN_ZOOM}
            onClick={() => handleZoomDelta(-ZOOM_STEP)}
          >
            <ZoomOut className="size-4" />
          </Button>
          <span className="min-w-10 text-center text-xs font-medium tabular-nums" data-testid="pdf-zoom-value">
            {Math.round(effectiveScale * 100)}%
          </span>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("reader.zoomIn")}
            disabled={effectiveScale >= MAX_ZOOM}
            onClick={() => handleZoomDelta(ZOOM_STEP)}
          >
            <ZoomIn className="size-4" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("reader.zoomReset")}
            onClick={() => {
              setFitMode("custom");
              setZoom(1);
            }}
          >
            <RotateCcw className="size-3.5" />
          </Button>
        </div>
      </div>

      <MarkupToolbar />

      {/* In-PDF Ctrl+F Search Bar */}
      {findOpen && (
        <div
          data-testid="pdf-find-bar"
          data-pdf-find-bar
          className="flex flex-wrap items-center gap-2 border-b border-foreground/8 bg-background/90 px-4 py-1.5 text-xs"
        >
          <Search className="size-3.5 text-muted-foreground" />
          <Input
            ref={findInputRef}
            data-testid="pdf-find-input"
            value={findQuery}
            onChange={(e) => setFindQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) return;
              if (e.key === "Enter") {
                e.preventDefault();
                navigateFindMatch(e.shiftKey ? -1 : 1);
              } else if (e.key === "Escape") {
                e.preventDefault();
                setFindOpen(false);
                setFindMatches([]);
              }
            }}
            placeholder={t("reader.pdfControls.findPlaceholder")}
            className="h-7 w-56 text-xs"
          />
          <span
            data-testid="pdf-find-count"
            className="min-w-14 text-center font-mono text-[11px] text-muted-foreground"
          >
            {findSearching
              ? t("reader.pdfControls.findSearching")
              : findMatches.length > 0
                ? `${findActiveIndex + 1} / ${findMatches.length}`
                : findQuery.trim()
                  ? t("reader.pdfControls.findNoMatches")
                  : "0 / 0"}
          </span>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            data-testid="pdf-find-prev"
            aria-label={t("reader.pdfControls.findPrev")}
            disabled={findMatches.length === 0}
            onClick={() => navigateFindMatch(-1)}
            className="h-7 px-2"
          >
            <ChevronUp className="size-3.5" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            data-testid="pdf-find-next"
            aria-label={t("reader.pdfControls.findNext")}
            disabled={findMatches.length === 0}
            onClick={() => navigateFindMatch(1)}
            className="h-7 px-2"
          >
            <ChevronDown className="size-3.5" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            data-testid="pdf-find-close"
            aria-label={t("common.close")}
            onClick={() => {
              setFindOpen(false);
              setFindMatches([]);
            }}
            className="h-7 px-2"
          >
            <X className="size-3.5" />
          </Button>
        </div>
      )}

      <div
        ref={scrollContainerRef}
        onScroll={handleContainerScroll}
        data-testid="pdf-scroll-container"
        data-view-mode={viewMode}
        className="relative flex-1 overflow-auto bg-muted/50"
        style={{ padding: PAGE_INSET }}
      >
        {isLoading && (
          <div className="py-12 text-center text-sm text-muted-foreground">
            {t("reader.pdfLoading")}
          </div>
        )}
        {(loadError || renderError) && (
          <div className="mx-auto max-w-lg rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
            {t("reader.pdfError")}: {renderError ?? errorText(loadError)}
          </div>
        )}
        {!isLoading && !loadError && !renderError && (
          <div className="flex min-w-max flex-col items-center gap-5">
            {pageNumbers.map((p) => {
              const est = pageBaseSizes[p] ?? defaultBaseSize;
              const pageScale = fitMode === "auto" ? autoScale(containerMetrics.width, est.width) : effectiveScale;
              const estWidth = Math.floor(est.width * pageScale);
              const estHeight = Math.floor(est.height * pageScale);
              const shouldRender = Boolean(pdfDoc) && renderedPageSet.has(p);

              return (
                <div
                  key={p}
                  ref={(node) => {
                    if (node) {
                      pageWrapperRefs.current.set(p, node);
                    } else {
                      pageWrapperRefs.current.delete(p);
                    }
                  }}
                  data-testid={`pdf-page-${p}`}
                  data-page-number={p}
                  className="flex flex-col items-center"
                >
                  {shouldRender && pdfDoc ? (
                    <PdfPageView
                      pdfDoc={pdfDoc}
                      pageNumber={p}
                      isActivePage={p === safePage}
                      scale={pageScale}
                      estimatedSize={est}
                      activeCitation={activeCitation}
                      pageAnnotations={annotationsByPage.get(p) ?? EMPTY_ANNOTATIONS}
                      focusedAnnotationId={focusedAnnotationId}
                      pageMatches={matchesByPage.get(p) ?? EMPTY_MATCHES}
                      activeMatchId={activeMatchId}
                      onMeasureBaseSize={handleMeasureBaseSize}
                      onPageRenderError={handlePageRenderError}
                      onAnnotationClick={onAnnotationClick}
                      bookmarkedLabel={t("reader.annotations.bookmarkedPage", { page: p })}
                    />
                  ) : (
                    <div
                      data-testid={`pdf-page-placeholder-${p}`}
                      style={{ width: `${estWidth}px`, height: `${estHeight}px` }}
                      className="flex items-center justify-center rounded border border-border/60 bg-background/60 text-xs text-muted-foreground shadow-xs"
                    >
                      {t("reader.pageOf", { current: p, total: effectiveTotal })}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}
      </div>

      {highlightPopover &&
        (typeof document !== "undefined" && document.body
          ? createPortal(highlightPopover, document.body)
          : highlightPopover)}
    </div>
  );
}
