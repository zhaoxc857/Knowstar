import { studyShortcut, useStudyArea } from "@/features/studyCapture/areas";
import { useEffect, useRef, useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { DocRenderer } from "@/components/DocRenderer";
import { DocExcerpt } from "@/components/DocExcerpt";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardHeader } from "@/components/ui/card";
import { VisualReviewer } from "@/features/reader/VisualReviewer";
import { useErrorText } from "@/lib/errors";
import { api, type FsrsRating, type ReviewCardView } from "@/lib/ipc";
import { invalidateAfterReviewRating } from "@/lib/learningCacheSync";
import { isInteractiveControlTarget, isShortcutBlocked } from "@/lib/learningShortcuts";
import { cn } from "@/lib/utils";
import { recordPace } from "./sprintPlanner";
import { useReviewSeconds } from "./useReviewSeconds";

function formatIntervalLabel(
  days: number | undefined,
  t: ReturnType<typeof useTranslation>["t"],
): string | null {
  if (days === undefined || Number.isNaN(days)) return null;
  if (days < 1 / 24) {
    return t("review.flashcards.intervalMinutes", {
      count: Math.max(1, Math.round(days * 24 * 60)),
    });
  }
  if (days < 1) {
    return t("review.flashcards.intervalHours", {
      count: Math.max(1, Math.round(days * 24)),
    });
  }
  return t("review.flashcards.intervalDays", { count: Math.round(days) });
}

interface Props {
  card: ReviewCardView;
  onRated?: () => void;
  onSkip?: () => void;
  onPendingChange?: (pending: boolean) => void;
}

// Each prompt gets fresh answer, timer and shortcut state, including on scope changes.
export function FlashcardReviewer({ card, onRated, onSkip, onPendingChange }: Props) {
  return card.visual ? (
    <VisualReviewer
      key={card.id}
      card={card}
      onRated={onRated}
      onSkip={onSkip}
      onPendingChange={onPendingChange}
    />
  ) : (
    <TextReviewer key={card.id} card={card} onRated={onRated} onPendingChange={onPendingChange} />
  );
}

function TextReviewer({ card: activeCard, onRated, onPendingChange }: Props) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const elapsed = useReviewSeconds();
  const [showBack, setShowBack] = useState(false);
  const answerRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (showBack) answerRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [showBack]);

  const rateMutation = useMutation({
    mutationFn: async (rating: FsrsRating) => {
      const seconds = elapsed();
      if (seconds) await api.reviewSubmitRating(activeCard.id, rating, seconds);
      else await api.reviewSubmitRating(activeCard.id, rating);
      recordPace("card", seconds);
    },
    onMutate: () => onPendingChange?.(true),
    onSuccess: async () => {
      setShowBack(false);
      await invalidateAfterReviewRating(qc);
      onRated?.();
    },
    onSettled: () => onPendingChange?.(false),
  });
  const { isPending, mutate: submitRating } = rateMutation;
  const studyArea = useStudyArea(isPending ? null : {
    kind: "review", entityId: activeCard.id, courseId: activeCard.courseId,
  });

  useEffect(() => {
    function onKeyDown(e: KeyboardEvent) {
      if (isShortcutBlocked(e) || isPending || e.repeat) return;
      if (e.key === " " || e.code === "Space" || e.key === "Enter") {
        if (isInteractiveControlTarget(e.target) || isInteractiveControlTarget(document.activeElement)) return;
        if (!showBack) {
          studyShortcut(e, studyArea);
          e.preventDefault();
          setShowBack(true);
        }
      } else if (showBack && /^[1-4]$/.test(e.key)) {
        studyShortcut(e, studyArea);
        e.preventDefault();
        submitRating(Number(e.key) as FsrsRating);
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isPending, showBack, studyArea, submitRating]);

  return (
    <>
      {rateMutation.error && (
        <p role="alert" className="rounded-lg bg-destructive/10 p-3 text-sm text-destructive">
          {errorText(rateMutation.error)}
        </p>
      )}
      <Card data-study-area={studyArea} data-testid={`review-card-${activeCard.id}`}>
        <CardHeader className="pb-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <Badge className="bg-muted">
                {t(`review.flashcards.state.${activeCard.state}`)}
              </Badge>
              {activeCard.kpTitle && (
                <Badge className="max-w-full whitespace-normal [overflow-wrap:anywhere] bg-primary/10 text-primary"><DocExcerpt text={activeCard.kpTitle} /></Badge>
              )}
            </div>
            <span className="text-xs text-muted-foreground">
              {t("review.flashcards.stats", {
                reps: activeCard.reps,
                lapses: activeCard.lapses,
              })}
            </span>
          </div>
        </CardHeader>

        <CardContent className="space-y-4">
          <div className="min-w-0 py-3 text-base leading-relaxed [overflow-wrap:anywhere]">
            <DocRenderer content={activeCard.front} />
          </div>

          {!showBack ? (
            <div className="flex flex-wrap items-center gap-2.5">
              <Button
                type="button"
                size="sm"
                data-testid="review-show-answer-btn"
                title={t("review.shortcuts.flipHint")}
                onClick={() => setShowBack(true)}
              >
                <span>{t("review.flashcards.showAnswer")}</span>
                <kbd
                  aria-hidden="true"
                  className="rounded border border-primary-foreground/30 bg-primary-foreground/15 px-1.5 py-0.5 font-mono text-[10px] leading-none"
                >
                  Space
                </kbd>
              </Button>
            </div>
          ) : (
            <div ref={answerRef} className="space-y-4">
              <div
                data-testid="review-card-back"
                className="rounded-xl border border-primary/30 bg-primary/5 p-4"
              >
                <DocRenderer content={activeCard.back} />
              </div>

              <div className="space-y-2">
                <div className="grid grid-cols-2 gap-2 @min-[620px]/review:grid-cols-4">
                  {([1, 2, 3, 4] as const).map((rating) => {
                    const interval = formatIntervalLabel(
                      activeCard.nextIntervalsDays?.[rating],
                      t,
                    );
                    return (
                      <Button
                        key={rating}
                        type="button"
                        variant={rating === 3 ? "default" : "outline"}
                        size="sm"
                        data-testid={`review-rate-${rating}`}
                        title={t("review.shortcuts.rateHint")}
                        disabled={rateMutation.isPending}
                        onClick={() => submitRating(rating)}
                        className="flex h-auto flex-col gap-0.5 py-2"
                      >
                        <span className="inline-flex items-center gap-1.5 font-medium">
                          <kbd
                            aria-hidden="true"
                            className={cn(
                              "rounded border px-1.5 py-0.5 font-mono text-[10px] leading-none",
                              rating === 3
                                ? "border-primary-foreground/30 bg-primary-foreground/15"
                                : "border-border/70 bg-muted/60 text-muted-foreground",
                            )}
                          >
                            {rating}
                          </kbd>
                          <span>{t(`review.flashcards.ratings.${rating}`)}</span>
                        </span>
                        {interval && (
                          <span className="text-[11px] opacity-80">{interval}</span>
                        )}
                      </Button>
                    );
                  })}
                </div>
                <p className="text-xs text-muted-foreground">
                  {t("review.shortcuts.rateHint")}
                </p>
              </div>
            </div>
          )}
        </CardContent>
      </Card>
    </>
  );
}
