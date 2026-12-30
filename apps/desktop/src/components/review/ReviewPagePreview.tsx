import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { getKsMaterialUrl } from "@/lib/materialAnnotationsIpc";
import { loadPdfDocument, type PdfRenderTask, type PdfUrlLoadingHandle } from "@/lib/pdf";

interface PageProps {
  materialId: string;
  page: number;
  count: number;
  name: string;
  fallback?: ReactNode;
}

// Read the same managed PDF as the reader. A raw embedded image can contain
// just the black color plane of a mask, without the vectors, text or alpha.
export function ReviewPagePreview({ materialId, page, count, name, fallback }: PageProps) {
  const { t } = useTranslation();
  const canvas = useRef<HTMLCanvasElement>(null);
  const pdf = useRef<PdfUrlLoadingHandle | null>(null);
  const [zoom, setZoom] = useState(false);
  const [status, setStatus] = useState<"loading" | "ready" | "error">("loading");
  // Changing slides should cancel only the old paint, not reopen the same PDF.
  const releasePdf = useCallback(() => {
    const task = pdf.current;
    pdf.current = null;
    if (task) void task.destroy().catch(() => {});
  }, []);
  useEffect(() => releasePdf, [materialId, releasePdf]);

  useEffect(() => {
    const target = canvas.current;
    if (!target) return;
    const task = pdf.current ??= loadPdfDocument({
      url: getKsMaterialUrl(materialId), disableAutoFetch: true, disableStream: true,
    });
    let stopped = false;
    let render: PdfRenderTask | undefined;
    let releasePage: (() => void) | undefined;
    setZoom(false);
    setStatus("loading");
    void task.promise.then(async (doc) => {
      if (stopped) return;
      if (doc.numPages !== count || page > count || page < 1) throw new Error("PDF page map changed");
      const slide = await doc.getPage(page);
      if (stopped) return;
      releasePage = () => slide.cleanup?.();
      const unit = slide.getViewport({ scale: 1 });
      const edge = Math.max(unit.width, unit.height);
      if (!Number.isFinite(edge) || edge <= 0) throw new Error("Invalid page dimensions");
      const viewport = slide.getViewport({ scale: 1800 / edge });
      target.width = Math.ceil(viewport.width);
      target.height = Math.ceil(viewport.height);
      render = slide.render({ canvas: target, viewport });
      await render.promise;
      if (!stopped) setStatus("ready");
    }).catch(() => {
      if (stopped) return;
      releasePdf();
      setStatus("error");
    });
    return () => {
      stopped = true;
      render?.cancel();
      if (pdf.current === task) releasePage?.();
    };
  }, [materialId, page, count, releasePdf]);

  useEffect(() => {
    if (status !== "loading")
      canvas.current?.closest("section")?.scrollIntoView?.({ block: "nearest" });
  }, [status]);
  return (
    <div className="min-w-0 space-y-1" aria-busy={status === "loading"}>
      {status !== "ready" && (
        <p role="status" className="p-3 text-muted-foreground">
          {t(status === "error" ? "reader.pdfError" : "reader.pdfLoading")}
        </p>
      )}
      {status === "error" && fallback}
      <div key={JSON.stringify([materialId, page])} className="max-h-[50vh] overflow-auto rounded-md border"
        tabIndex={zoom ? 0 : undefined} role={zoom ? "region" : undefined} aria-label={zoom ? name : undefined}>
        <canvas ref={canvas} role="img" aria-label={name} hidden={status !== "ready"}
          className={zoom ? "mx-auto max-w-none" : "mx-auto h-auto max-h-[49vh] max-w-full object-contain"} />
      </div>
      {status === "ready" && (
        <button type="button" data-testid="review-prepare-zoom" aria-pressed={zoom}
          className="min-h-7 px-1 font-medium text-primary hover:underline"
          onClick={() => setZoom(!zoom)}>
          {t(zoom ? "reader.pdfControls.fitPage" : "reader.zoomIn")}
        </button>
      )}
    </div>
  );
}
