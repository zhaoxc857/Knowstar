import { useMemo, useState } from "react";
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
import { useSkillNames } from "@/features/skills/useSkillCatalog";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/common";
import { StudyDocument } from "@/components/StudyDocument";
import { DocExcerpt } from "@/components/DocRenderer";
import { GuidePractice } from "@/components/review/GuideQuestion";
import { ReviewCoverage, ReviewVersion } from "@/components/review/ReviewSourceBlock";
import { useReviewPublication, useReviewReading } from "@/components/review/reviewMeta";
import { ExportModal } from "@/components/ExportModal";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardHeader } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { GuideInspector } from "@/features/artifacts/GuideInspector";
import { KnowledgeGraphView } from "@/features/review/KnowledgeGraphView";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type AnkiExportFormat,
  type ExportAnkiResult,
  type Material,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { FlashcardReviewer } from "./FlashcardReviewer";
import { ReviewSprint, type RenderFlashcards } from "./ReviewSprint";
import { SPRINT_CARD_LIMIT } from "./sprintPlanner";
import { useSprintCopy } from "./sprintCopy";

export interface ReviewPanelProps {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  materials: Material[];
  initialFlashcardId?: string | null;
  onOpenPractice?: (opts?: { kpId?: string }) => void;
}

type ReviewSubTab = "flashcards" | "graph" | "cram";

export function ReviewPanel({
  scopeKind: requestedKind,
  scopeId: requestedId,
  courseId,
  materialId: linkedMaterial,
  planId: linkedPlan,
  materials,
  initialFlashcardId,
  onOpenPractice,
}: ReviewPanelProps) {
  const { t, i18n } = useTranslation();
  const copy = useSprintCopy();
  const qc = useQueryClient();
  const reading = useReviewReading();
  const errorText = useErrorText();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const materialId = requestedKind === "material" ? requestedId : linkedMaterial;
  const planId = requestedKind === "plan" ? requestedId : linkedPlan;
  const effectiveCourseId = requestedKind === "course"
    ? requestedId
    : courseId ?? materials[0]?.courseId ?? null;
  // A standalone course can own older cards with no material link. Only its
  // due queue may use that course. Creation, counts and exports stay file-scoped.
  const standaloneId = requestedKind === "course" && !planId ? materialId : null;
  const scopeKind = standaloneId ? "material" : requestedKind;
  const scopeId = standaloneId || requestedId;
  const graphCourseId = planId ? (courseId ?? null) : effectiveCourseId;
  const effectiveOutLang = i18n.language.startsWith("zh") ? "zh-CN" : "en-US";

  const [subTab, setSubTab] = useState<ReviewSubTab>(reading.bookmark && !initialFlashcardId ? "cram" : "flashcards");
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);
  const [skipped, setSkipped] = useState<string[]>([]);
  const [isRating, setIsRating] = useState(false);
  const [cardToolsOpen, setCardToolsOpen] = useState(false);
  const [ankiFormat, setAnkiFormat] = useState<AnkiExportFormat>("apkg");
  const [ankiResult, setAnkiResult] = useState<ExportAnkiResult | null>(null);
  const [ankiError, setAnkiError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [cramExportOpen, setCramExportOpen] = useState(false);
  const [generator, setGenerator] = useState<"layered" | "cram" | null>(null);
  const studyGuideModalOpen = generator !== null;
  const readyMaterials = useMemo(
    () => materials.filter((m) => m.parseStatus === "ready"),
    [materials],
  );

  const cardScope = {
    courseId: planId ? null : effectiveCourseId,
    planId: planId ?? null,
    ...(scopeKind === "material" ? { materialId: materialId ?? scopeId } : {}),
  };
  const canReadCards =
    scopeKind === "material" ? Boolean(cardScope.materialId) : Boolean(effectiveCourseId || planId);
  const dueScope =
    standaloneId &&
    courseId === requestedId &&
    materials.length === 1 &&
    materials[0].id === standaloneId &&
    materials[0].courseId === courseId
      ? { courseId, planId: null }
      : cardScope;

  const flashcardsQuery = useQuery({
    queryKey: ["flashcards", cardScope],
    queryFn: async () => (await api.flashcardsList(cardScope)) ?? [],
    enabled: canReadCards,
  });

  const documentScope = {
    courseId: planId || materialId ? null : effectiveCourseId,
    materialId: materialId ?? null,
    planId: planId ?? null,
    stage: "review",
  };
  const cramArtifactsQuery = useQuery({
    queryKey: ["artifacts", documentScope],
    queryFn: async () => (await api.artifactsList(documentScope)) ?? [],
    enabled: Boolean(effectiveCourseId || materialId || planId),
  });

  const cramArtifacts = useMemo(() => cramArtifactsQuery.data ?? [], [cramArtifactsQuery.data]);
  const publication = useReviewPublication(cramArtifacts, reading.bookmark?.artifactId, subTab === "cram");
  const { activeId: activeCramId, detail: cramDetail } = publication;
  const review = reading.context(activeCramId, cramDetail);

  const skillNames = useSkillNames(!!cramDetail);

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
        ...cardScope,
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

  const totalFlashcards = (flashcardsQuery.data ?? []).length;
  const linkedCard = initialFlashcardId && flashcardsQuery.data?.find(card => card.id === initialFlashcardId);
  const hasTextCards = flashcardsQuery.data?.some((card) => !card.visual);

  const renderFlashcards: RenderFlashcards = (dueCardsQuery, planner) => {
    const dueCards = dueCardsQuery.data ?? [];
    const activeCard = dueCards.find((card) => !skipped.includes(card.id));
    return (
      <>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-sm font-medium text-muted-foreground @max-[720px]/review:sr-only">{t("review.flashcards.title")}</span>
            <Badge className="bg-primary/10 text-primary">
              {t("review.flashcards.dueCount", { count: dueCards.length })}{dueCards.length >= SPRINT_CARD_LIMIT && "+"}
            </Badge>
          </div>
          <div className="flex flex-wrap items-center gap-2 @max-[456px]/review:gap-1 @max-[456px]/review:[&_button]:px-2 @max-[456px]/review:[&_button]:text-xs @max-[456px]/review:[&_svg]:hidden">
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
              disabled={!hasTextCards || exportAnkiMutation.isPending}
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
              disabled={!hasTextCards || exportAnkiMutation.isPending}
              onClick={() => exportAnkiMutation.mutate(ankiFormat)}
            >
              <Download className="size-3.5" />
              {exportAnkiMutation.isPending
                ? t("review.anki.exporting")
                : t("review.anki.export")}
            </Button>
            <span className="text-xs text-muted-foreground">{copy.ankiNote}</span>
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

        {planner}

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
        ) : !activeCard && dueCards.length > 0 ? (
          <Button type="button" variant="outline" onClick={() => setSkipped([])}>
            {copy.visualRetry}
          </Button>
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
          <FlashcardReviewer
            card={activeCard}
            onSkip={() => setSkipped((current) => [...current, activeCard.id])}
            onPendingChange={setIsRating}
          />
        )}
      </>
    );
  };

  return (
    <div className="@container/review min-w-0 space-y-4" data-testid="review-panel">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <h2 className="text-lg font-semibold @max-[720px]/review:sr-only">{t("review.title")}</h2>
        <div className={cn(
          "flex flex-wrap gap-2 @max-[456px]/review:w-full @max-[456px]/review:flex-nowrap @max-[456px]/review:gap-1",
          "@max-[456px]/review:[&_button]:min-w-0 @max-[456px]/review:[&_button]:flex-auto @max-[456px]/review:[&_button]:px-1",
          "@max-[456px]/review:[&_button]:text-xs @max-[456px]/review:[&_button]:whitespace-normal @max-[456px]/review:[&_svg]:hidden",
        )}>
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

      {/* Sub-tab 1: FSRS Flashcard Reviewer & Anki Export */}
      {subTab === "flashcards" && (
        <div className="space-y-4" data-testid="review-flashcards-section">
            {linkedCard && !linkedCard.visual && <Card className="space-y-2 p-4 text-sm [overflow-wrap:anywhere]">
              <h3 className="text-xs text-muted-foreground">{t("workspaceAgent.open.flashcard")}</h3>
              <DocExcerpt text={linkedCard.front} />
              <details>
                <summary className="cursor-pointer text-primary-text">{t("workspaceAgent.back")}</summary>
                <DocExcerpt text={linkedCard.back} />
              </details>
            </Card>}
          <ReviewSprint key={`${scopeKind}:${scopeId}`} scope={cardScope} dueScope={dueScope} disabled={isRating}>
            {renderFlashcards}
          </ReviewSprint>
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
                onClick={() => setGenerator("layered")}
              >
                <BookOpenCheck className="size-4" />
                {t("review.studyGuide.generateAction")}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-testid="review-generate-cram-btn"
                disabled={readyMaterials.length === 0}
                onClick={() => setGenerator("cram")}
              >
                <Sparkles className="size-4" />
                {t("review.cram.generate")}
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
                      disabled={publication.pending}
                      onChange={(e) => {
                        const item = cramArtifacts.find((a) => a.id === e.target.value);
                        if (item) publication.select(item);
                      }}
                      className="h-8 max-w-sm text-xs"
                    >
                      {cramArtifacts.map((a, index) => (
                        <option key={a.id} value={a.id}>
                          {publication.labels[index]}
                        </option>
                      ))}
                    </Select>
                    {cramDetail?.summary.skillId && (
                      <Badge className="bg-muted text-[10px]" title={cramDetail.summary.skillId}>
                        {skillNames.get(cramDetail.summary.skillId) ?? cramDetail.summary.skillId}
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
                <ReviewVersion review={review} publication={publication} items={cramArtifacts} />
                {publication.loading ? (
                  <div className="py-8 text-center text-xs text-muted-foreground">
                    {t("common.loading")}
                  </div>
                ) : cramDetail ? (
                  <div className="min-w-0 space-y-4">
                    {!review && cramDetail.summary.skillId === "ks.review.study-guide" && (
                      <GuideInspector key={activeCramId} artifact={cramDetail} />
                    )}
                    <ReviewCoverage review={review} />
                    <StudyDocument
                      summary={cramDetail.summary}
                      review={review}
                      reviewPractice={<GuidePractice summary={cramDetail.summary} onOpen={onOpenPractice} />}
                      content={cramDetail.contentMd}
                      citations={cramDetail.citations}
                    />
                  </div>
                ) : null}
              </CardContent>
            </Card>
          )}

          {cramExportOpen && cramDetail && (
            <ExportModal
              isOpen={cramExportOpen}
              onClose={() => setCramExportOpen(false)}
              artifacts={[cramDetail.summary]}
            />
          )}

          <ReviewDocGeneratorModal
            isOpen={studyGuideModalOpen}
            initialStyle={generator ?? undefined}
            onClose={() => setGenerator(null)}
            scopeKind={scopeKind}
            scopeId={scopeId}
            materials={materials}
          />
        </div>
      )}
    </div>
  );
}
