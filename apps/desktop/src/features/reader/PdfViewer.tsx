import { useEffect, useMemo, useRef, useState, type CSSProperties, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronLeft, ChevronRight, RotateCcw, ZoomIn, ZoomOut } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import { loadPdfDocument, type PdfDocumentProxy, type PdfRenderTask } from "@/lib/pdf";
import { bboxesToCssRects, parseChunkBboxes } from "./citationUtils";

export interface PdfCitationHighlight {
  chunkId: string;
  pageStart: number;
  pageEnd: number;
  bboxJson: string | null;
}

interface PdfViewerProps {
  materialId: string;
  page: number;
  totalPages: number;
  activeCitation?: PdfCitationHighlight | null;
  onPageChange: (page: number) => void;
  onDocumentLoaded?: (numPages: number) => void;
  onDocumentError?: () => void;
}

const MIN_ZOOM = 0.5;
const MAX_ZOOM = 2.5;
const ZOOM_STEP = 0.25;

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

export function PdfViewer({
  materialId,
  page,
  totalPages,
  activeCitation = null,
  onPageChange,
  onDocumentLoaded,
  onDocumentError,
}: PdfViewerProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const textLayerRef = useRef<HTMLDivElement | null>(null);
  const [zoom, setZoom] = useState(1);
  const [pdfDoc, setPdfDoc] = useState<PdfDocumentProxy | null>(null);
  const [viewportSize, setViewportSize] = useState<{ width: number; height: number } | null>(null);
  const [renderError, setRenderError] = useState<string | null>(null);

  const effectiveTotal = Math.max(1, pdfDoc?.numPages ?? totalPages);
  const safePage = Math.min(Math.max(1, page), effectiveTotal);
  const [pageInput, setPageInput] = useState(String(safePage));

  const bytesQuery = useQuery({
    queryKey: ["material-bytes", materialId],
    queryFn: () => api.materialReadBytes(materialId),
  });

  useEffect(() => {
    setPageInput(String(safePage));
  }, [safePage]);

  useEffect(() => {
    if (bytesQuery.isError) {
      onDocumentError?.();
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bytesQuery.isError]);

  useEffect(() => {
    const raw = bytesQuery.data;
    if (!raw) return;

    let cancelled = false;
    const textLayerEl = textLayerRef.current;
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
          textLayerRef.current?.replaceChildren();
          setViewportSize(null);
          setRenderError(errorText(err));
          onDocumentError?.();
        }
      });

    return () => {
      cancelled = true;
      textLayerEl?.replaceChildren();
      setPdfDoc(null);
      setViewportSize(null);
      void loadingTask.destroy();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [bytesQuery.data, materialId]);

  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
      const target = e.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable)
      ) {
        return;
      }
      if (e.key === "ArrowLeft" && safePage > 1) {
        onPageChange(safePage - 1);
      } else if (e.key === "ArrowRight" && safePage < effectiveTotal) {
        onPageChange(safePage + 1);
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [effectiveTotal, onPageChange, safePage]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!pdfDoc || !canvas) return;

    let cancelled = false;
    let renderTask: PdfRenderTask | null = null;
    let textLayer: { render: () => Promise<void>; cancel: () => void } | null = null;
    setRenderError(null);
    textLayerRef.current?.replaceChildren();

    pdfDoc
      .getPage(safePage)
      .then(async (pdfPage) => {
        if (cancelled) return;
        const viewport = pdfPage.getViewport({ scale: zoom });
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

        if (!cancelled && typeof pdfPage.getTextContent === "function" && textLayerRef.current) {
          const textEl = textLayerRef.current;
          textEl.replaceChildren();
          textEl.style.setProperty("--scale-factor", String(zoom));
          textEl.style.setProperty("--total-scale-factor", String(zoom));
          const [textContent, pdfjs] = await Promise.all([
            pdfPage.getTextContent(),
            import("pdfjs-dist/legacy/build/pdf.mjs"),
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
        setRenderError(errorText(err));
      });

    return () => {
      cancelled = true;
      renderTask?.cancel();
      textLayer?.cancel();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pdfDoc, safePage, zoom]);

  const highlightRects = useMemo(() => {
    if (!activeCitation || !viewportSize) return [];
    const rangeEnd = Math.max(activeCitation.pageStart, activeCitation.pageEnd);
    if (safePage < activeCitation.pageStart || safePage > rangeEnd) {
      return [];
    }
    const boxes = parseChunkBboxes(activeCitation.bboxJson, safePage);
    return bboxesToCssRects(boxes, viewportSize.width, viewportSize.height, zoom);
  }, [activeCitation, safePage, viewportSize, zoom]);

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

  return (
    <div className="flex h-full flex-col overflow-hidden" data-testid="pdf-viewer">
      <style>{PDF_TEXT_LAYER_CSS}</style>
      <div className="ks-glass-dense flex flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-2">
        <div className="flex items-center gap-1.5">
          <Button
            type="button"
            variant="outline"
            size="sm"
            aria-label={t("reader.prevPage")}
            disabled={safePage <= 1}
            onClick={() => onPageChange(Math.max(1, safePage - 1))}
          >
            <ChevronLeft className="size-4" />
          </Button>
          <form onSubmit={handlePageJump} className="flex items-center gap-1.5">
            <Input
              type="number"
              min={1}
              max={effectiveTotal}
              value={pageInput}
              onChange={(e) => setPageInput(e.target.value)}
              aria-label={t("reader.pageInputLabel")}
              className="h-8 w-16 text-center text-xs"
            />
            <span className="text-xs text-muted-foreground">
              {t("reader.totalPagesSlash", { total: effectiveTotal })}
            </span>
          </form>
          <Button
            type="button"
            variant="outline"
            size="sm"
            aria-label={t("reader.nextPage")}
            disabled={safePage >= effectiveTotal}
            onClick={() => onPageChange(Math.min(effectiveTotal, safePage + 1))}
          >
            <ChevronRight className="size-4" />
          </Button>
        </div>

        <div className="flex items-center gap-1.5">
          <Button
            type="button"
            variant="outline"
            size="sm"
            aria-label={t("reader.zoomOut")}
            disabled={zoom <= MIN_ZOOM}
            onClick={() => setZoom((z) => Math.max(MIN_ZOOM, Number((z - ZOOM_STEP).toFixed(2))))}
          >
            <ZoomOut className="size-4" />
          </Button>
          <span className="min-w-12 text-center text-xs font-medium" data-testid="pdf-zoom-value">
            {Math.round(zoom * 100)}%
          </span>
          <Button
            type="button"
            variant="outline"
            size="sm"
            aria-label={t("reader.zoomIn")}
            disabled={zoom >= MAX_ZOOM}
            onClick={() => setZoom((z) => Math.min(MAX_ZOOM, Number((z + ZOOM_STEP).toFixed(2))))}
          >
            <ZoomIn className="size-4" />
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("reader.zoomReset")}
            onClick={() => setZoom(1)}
          >
            <RotateCcw className="size-3.5" />
          </Button>
        </div>
      </div>

      <div className="flex-1 overflow-auto bg-muted/40 p-6">
        {bytesQuery.isLoading && (
          <div className="py-12 text-center text-sm text-muted-foreground">{t("reader.pdfLoading")}</div>
        )}
        {(bytesQuery.error || renderError) && (
          <div className="mx-auto max-w-lg rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
            {t("reader.pdfError")}: {renderError ?? errorText(bytesQuery.error)}
          </div>
        )}
        {!bytesQuery.isLoading && !bytesQuery.error && !renderError && (
          <div className="flex justify-center">
            <div
              className="relative inline-block"
              style={
                viewportSize
                  ? { width: `${viewportSize.width}px`, height: `${viewportSize.height}px` }
                  : undefined
              }
            >
              <canvas
                ref={canvasRef}
                data-testid="pdf-canvas"
                className="block rounded border border-border bg-white shadow-sm"
              />
              <div
                ref={textLayerRef}
                data-testid="pdf-text-layer"
                className="textLayer ks-pdf-text-layer pointer-events-auto absolute inset-0 select-text"
                style={
                  {
                    "--scale-factor": zoom,
                    "--total-scale-factor": zoom,
                  } as CSSProperties
                }
              />
              {highlightRects.length > 0 && (
                <div
                  className="pointer-events-none absolute inset-0"
                  data-testid="pdf-bbox-layer"
                >
                  {highlightRects.map((rect, idx) => (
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
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
