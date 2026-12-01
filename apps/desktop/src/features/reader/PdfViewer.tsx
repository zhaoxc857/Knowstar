import { useEffect, useRef, useState, type FormEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronLeft, ChevronRight, RotateCcw, ZoomIn, ZoomOut } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import { loadPdfDocument, type PdfDocumentProxy, type PdfRenderTask } from "@/lib/pdf";

interface PdfViewerProps {
  materialId: string;
  page: number;
  totalPages: number;
  onPageChange: (page: number) => void;
  onDocumentLoaded?: (numPages: number) => void;
  onDocumentError?: () => void;
}

const MIN_ZOOM = 0.5;
const MAX_ZOOM = 2.5;
const ZOOM_STEP = 0.25;

export function PdfViewer({
  materialId,
  page,
  totalPages,
  onPageChange,
  onDocumentLoaded,
  onDocumentError,
}: PdfViewerProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();

  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [zoom, setZoom] = useState(1);
  const [pdfDoc, setPdfDoc] = useState<PdfDocumentProxy | null>(null);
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
  }, [bytesQuery.data, materialId]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!pdfDoc || !canvas) return;

    let cancelled = false;
    let renderTask: PdfRenderTask | null = null;

    pdfDoc
      .getPage(safePage)
      .then((pdfPage) => {
        if (cancelled) return;
        const viewport = pdfPage.getViewport({ scale: zoom });
        const dpr = typeof window !== "undefined" ? window.devicePixelRatio || 1 : 1;

        canvas.width = Math.floor(viewport.width * dpr);
        canvas.height = Math.floor(viewport.height * dpr);
        canvas.style.width = `${Math.floor(viewport.width)}px`;
        canvas.style.height = `${Math.floor(viewport.height)}px`;

        const transform = dpr !== 1 ? [dpr, 0, 0, dpr, 0, 0] : undefined;
        renderTask = pdfPage.render({
          canvas,
          viewport,
          transform,
        });
        return renderTask.promise;
      })
      .catch((err: unknown) => {
        if (cancelled) return;
        if (
          typeof err === "object" &&
          err !== null &&
          "name" in err &&
          (err as { name: string }).name === "RenderingCancelledException"
        ) {
          return;
        }
        setRenderError(errorText(err));
      });

    return () => {
      cancelled = true;
      renderTask?.cancel();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pdfDoc, safePage, zoom]);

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
      <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border bg-card/60 px-4 py-2">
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
            <span className="text-xs text-muted-foreground">/ {effectiveTotal}</span>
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
            <canvas
              ref={canvasRef}
              data-testid="pdf-canvas"
              className="rounded border border-border bg-white shadow-sm"
            />
          </div>
        )}
      </div>
    </div>
  );
}
