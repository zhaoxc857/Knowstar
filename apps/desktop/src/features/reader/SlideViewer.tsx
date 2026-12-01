import { useEffect, useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronLeft, ChevronRight, StickyNote } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api, type SlideImage } from "@/lib/ipc";
import { cn } from "@/lib/utils";

interface SlideViewerProps {
  materialId: string;
  slides: SlideImage[];
  page: number;
  onPageChange: (page: number) => void;
}

function SlideThumbnail({
  materialId,
  slide,
  active,
  onClick,
}: {
  materialId: string;
  slide: SlideImage;
  active: boolean;
  onClick: () => void;
}) {
  const { t } = useTranslation();
  const imgQuery = useQuery({
    queryKey: ["slide-image", materialId, slide.page],
    queryFn: () => api.materialReadSlideImage(materialId, slide.page),
    staleTime: Infinity,
  });

  return (
    <button
      type="button"
      onClick={onClick}
      data-testid={`slide-thumb-${slide.page}`}
      aria-label={t("reader.slideNumber", { page: slide.page })}
      className={cn(
        "group flex w-28 shrink-0 flex-col gap-1 rounded-lg border p-1.5 text-left transition-colors",
        active ? "border-primary bg-primary/10" : "border-border bg-card hover:border-primary/50",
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

export function SlideViewer({ materialId, slides, page, onPageChange }: SlideViewerProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();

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

  const mainImageQuery = useQuery({
    queryKey: ["slide-image", materialId, activeSlide?.page ?? page],
    queryFn: () => api.materialReadSlideImage(materialId, activeSlide!.page),
    enabled: Boolean(activeSlide),
    staleTime: Infinity,
  });

  useEffect(() => {
    if (sortedSlides.length === 0) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      const target = e.target as HTMLElement | null;
      if (target && (target.tagName === "INPUT" || target.tagName === "TEXTAREA")) return;

      if (e.key === "ArrowLeft" && currentIdx > 0) {
        onPageChange(sortedSlides[currentIdx - 1].page);
      } else if (e.key === "ArrowRight" && currentIdx < sortedSlides.length - 1) {
        onPageChange(sortedSlides[currentIdx + 1].page);
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [currentIdx, onPageChange, sortedSlides]);

  if (sortedSlides.length === 0) {
    return (
      <div className="flex h-full items-center justify-center p-8 text-sm text-muted-foreground">
        {t("reader.slidesEmpty")}
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col overflow-hidden" data-testid="slide-viewer">
      <div className="flex items-center justify-between border-b border-border bg-card/60 px-4 py-2">
        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant="outline"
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
            variant="outline"
            size="sm"
            aria-label={t("reader.nextPage")}
            disabled={currentIdx >= sortedSlides.length - 1}
            onClick={() => onPageChange(sortedSlides[currentIdx + 1].page)}
          >
            <ChevronRight className="size-4" />
          </Button>
        </div>
      </div>

      <div className="flex-1 overflow-y-auto bg-muted/30 p-6">
        <div className="mx-auto flex max-w-4xl flex-col gap-4">
          <div className="flex min-h-64 items-center justify-center overflow-hidden rounded-xl border border-border bg-card p-3 shadow-sm">
            {mainImageQuery.isLoading && (
              <span className="text-sm text-muted-foreground">{t("common.loading")}</span>
            )}
            {mainImageQuery.error && (
              <span className="text-sm text-destructive">{errorText(mainImageQuery.error)}</span>
            )}
            {mainImageQuery.data && (
              <img
                data-testid="slide-main-image"
                src={mainImageQuery.data}
                alt={t("reader.slideNumber", { page: activeSlide.page })}
                className="max-h-[55vh] w-auto rounded object-contain"
              />
            )}
          </div>

          <div
            data-testid="slide-speaker-notes"
            className="rounded-xl border border-border bg-card p-4"
          >
            <div className="mb-1.5 flex items-center gap-2 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
              <StickyNote className="size-3.5" />
              {t("reader.speakerNotes")}
            </div>
            <p className="whitespace-pre-wrap text-sm leading-6 text-foreground">
              {activeSlide.notes?.trim() ? activeSlide.notes : t("reader.noSpeakerNotes")}
            </p>
          </div>
        </div>
      </div>

      <div className="flex gap-2 overflow-x-auto border-t border-border bg-card/70 p-3">
        {sortedSlides.map((slide) => (
          <SlideThumbnail
            key={slide.page}
            materialId={materialId}
            slide={slide}
            active={slide.page === activeSlide.page}
            onClick={() => onPageChange(slide.page)}
          />
        ))}
      </div>
    </div>
  );
}
