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
const regions = ["upperLeft", "upperRight", "lowerLeft", "lowerRight"] as const;

// Read the same managed PDF as the reader. A raw embedded image can contain
// just the black color plane of a mask, without the vectors, text or alpha.
export function ReviewPagePreview({ materialId, page, count, name, fallback }: PageProps) {
  const { t } = useTranslation();
  const canvas = useRef<HTMLCanvasElement>(null);
  const pdf = useRef<PdfUrlLoadingHandle | null>(null);
  const [zoom, setZoom] = useState(false);
  const [focus, setFocus] = useState<{ page: number; index: number }>();
  const region = focus?.page === page ? focus.index : undefined;
  useEffect(() => setFocus(undefined), [materialId, page]);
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
      // Use the same 9/16 regions as the high-detail PDF transcription. Render
      // into a bounded canvas, never enlarge the already rasterized overview.
      const viewport = slide.getViewport({ scale: (region === undefined ? 1800 : 3200) / edge });
      const fraction = region === undefined ? 1 : 9 / 16;
      target.width = Math.ceil(viewport.width * fraction);
      target.height = Math.ceil(viewport.height * fraction);
      const transform = region === undefined ? undefined : [1, 0, 0, 1,
        region % 2 ? target.width - Math.ceil(viewport.width) : 0,
        region >= 2 ? target.height - Math.ceil(viewport.height) : 0,
      ];
      render = slide.render({ canvas: target, viewport, transform });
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
  }, [materialId, page, count, region, releasePdf]);

  useEffect(() => {
    if (status !== "loading")
      canvas.current?.closest("section")?.scrollIntoView?.({ block: "nearest" });
  }, [status]);
  return (
    <div className="min-w-0 space-y-1" aria-busy={status === "loading"}>
      {(status === "ready" || region !== undefined) && (
        <div className="flex flex-wrap items-center gap-1" role="group" aria-label={t("review.v1.localZoom")}>
          <span className="mr-1 text-muted-foreground">{t("review.v1.localZoom")}</span>
          {(["fullPage", ...regions] as const).map((label, i) => {
            const pressed = i === 0 ? region === undefined : region === i - 1;
            return <button type="button" key={label} aria-pressed={pressed}
              data-testid={"review-prepare-region-" + (i - 1)}
              className="min-h-7 rounded px-2 text-primary-text hover:bg-muted aria-pressed:bg-primary/10 aria-pressed:font-medium"
              onClick={() => setFocus(i === 0 || pressed ? undefined : { page, index: i - 1 })}>
              {t("review.v1." + label)}
            </button>;
          })}
        </div>
      )}
      {status !== "ready" && (
        <p role="status" className="p-3 text-muted-foreground">
          {t(status === "error" ? "reader.pdfError" : "reader.pdfLoading")}
        </p>
      )}
      {status === "error" && fallback}
      <div key={JSON.stringify([materialId, page, region])} className="max-h-[50vh] overflow-auto rounded-md border"
        tabIndex={zoom ? 0 : undefined} role={zoom ? "region" : undefined} aria-label={zoom ? name : undefined}>
        <canvas ref={canvas} role="img" aria-label={region === undefined ? name : name + " · " + t("review.v1." + regions[region])}
          hidden={status !== "ready"}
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
