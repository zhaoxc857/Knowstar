import { readerShortcut } from "@/features/studyCapture/areas";
import { DocExcerpt } from "@/components/DocExcerpt";
import { useEffect, useMemo, useRef, useState, type RefObject } from "react";
import { useQuery } from "@tanstack/react-query";
import { BookmarkCheck, ChevronLeft, ChevronRight, StickyNote } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api, type SlideImage } from "@/lib/ipc";
import type { MaterialAnnotation } from "@/lib/materialAnnotationsIpc";
import { cn } from "@/lib/utils";
import { MarkupToggle, MarkupToolbar } from "./MarkupToolbar";
import { PageMarkupLayer } from "./PageMarkupLayer";
import { parseChunkBboxes } from "./citationUtils";

export interface SlideCitationHighlight {
  chunkId: string;
  pageStart: number;
  pageEnd: number;
  snippet: string;
  bboxJson?: string | null;
}

interface SlideViewerProps {
  materialId: string;
  slides: SlideImage[];
  page: number;
  activeCitation?: SlideCitationHighlight | null;
  annotations?: MaterialAnnotation[];
  focusedAnnotationId?: string | null;
  onPageChange: (page: number) => void;
}

const SLIDE_IMAGE_GC_TIME_MS = 5 * 60 * 1000;

function SlideThumbnail({
  materialId,
  slide,
  active,
  cited,
  stripRef,
  buttonRef,
  onClick,
}: {
  materialId: string;
  slide: SlideImage;
  active: boolean;
  cited: boolean;
  stripRef?: RefObject<HTMLDivElement | null>;
  buttonRef?: (el: HTMLButtonElement | null) => void;
  onClick: () => void;
}) {
  const { t } = useTranslation();
  const localBtnRef = useRef<HTMLButtonElement | null>(null);
  const [inViewport, setInViewport] = useState(
    () => active || cited || typeof IntersectionObserver === "undefined",
  );
  const isVisible = active || cited || inViewport;

  useEffect(() => {
    if (isVisible) return;
    const el = localBtnRef.current;
    if (!el || typeof IntersectionObserver === "undefined") {
      setInViewport(true);
      return;
    }
    const observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting || entry.intersectionRatio > 0)) {
          setInViewport(true);
          observer.disconnect();
        }
      },
      {
        root: stripRef?.current ?? null,
        rootMargin: "160px",
      },
    );
    observer.observe(el);
    return () => observer.disconnect();
  }, [isVisible, stripRef]);

  const imgQuery = useQuery({
    queryKey: ["slide-image", materialId, slide.page],
    queryFn: () => api.materialReadSlideImage(materialId, slide.page),
    enabled: isVisible,
    staleTime: SLIDE_IMAGE_GC_TIME_MS,
    gcTime: SLIDE_IMAGE_GC_TIME_MS,
  });

  return (
    <button
      ref={(el) => {
        localBtnRef.current = el;
        buttonRef?.(el);
      }}
      type="button"
      onClick={onClick}
      data-testid={`slide-thumb-${slide.page}`}
      aria-label={t("reader.slideNumber", { page: slide.page })}
      className={cn(
        "group flex w-28 shrink-0 flex-col gap-1 rounded-lg border p-1.5 text-left transition-colors",
        active
          ? "border-primary bg-primary/10"
          : cited
            ? "border-amber-500/70 bg-amber-500/10"
            : "ks-glass-surface hover:border-primary/50",
      )}
    >
      <div className="flex aspect-video w-full items-center justify-center overflow-hidden rounded bg-muted">
        {imgQuery.data ? (
          <img
            src={imgQuery.data}
            alt={t("reader.slideNumber", { page: slide.page })}
            className="h-full w-full object-contain"
          />
        ) : (
          <span className="text-[11px] text-muted-foreground">{slide.page}</span>
        )}
      </div>
      <div className="flex items-center justify-between text-[11px]">
        <span className={cn("font-medium", active ? "text-primary" : "text-muted-foreground")}>
          {t("reader.slideNumber", { page: slide.page })}
        </span>
      </div>
    </button>
  );
}

export function SlideViewer({
  materialId,
  slides,
  page,
  activeCitation = null,
  annotations = [],
  focusedAnnotationId,
  onPageChange,
}: SlideViewerProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const [imageRatio, setImageRatio] = useState(16 / 9);
  const thumbRefs = useRef<Record<number, HTMLButtonElement | null>>({});
  const stripRef = useRef<HTMLDivElement | null>(null);

  const sortedSlides = useMemo(() => [...slides].sort((a, b) => a.page - b.page), [slides]);

  let currentIdx = 0;
  if (sortedSlides.length > 0) {
    const exactIdx = sortedSlides.findIndex((s) => s.page === page);
    if (exactIdx !== -1) {
      currentIdx = exactIdx;
    } else if (page <= sortedSlides[0].page) {
      currentIdx = 0;
    } else if (page >= sortedSlides[sortedSlides.length - 1].page) {
      currentIdx = sortedSlides.length - 1;
    } else {
      let bestIdx = 0;
      let bestDist = Math.abs(sortedSlides[0].page - page);
      for (let i = 1; i < sortedSlides.length; i += 1) {
        const dist = Math.abs(sortedSlides[i].page - page);
        if (dist < bestDist) {
          bestDist = dist;
          bestIdx = i;
        }
      }
      currentIdx = bestIdx;
    }
  }
  const activeSlide = sortedSlides[currentIdx];

  const pageAnnotations = useMemo(
    () => annotations.filter(item => item.page === activeSlide?.page),
    [annotations, activeSlide],
  );

  const isCitedSlide = Boolean(
    activeCitation &&
      activeSlide &&
      activeSlide.page >= activeCitation.pageStart &&
      activeSlide.page <= Math.max(activeCitation.pageStart, activeCitation.pageEnd),
  );

  const normalizedSlideBoxes = useMemo(() => {
    if (!isCitedSlide || !activeCitation?.bboxJson || !activeSlide) return [];
    const boxes = parseChunkBboxes(activeCitation.bboxJson, activeSlide.page);
    return boxes.filter(([x0, y0, x1, y1]) => x0 >= 0 && y0 >= 0 && x1 <= 1 && y1 <= 1);
  }, [activeCitation?.bboxJson, activeSlide, isCitedSlide]);

  const mainImageQuery = useQuery({
    queryKey: ["slide-image", materialId, activeSlide?.page ?? page],
    queryFn: () => api.materialReadSlideImage(materialId, activeSlide!.page),
    enabled: Boolean(activeSlide),
    staleTime: SLIDE_IMAGE_GC_TIME_MS,
    gcTime: SLIDE_IMAGE_GC_TIME_MS,
  });

  useEffect(() => {
    if (!activeSlide) return;
    const btn = thumbRefs.current[activeSlide.page];
    if (btn && typeof btn.scrollIntoView === "function") {
      btn.scrollIntoView({ block: "nearest", inline: "nearest" });
    }
  }, [activeSlide]);

  useEffect(() => {
    if (sortedSlides.length === 0) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented || (e.target instanceof Element &&
        e.target.closest('input, textarea, [contenteditable=true], [data-pinned-figure], [data-quick-note-window], [role=dialog]'))) return;

      if (e.key === "ArrowLeft" && currentIdx > 0) {
        readerShortcut(e, materialId);
        onPageChange(sortedSlides[currentIdx - 1].page);
      } else if (e.key === "ArrowRight" && currentIdx < sortedSlides.length - 1) {
        readerShortcut(e, materialId);
        onPageChange(sortedSlides[currentIdx + 1].page);
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [currentIdx, materialId, onPageChange, sortedSlides]);

  if (sortedSlides.length === 0) {
    return (
      <div className="flex h-full items-center justify-center p-8 text-sm text-muted-foreground">
        {t("reader.slidesEmpty")}
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col overflow-hidden" data-testid="slide-viewer">
      <div className="flex shrink-0 items-center justify-between border-b border-foreground/8 bg-background/90 px-3 py-1.5 [&_button]:px-2">
        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("reader.prevPage")}
            disabled={currentIdx <= 0}
            onClick={() => onPageChange(sortedSlides[currentIdx - 1].page)}
          >
            <ChevronLeft className="size-4" />
          </Button>
          <span className="text-xs font-medium">
            {t("reader.pageOf", { current: currentIdx + 1, total: sortedSlides.length })}
          </span>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-label={t("reader.nextPage")}
            disabled={currentIdx >= sortedSlides.length - 1}
            onClick={() => onPageChange(sortedSlides[currentIdx + 1].page)}
          >
            <ChevronRight className="size-4" />
          </Button>
        </div>
        <MarkupToggle />
      </div>
      <MarkupToolbar />

      <div className="ks-scroll-stable flex-1 overflow-y-auto bg-muted/30 p-6">
        <div className="mx-auto flex max-w-4xl flex-col gap-4">
          <div
            className={cn(
              "flex min-h-48 items-center justify-center rounded-sm transition-shadow",
              isCitedSlide ? "ring-2 ring-amber-500/70" : "",
            )}
          >
            {mainImageQuery.isLoading && (
              <span className="text-sm text-muted-foreground">{t("common.loading")}</span>
            )}
            {mainImageQuery.error && (
              <span className="text-sm text-destructive">{errorText(mainImageQuery.error)}</span>
            )}
            {mainImageQuery.data && (
              <div className="relative inline-block min-w-0">
                <img
                  data-testid="slide-main-image"
                  data-note-surface={activeSlide.page}
                  src={mainImageQuery.data}
                  onLoad={({ currentTarget: image }) => {
                    if (image.naturalHeight) setImageRatio(image.naturalWidth / image.naturalHeight);
                  }}
                  alt={t("reader.slideNumber", { page: activeSlide.page })}
                  className="block max-h-[55vh] w-auto rounded object-contain"
                />
                <PageMarkupLayer
                  key={activeSlide.page}
                  page={activeSlide.page}
                  aspectRatio={imageRatio}
                  annotations={pageAnnotations}
                  focusedAnnotationId={focusedAnnotationId}
                />
                {normalizedSlideBoxes.length > 0 && (
                  <div
                    className="pointer-events-none absolute inset-0"
                    data-testid="slide-bbox-layer"
                  >
                    {normalizedSlideBoxes.map(([x0, y0, x1, y1], idx) => (
                      <div
                        key={idx}
                        className="absolute rounded-xs bg-amber-400/25 ring-2 ring-amber-500/80"
                        style={{
                          left: `${x0 * 100}%`,
                          top: `${y0 * 100}%`,
                          width: `${(x1 - x0) * 100}%`,
                          height: `${(y1 - y0) * 100}%`,
                        }}
                      />
                    ))}
                  </div>
                )}
              </div>
            )}
          </div>

          {isCitedSlide && activeCitation && (
            <div
              data-testid="slide-citation-highlight"
              className="rounded-xl border border-amber-500/50 bg-amber-500/10 p-3.5 text-xs"
            >
              <div className="mb-1 flex items-center gap-1.5 font-semibold text-amber-900 dark:text-amber-200">
                <BookmarkCheck className="size-3.5 shrink-0" />
                <span>
                  {t("reader.citationHighlight")} ·{" "}
                  {t("reader.slideNumber", { page: activeSlide.page })}
                </span>
              </div>
              <p className="leading-relaxed text-foreground"><DocExcerpt text={activeCitation.snippet} /></p>
            </div>
          )}

          <div
            data-testid="slide-speaker-notes"
            data-note-page={activeSlide.page}
            className="px-1 py-2"
          >
            <div className="mb-1.5 flex items-center gap-2 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
              <StickyNote className="size-3.5" />
              {t("reader.speakerNotes")}
            </div>
            <p className="whitespace-pre-wrap text-sm leading-6 text-foreground">
              {activeSlide.notes?.trim() ? <DocExcerpt text={activeSlide.notes} /> : t("reader.noSpeakerNotes")}
            </p>
          </div>
        </div>
      </div>

      <div ref={stripRef} className="flex gap-2 overflow-x-auto border-t border-foreground/8 bg-background/90 p-3">
        {sortedSlides.map((slide) => (
          <SlideThumbnail
            key={slide.page}
            materialId={materialId}
            slide={slide}
            active={slide.page === activeSlide.page}
            cited={Boolean(
              activeCitation &&
                slide.page >= activeCitation.pageStart &&
                slide.page <= Math.max(activeCitation.pageStart, activeCitation.pageEnd),
            )}
            stripRef={stripRef}
            buttonRef={(el) => {
              thumbRefs.current[slide.page] = el;
            }}
            onClick={() => onPageChange(slide.page)}
          />
        ))}
      </div>
    </div>
  );
}
