import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { save } from "@tauri-apps/plugin-dialog";
import {
  BookOpen,
  BookOpenCheck,
  CheckCircle2,
  Download,
  ExternalLink,
  Layers,
  Network,
  Repeat,
  SlidersHorizontal,
  Sparkles,
} from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/common";
import { DocRenderer } from "@/components/DocRenderer";
import { ExportModal } from "@/components/ExportModal";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardHeader } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { KnowledgeGraphView } from "@/features/review/KnowledgeGraphView";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type AnkiExportFormat,
  type ExportAnkiResult,
  type FsrsRating,
  type Material,
} from "@/lib/ipc";
import { invalidateAfterReviewRating } from "@/lib/learningCacheSync";
import {
  isInteractiveControlTarget,
  isShortcutBlocked,
} from "@/lib/learningShortcuts";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

export interface ReviewPanelProps {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  materials: Material[];
  onOpenPractice?: (opts?: { kpId?: string }) => void;
}

type ReviewSubTab = "flashcards" | "graph" | "cram";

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

export function ReviewPanel({
  scopeKind,
  scopeId,
  courseId,
  materialId,
  planId,
  materials,
  onOpenPractice,
}: ReviewPanelProps) {
  const { t, i18n } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const effectiveCourseId = courseId ?? materials[0]?.courseId ?? null;
  const graphCourseId = planId ? (courseId ?? null) : effectiveCourseId;
  const effectiveOutLang = i18n.language.startsWith("zh") ? "zh-CN" : "en-US";

  const [subTab, setSubTab] = useState<ReviewSubTab>("flashcards");
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);
  const [showBack, setShowBack] = useState(false);
  const answerRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (showBack) answerRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [showBack]);
  const [cardToolsOpen, setCardToolsOpen] = useState(false);
  const [ankiFormat, setAnkiFormat] = useState<AnkiExportFormat>("apkg");
  const [ankiResult, setAnkiResult] = useState<ExportAnkiResult | null>(null);
  const [ankiError, setAnkiError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [selectedCramId, setSelectedCramId] = useState<string>("");
  const [cramExportOpen, setCramExportOpen] = useState(false);
  const [studyGuideModalOpen, setStudyGuideModalOpen] = useState(false);
  const readyMaterials = useMemo(
    () => materials.filter((m) => m.parseStatus === "ready"),
    [materials],
  );

  const dueCardsQuery = useQuery({
    queryKey: [
      "reviewDueCards",
      { courseId: planId ? null : effectiveCourseId, planId: planId ?? null },
    ],
    queryFn: async () =>
      (await api.reviewDueCards({
        courseId: planId ? null : effectiveCourseId,
        planId: planId ?? null,
        limit: 50,
      })) ?? [],
    enabled: Boolean(effectiveCourseId || planId),
  });

  const flashcardsQuery = useQuery({
    queryKey: [
      "flashcards",
      { courseId: planId ? null : effectiveCourseId, planId: planId ?? null },
    ],
    queryFn: async () =>
      (await api.flashcardsList({
        courseId: planId ? null : effectiveCourseId,
        planId: planId ?? null,
      })) ?? [],
    enabled: Boolean(effectiveCourseId || planId),
  });

  const cramArtifactsQuery = useQuery({
    queryKey: [
      "artifacts",
      {
        courseId: planId || materialId ? null : effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        stage: "review",
      },
    ],
    queryFn: async () =>
      (await api.artifactsList({
        courseId: planId || materialId ? null : effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        stage: "review",
      })) ?? [],
    enabled: Boolean(effectiveCourseId || materialId || planId),
  });

  const cramArtifacts = useMemo(() => cramArtifactsQuery.data ?? [], [cramArtifactsQuery.data]);
  const activeCramId =
    selectedCramId && cramArtifacts.some((a) => a.id === selectedCramId)
      ? selectedCramId
      : cramArtifacts[0]?.id ?? "";

  const cramDetailQuery = useQuery({
    queryKey: ["artifact", activeCramId],
    queryFn: () => api.artifactGet(activeCramId),
    enabled: Boolean(subTab === "cram" && activeCramId),
  });

  const generateFlashcardsMutation = useMutation({
    mutationFn: () =>
      api.taskStartSkill(
        {
          skillId: "ks.review.flashcards",
          scopeKind,
          scopeId,
          outLang: effectiveOutLang,
          ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => setActionError(null),
    onSuccess: (task) => openDrawer(task.id),
    onError: (err) => setActionError(errorText(err)),
  });

  const generateCramMutation = useMutation({
    mutationFn: () =>
      api.taskStartSkill(
        {
          skillId: "ks.review.cram-sheet",
          scopeKind,
          scopeId,
          detail: "standard",
          outLang: effectiveOutLang,
          ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => setActionError(null),
    onSuccess: (task) => openDrawer(task.id),
    onError: (err) => setActionError(errorText(err)),
  });

  const rateMutation = useMutation({
    mutationFn: ({ cardId, rating }: { cardId: string; rating: FsrsRating }) =>
      api.reviewSubmitRating(cardId, rating),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setShowBack(false);
      await invalidateAfterReviewRating(qc);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const exportAnkiMutation = useMutation({
    mutationFn: async (fmt: AnkiExportFormat) => {
      const ext = fmt === "apkg" ? "apkg" : "csv";
      const picked = await save({
        defaultPath: `knowstar-flashcards.${ext}`,
        filters: [{ name: fmt.toUpperCase(), extensions: [ext] }],
      });
      if (!picked || typeof picked !== "string") {
        return null;
      }
      return api.exportAnki({
        courseId: planId ? null : effectiveCourseId,
        planId: planId ?? null,
        format: fmt,
        outputPath: picked,
      });
    },
    onMutate: () => {
      setAnkiError(null);
      setAnkiResult(null);
    },
    onSuccess: (res) => {
      if (res) setAnkiResult(res);
    },
    onError: (err) => setAnkiError(errorText(err)),
  });

  const dueCards = useMemo(() => dueCardsQuery.data ?? [], [dueCardsQuery.data]);
  const totalFlashcards = (flashcardsQuery.data ?? []).length;
  const activeCard = dueCards[0] ?? null;
  const activeCardId = activeCard?.id ?? null;

  const { isPending: isRatingCard, mutate: submitCardRating } = rateMutation;

  useEffect(() => {
    setShowBack(false);
  }, [activeCardId]);

  useEffect(() => {
    if (subTab !== "flashcards" || !activeCardId || cramExportOpen || studyGuideModalOpen) {
      return;
    }

    const onKeyDown = (e: KeyboardEvent) => {
      if (isShortcutBlocked(e)) {
        return;
      }

      if (e.key === " " || e.code === "Space" || e.key === "Enter") {
        const activeEl = typeof document !== "undefined" ? document.activeElement : null;
        if (isInteractiveControlTarget(e.target) || isInteractiveControlTarget(activeEl)) {
          return;
        }
        if (!showBack) {
          e.preventDefault();
          setShowBack(true);
        }
        return;
      }

      if (
        showBack &&
        !isRatingCard &&
        (e.key === "1" || e.key === "2" || e.key === "3" || e.key === "4")
      ) {
        e.preventDefault();
        submitCardRating({
          cardId: activeCardId,
          rating: Number(e.key) as FsrsRating,
        });
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    activeCardId,
    cramExportOpen,
    isRatingCard,
    showBack,
    studyGuideModalOpen,
    subTab,
    submitCardRating,
  ]);

  return (
    <div className="@container/review min-w-0 space-y-4" data-testid="review-panel">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-lg font-semibold @max-[720px]/review:sr-only">{t("review.title")}</h2>
        <div className="flex flex-wrap gap-2">
          <Button
            type="button"
            size="sm"
            variant={subTab === "flashcards" ? "default" : "outline"}
            data-testid="review-subtab-flashcards"
            aria-pressed={subTab === "flashcards"}
            onClick={() => setSubTab("flashcards")}
          >
            <Repeat className="size-4" />
            {t("review.tabs.flashcards")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant={subTab === "graph" ? "default" : "outline"}
            data-testid="review-subtab-graph"
            aria-pressed={subTab === "graph"}
            onClick={() => setSubTab("graph")}
          >
            <Network className="size-4" />
            {t("review.tabs.graph")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant={subTab === "cram" ? "default" : "outline"}
            data-testid="review-subtab-cram"
            aria-pressed={subTab === "cram"}
            onClick={() => setSubTab("cram")}
          >
            <BookOpen className="size-4" />
            {t("review.tabs.cram")}
          </Button>
        </div>
      </div>

      {actionError && (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
        >
          {actionError}
        </div>
      )}

      {subTab === "cram" && (
        <SkillAddonSelector
          stage="review"
          scopeKind={scopeKind}
          selectedIds={addonSkillIds}
          onChange={setAddonSkillIds}
          compact
        />
      )}

      {/* Sub-tab 1: FSRS Flashcard Reviewer & Anki Export */}
      {subTab === "flashcards" && (
        <div className="space-y-4" data-testid="review-flashcards-section">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-2">
              <span className="text-sm font-medium text-muted-foreground @max-[720px]/review:sr-only">{t("review.flashcards.title")}</span>
              <Badge className="bg-primary/10 text-primary">
                {t("review.flashcards.dueCount", { count: dueCards.length })}
              </Badge>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                size="sm"
                variant={activeCard ? "outline" : "default"}
                data-testid="review-generate-flashcards-btn"
                disabled={generateFlashcardsMutation.isPending}
                onClick={() => generateFlashcardsMutation.mutate()}
              >
                <Sparkles className="size-4" />
                {generateFlashcardsMutation.isPending
                  ? t("review.flashcards.generating")
                  : t("review.flashcards.generate")}
              </Button>
              <Button
                type="button"
                size="sm"
                variant={cardToolsOpen ? "secondary" : "outline"}
                aria-expanded={cardToolsOpen}
                aria-controls="review-card-tools"
                data-testid="review-card-tools-toggle"
                onClick={() => setCardToolsOpen(!cardToolsOpen)}
              >
                <SlidersHorizontal />
                {t("review.cardTools")}
              </Button>
            </div>
          </div>
          <div id="review-card-tools" hidden={!cardToolsOpen} className="ks-glass-chrome space-y-3 rounded-xl border p-4">
            <p className="text-sm text-muted-foreground">{t("review.flashcards.desc")}</p>
            <SkillAddonSelector
              stage="review"
              scopeKind={scopeKind}
              selectedIds={addonSkillIds}
              onChange={setAddonSkillIds}
              compact
            />
            <div className="flex flex-wrap items-center gap-2">
              <Select
                aria-label={t("review.anki.title")}
                value={ankiFormat}
                onChange={(e) => setAnkiFormat(e.target.value as AnkiExportFormat)}
                className="h-9 w-auto max-w-full text-sm"
              >
                <option value="apkg">{t("review.anki.formatApkg")}</option>
                <option value="csv">{t("review.anki.formatCsv")}</option>
              </Select>

              <Button
                type="button"
                size="sm"
                variant="outline"
                data-testid="review-export-anki-btn"
                disabled={totalFlashcards === 0 || exportAnkiMutation.isPending}
                onClick={() => exportAnkiMutation.mutate(ankiFormat)}
              >
                <Download className="size-3.5" />
                {exportAnkiMutation.isPending
                  ? t("review.anki.exporting")
                  : t("review.anki.export")}
              </Button>
            </div>
          </div>

          {ankiError && (
            <div
              role="alert"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
            >
              {ankiError}
            </div>
          )}

          {ankiResult && (
            <div
              data-testid="review-anki-export-success"
              className="space-y-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-2.5 text-xs text-emerald-700 dark:text-emerald-300"
            >
              <div className="flex items-center gap-1.5 font-medium">
                <CheckCircle2 className="size-4 shrink-0" />
                <span>{t("review.anki.success", { count: ankiResult.cardCount })}</span>
              </div>
              <code className="ks-glass-surface block break-all rounded border px-2 py-1 text-[11px] text-foreground">
                {ankiResult.outputPath}
              </code>
            </div>
          )}

          {dueCardsQuery.isLoading ? (
            <div className="py-10 text-center text-sm text-muted-foreground">
              {t("common.loading")}
            </div>
          ) : dueCardsQuery.error ? (
            <div
              role="alert"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive"
            >
              {errorText(dueCardsQuery.error)}
            </div>
          ) : !activeCard ? (
            <EmptyState
              icon={Layers}
              title={
                totalFlashcards > 0
                  ? t("review.flashcards.allCaughtUp")
                  : t("review.flashcards.empty")
              }
              description={totalFlashcards > 0 ? t("review.flashcards.caughtUpDesc") : t("review.flashcards.emptyDesc")}
            />
          ) : (
            <Card data-testid={`review-card-${activeCard.id}`}>
              <CardHeader className="pb-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-1.5">
                    <Badge className="bg-muted">
                      {t(`review.flashcards.state.${activeCard.state}`)}
                    </Badge>
                    {activeCard.kpTitle && (
                      <Badge className="max-w-full whitespace-normal [overflow-wrap:anywhere] bg-primary/10 text-primary">{activeCard.kpTitle}</Badge>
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
                              onClick={() =>
                                rateMutation.mutate({ cardId: activeCard.id, rating })
                              }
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
          )}
        </div>
      )}

      {/* Sub-tab 2: Knowledge Graph & Mindmap Export */}
      {subTab === "graph" && (
        <KnowledgeGraphView
          courseId={graphCourseId}
          materialId={materialId}
          planId={planId}
          onPracticeKp={(kpId) => onOpenPractice?.({ kpId })}
        />
      )}

      {/* Sub-tab 3: Exam Cram Sheet */}
      {subTab === "cram" && (
        <div className="space-y-4" data-testid="review-cram-section">
          <div className="ks-glass-chrome flex flex-wrap items-center justify-between gap-3 rounded-2xl border p-4">
            <div className="space-y-0.5">
              <div className="text-sm font-semibold">{t("review.cram.title")}</div>
              <p className="text-xs text-muted-foreground">{t("review.cram.desc")}</p>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                size="sm"
                data-testid="review-generate-study-guide-btn"
                disabled={readyMaterials.length === 0}
                onClick={() => setStudyGuideModalOpen(true)}
              >
                <BookOpenCheck className="size-4" />
                {t("review.studyGuide.generateAction")}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-testid="review-generate-cram-btn"
                disabled={generateCramMutation.isPending}
                onClick={() => generateCramMutation.mutate()}
              >
                <Sparkles className="size-4" />
                {generateCramMutation.isPending
                  ? t("review.cram.generating")
                  : t("review.cram.generate")}
              </Button>
            </div>
          </div>

          {cramArtifactsQuery.isLoading ? (
            <div className="py-10 text-center text-sm text-muted-foreground">
              {t("common.loading")}
            </div>
          ) : cramArtifacts.length === 0 ? (
            <EmptyState
              icon={BookOpen}
              title={t("review.cram.empty")}
              description={t("review.cram.emptyDesc")}
            />
          ) : (
            <Card>
              <CardHeader className="pb-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex min-w-0 flex-wrap items-center gap-2">
                    <Select
                      aria-label={t("review.cram.selectArtifact")}
                      value={activeCramId}
                      onChange={(e) => setSelectedCramId(e.target.value)}
                      className="h-8 max-w-sm text-xs"
                    >
                      {cramArtifacts.map((a) => (
                        <option key={a.id} value={a.id}>
                          {a.title}
                        </option>
                      ))}
                    </Select>
                    {cramDetailQuery.data?.summary.skillId && (
                      <Badge className="bg-muted text-[10px]">
                        {cramDetailQuery.data.summary.skillId}
                      </Badge>
                    )}
                  </div>

                  {activeCramId && (
                    <div className="flex items-center gap-2">
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        onClick={() => setCramExportOpen(true)}
                      >
                        <Download className="size-3.5" />
                        {t("export.action")}
                      </Button>
                      <Link
                        to={`/artifacts/${activeCramId}`}
                        className={cn(buttonVariants({ variant: "outline", size: "sm" }))}
                      >
                        <ExternalLink className="size-3.5" />
                        {t("review.cram.openFull")}
                      </Link>
                    </div>
                  )}
                </div>
              </CardHeader>
              <CardContent>
                {cramDetailQuery.isLoading ? (
                  <div className="py-8 text-center text-xs text-muted-foreground">
                    {t("common.loading")}
                  </div>
                ) : cramDetailQuery.error ? (
                  <div
                    role="alert"
                    className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
                  >
                    {errorText(cramDetailQuery.error)}
                  </div>
                ) : cramDetailQuery.data ? (
                  <DocRenderer
                    content={cramDetailQuery.data.contentMd}
                    citations={cramDetailQuery.data.citations}
                  />
                ) : null}
              </CardContent>
            </Card>
          )}

          {cramExportOpen && cramDetailQuery.data && (
            <ExportModal
              isOpen={cramExportOpen}
              onClose={() => setCramExportOpen(false)}
              artifacts={[cramDetailQuery.data.summary]}
            />
          )}

          <ReviewDocGeneratorModal
            isOpen={studyGuideModalOpen}
            onClose={() => setStudyGuideModalOpen(false)}
            scopeKind={scopeKind}
            scopeId={scopeId}
            materials={materials}
          />
        </div>
      )}
    </div>
  );
}
