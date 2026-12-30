import { DocExcerpt } from "@/components/DocExcerpt";
import { useEffect, useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  Check,
  ChevronDown,
  ChevronRight,
  Loader2,
  RotateCcw,
  Sparkles,
  Wand2,
} from "lucide-react";
import { Link } from "react-router";
import { localizedSkillText, useSkillCatalog } from "@/features/skills/useSkillCatalog";
import { useTranslation } from "react-i18next";
import {
  MAX_ADDON_SKILLS,
  SkillAddonSelector,
  formatSkillStars,
} from "@/components/SkillAddonSelector";
import { useGenerationChapters } from "@/components/useGenerationChapters";
import type { ReviewDocGeneratorFormProps } from "../ReviewDocGeneratorForm";
import { ReviewCustomization, ReviewDetail, ReviewFooter, ReviewGoal, ReviewLanguage } from "./ReviewFormFields";
import { useReviewModels } from "./useReviewQuote";
import { useSourceBusy } from "./PrepareSelection";
import { estimatedPrice } from "@/lib/cost";
import { applyTaskEventToCache, bindWorkspace } from "@/components/TaskDrawer";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Label } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  isAppError,
  type RecommendedSkillItem,
  type RunSkillCommandArgs,
  type SkillView,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

const DETAIL_TIERS = ["brief", "standard", "deep"] as const;

function getDetailParamValues(skill: SkillView | undefined): string[] | null {
  if (!skill || !skill.params || !("detail" in skill.params)) return null;
  const detailDef = skill.params.detail;
  if (
    detailDef &&
    typeof detailDef === "object" &&
    "values" in detailDef &&
    Array.isArray((detailDef as { values: unknown }).values)
  ) {
    return (detailDef as { values: unknown[] }).values.map(String);
  }
  return [...DETAIL_TIERS];
}

// Mount only after the learner chooses the chapter workflow. Recommendations
// use study history that is intentionally absent from the page writer.
export function ChapterReviewEditor({
  generation,
  onLocked,
  scopeKind,
  scopeId,
  materials,
  initialGoalHint = "",
  layout = "inline",
  onTaskStarted,
  onNavigateAway,
  onCancel,
  onStartingChange,
}: ReviewDocGeneratorFormProps & {
  generation: number;
  onLocked: (locked: boolean) => void;
}) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);
  const current = bindWorkspace(qc);
  const writing = useSourceBusy();
  const models = useReviewModels();
  const [enabling, setEnabling] = useState(false);
  const [revision, setRevision] = useState(0);

  const [goalHint, setGoalHint] = useState(initialGoalHint);
  const [debouncedGoalHint, setDebouncedGoalHint] = useState(initialGoalHint);
  const [showAllSkills, setShowAllSkills] = useState(false);
  const [selectedSkillId, setSelectedSkillId] = useState<string>("ks.review.study-guide");
  const [selectedAddonIds, setSelectedAddonIds] = useState<string[]>([]);
  const [detailTier, setDetailTier] = useState<string>("standard");
  const [outLang, setOutLang] = useState<string>("@ui");
  const [customTitle, setCustomTitle] = useState<string>("");
  const [customPrompt, setCustomPrompt] = useState<string>("");
  const [collapsedMaterials, setCollapsedMaterials] = useState<Record<string, boolean>>({});
  const [manualOverride, setManualOverride] = useState<boolean>(false);
  const [starting, setStarting] = useState<boolean>(false);
  const [startError, setStartError] = useState<string | null>(null);

  const readyMaterials = useMemo(
    () => materials.filter((m) => m.parseStatus === "ready"),
    [materials],
  );

  const busy = starting || writing || enabling;
  useEffect(() => {
    onStartingChange?.(busy);
    onLocked(busy);
  }, [onStartingChange, onLocked, busy]);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      setDebouncedGoalHint(goalHint);
    }, 220);
    return () => window.clearTimeout(timer);
  }, [goalHint]);

  const effectiveOutLang =
    outLang === "@ui"
      ? i18n.language.toLowerCase().startsWith("zh")
        ? "zh-CN"
        : "en-US"
      : outLang;

  const skillsQuery = useSkillCatalog(true);
  const sourceKey = readyMaterials.map(({ id, updatedAt }) => [id, updatedAt]);

  const recommendQuery = useQuery({
    queryKey: [
      "reviewSkillRecommend",
      scopeKind,
      scopeId,
      effectiveOutLang,
      debouncedGoalHint.trim(),
      sourceKey,
      generation,
    ],
    queryFn: () =>
      api.skillRecommendForReview({
        scopeKind,
        scopeId,
        outLang: effectiveOutLang,
        goalHint: debouncedGoalHint.trim() || null,
      }),
    enabled: Boolean(scopeId) && readyMaterials.length > 0,
    retry: false,
  });

  const recommendation = recommendQuery.data;

  // Apply smart recommendations automatically until the user manually overrides them.
  useEffect(() => {
    if (!recommendation || manualOverride) return;
    setSelectedSkillId(recommendation.primarySkillId);
    setDetailTier(recommendation.recommendedDetail);
    setSelectedAddonIds(
      recommendation.addonCandidates
        .filter((a) => a.autoSelected)
        .map((a) => a.skillId)
        .slice(0, MAX_ADDON_SKILLS),
    );
  }, [manualOverride, recommendation]);

  const skillMap = useMemo(() => {
    const map = new Map<string, SkillView>();
    for (const s of skillsQuery.data ?? []) {
      map.set(s.id, s);
    }
    return map;
  }, [skillsQuery.data]);

  const fallbackPrimaryCandidates: RecommendedSkillItem[] = useMemo(() => {
    const list = skillsQuery.data ?? [];
    const allowedIds = new Set([
      "ks.review.study-guide",
      "ks.review.cram-sheet",
      "ks.learn.lecture-notes",
    ]);
    return list
      .filter(
        (s) =>
          s.enabled &&
          s.outputType === "document" &&
          s.scope.includes(scopeKind) &&
          (allowedIds.has(s.id) ||
            ((s.source === "custom" || s.source === "skill_md") &&
              (s.stage === "review" || s.stage === "learn" || s.stage === "any"))),
      )
      .map((s) => ({
        skillId: s.id,
        name: localizedSkillText(s.name, i18n.language, s.id),
        source: String(s.source),
        enabled: s.enabled,
        autoSelected: s.id === "ks.review.study-guide",
        reason: localizedSkillText(s.description, i18n.language, ""),
        score: s.id === "ks.review.study-guide" ? 100 : 70,
      }));
  }, [i18n.language, scopeKind, skillsQuery.data]);

  const primaryCandidates =
    recommendation && recommendation.primaryCandidates.length > 0
      ? recommendation.primaryCandidates
      : fallbackPrimaryCandidates;

  const selectedCandidate = primaryCandidates.find((skill) => skill.skillId === selectedSkillId);
  const canCollapseSkills = primaryCandidates.length > 2 && !!selectedCandidate;
  const visibleSkills = canCollapseSkills && !showAllSkills ? [selectedCandidate] : primaryCandidates;

  const addonCandidates = useMemo(
    () =>
      (recommendation?.addonCandidates ?? []).filter(
        (item) => item.skillId !== selectedSkillId,
      ),
    [recommendation, selectedSkillId],
  );

  // Keep selectedSkillId valid if candidates list changes.
  useEffect(() => {
    if (primaryCandidates.length === 0) return;
    if (!primaryCandidates.some((c) => c.skillId === selectedSkillId)) {
      setSelectedSkillId(primaryCandidates[0].skillId);
    }
  }, [primaryCandidates, selectedSkillId]);

  const selectedSkill = skillMap.get(selectedSkillId);
  const detailValues = useMemo(() => getDetailParamValues(selectedSkill), [selectedSkill]);

  const {
    materialGroups, allSectionIds, selectAllChapters, effectiveSelectedSectionIds,
    selected, canSubmitChapters, outlinesPending, retryOutlines,
    handleModeChange, toggleSection, toggleMaterialSections,
  } = useGenerationChapters({
    scopeKind, scopeId, materials: readyMaterials, initialGoalHint,
  });

  const effectiveAddonIds = useMemo(
    () => selectedAddonIds.filter((id) => id !== selectedSkillId).slice(0, MAX_ADDON_SKILLS),
    [selectedAddonIds, selectedSkillId],
  );

  const pendingEnableIds = useMemo(
    () =>
      effectiveAddonIds.filter((id) => {
        const sk = skillMap.get(id);
        if (sk) return !sk.enabled;
        const cand = addonCandidates.find((c) => c.skillId === id);
        return cand ? !cand.enabled : false;
      }),
    [addonCandidates, effectiveAddonIds, skillMap],
  );

  const enabledSelectedAddonIds = useMemo(
    () => effectiveAddonIds.filter((id) => !pendingEnableIds.includes(id)),
    [effectiveAddonIds, pendingEnableIds],
  );

  const mergedCustomPrompt = useMemo(() => {
    const parts = [goalHint.trim(), customPrompt.trim()].filter(Boolean);
    return parts.length > 0 ? parts.join("\n") : null;
  }, [customPrompt, goalHint]);

  // Never estimate a different set of add-ons from the one we will submit.
  // The two built-in chapter skills require the receipt of this exact quote.
  const quoteReady = Boolean(
    selectedCandidate && readyMaterials.length && canSubmitChapters &&
    !pendingEnableIds.length && !enabling && !writing && !skillsQuery.isPending &&
    !recommendQuery.isFetching && debouncedGoalHint === goalHint,
  );
  const request: RunSkillCommandArgs = {
    skillId: selectedSkillId,
    scopeKind,
    scopeId,
    sectionIds: selectAllChapters ? null : effectiveSelectedSectionIds,
    detail: detailValues ? detailTier : null,
    outLang,
    customPrompt: mergedCustomPrompt,
    title: customTitle.trim() || null,
    ...(effectiveAddonIds.length ? { addonSkillIds: effectiveAddonIds } : {}),
  };
  const quote = useQuery({
    queryKey: ["chapterEstimate", generation, sourceKey, request, effectiveOutLang, models, revision],
    queryFn: async ({ signal }) => {
      await new Promise((resolve) => window.setTimeout(resolve, 250));
      signal.throwIfAborted();
      return api.skillEstimateCost(request);
    },
    enabled: quoteReady && !starting,
    retry: false,
    gcTime: 0,
    staleTime: Infinity,
  });
  const estimate = quoteReady && !quote.isFetching && !quote.error ? quote.data : undefined;
  const price = estimatedPrice(estimate);
  const needsModel = isAppError(quote.error) &&
    (quote.error.code === "role_not_configured" || quote.error.code === "no_api_key");
  const canStart = Boolean(estimate && !busy);

  const toggleAddon = (id: string) => {
    setManualOverride(true);
    setSelectedAddonIds((prev) => {
      if (prev.includes(id)) {
        return prev.filter((item) => item !== id);
      }
      if (prev.length >= MAX_ADDON_SKILLS) return prev;
      return [...prev, id];
    });
  };

  const handleSelectorAddonChange = (nextEnabledIds: string[]) => {
    setManualOverride(true);
    const merged: string[] = [];
    for (const id of [...pendingEnableIds, ...nextEnabledIds]) {
      if (id !== selectedSkillId && !merged.includes(id)) {
        merged.push(id);
      }
      if (merged.length >= MAX_ADDON_SKILLS) break;
    }
    setSelectedAddonIds(merged);
  };

  const handleApplyRecommended = () => {
    if (!recommendation) return;
    setManualOverride(false);
    setSelectedSkillId(recommendation.primarySkillId);
    setDetailTier(recommendation.recommendedDetail);
    setSelectedAddonIds(
      recommendation.addonCandidates
        .filter((a) => a.autoSelected)
        .map((a) => a.skillId)
        .slice(0, MAX_ADDON_SKILLS),
    );
  };

  async function enableRecommended() {
    if (busy || !current()) return;
    setEnabling(true);
    setStartError(null);
    try {
      for (const id of pendingEnableIds) {
        const updated = await api.skillToggle(id, true);
        if (!current()) return;
        qc.setQueryData<SkillView[]>(["skills"], (items) =>
          items?.map((item) => item.id === id ? updated : item),
        );
      }
      await qc.invalidateQueries({ queryKey: ["skills"] });
    } catch (err) {
      if (current()) setStartError(errorText(err));
    } finally {
      setEnabling(false);
    }
  }

  async function handleStart() {
    if (!canStart || !estimate || !current()) return;
    setStarting(true);
    setStartError(null);
    try {
      const task = await api.taskStartSkill(
        estimate.chapterQuoteId ? { ...request, chapterQuoteId: estimate.chapterQuoteId } : request,
        (event) => { if (current()) applyTaskEventToCache(qc, event); },
      );
      if (!current()) return;
      void qc.invalidateQueries({ queryKey: ["tasks"] });
      void qc.invalidateQueries({ queryKey: ["artifacts"] });
      openDrawer(task.id);
      onTaskStarted?.(task);
    } catch (err) {
      if (current()) setStartError(errorText(err));
    } finally {
      // A successful request consumed its quote. A failed one may have done
      // so too. Obtain a new estimate before permitting another submission.
      setRevision((value) => value + 1);
      setStarting(false);
    }
  }

  const stats = recommendation?.scopeStats;
  const displayMaterialCount = stats?.materialCount ?? readyMaterials.length;
  const displayPages =
    stats?.totalPages ?? readyMaterials.reduce((sum, m) => sum + Math.max(0, m.pageCount), 0);
  const displaySections = stats?.sectionCount ?? (outlinesPending ? undefined : allSectionIds.length);

  const body = (
    <fieldset disabled={busy}
      className={cn(
        "@container/review-form min-w-0 space-y-5",
        layout === "modal" && "min-h-0 flex-1 overflow-y-auto px-5 py-4",
      )}
    >
      {readyMaterials.length === 0 ? (
        <div
          data-testid="review-doc-no-ready-materials"
          className="flex items-center gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-xs text-amber-900 dark:text-amber-200"
        >
          <AlertCircle className="size-4 shrink-0" />
          <span>{t("review.studyGuide.noReadyMaterials")}</span>
        </div>
      ) : (
        <div
          data-testid="review-doc-scope-summary"
          className="flex flex-wrap items-center gap-2 text-sm"
        >
          <span className="font-medium text-foreground">
            {t(displaySections == null ? "review.studyGuide.scopeMaterials" : "review.studyGuide.scopeSummary", {
              materials: displayMaterialCount,
              pages: displayPages,
              sections: displaySections,
            })}
          </span>
          {stats?.hasFormulas && (
            <Badge className="border-primary/40 bg-primary/10 text-[10px] text-primary">
              {t("review.studyGuide.hasFormulasBadge")}
            </Badge>
          )}
          {stats && (stats.weakKpCount > 0 || stats.openMistakeCount > 0) && (
            <Badge className="border-amber-500/40 bg-amber-500/10 text-[10px] text-amber-800 dark:text-amber-300">
              {t("review.studyGuide.weakSignalsBadge", {
                weak: stats.weakKpCount,
                mistakes: stats.openMistakeCount,
              })}
            </Badge>
          )}
        </div>
      )}

      <ReviewGoal goalHint={goalHint} onChange={(hint) => {
        setManualOverride(false);
        setGoalHint(hint);
      }} />

      {/* Primary Review Skill Selection */}
      <div className="space-y-2">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Label className="flex items-center gap-1.5">
            <Wand2 className="size-3.5 text-primary" />
            {t("review.studyGuide.primarySkillLabel")}
          </Label>
          <div className="flex flex-wrap items-center gap-2">
            {canCollapseSkills && (
              <button
                type="button"
                data-testid="review-primary-toggle"
                aria-expanded={showAllSkills}
                className="text-xs text-primary hover:underline"
                onClick={() => setShowAllSkills((shown) => !shown)}
              >
                {showAllSkills
                  ? t("layout.showLess")
                  : t("layout.showAll", { count: primaryCandidates.length })}
              </button>
            )}
            {manualOverride && recommendation && (
              <button
                type="button"
                data-testid="review-doc-reset-recommended"
                onClick={handleApplyRecommended}
                className="inline-flex items-center gap-1 text-xs text-primary hover:underline"
              >
                <RotateCcw className="size-3" />
                {t("review.studyGuide.resetRecommended")}
              </button>
            )}
            <Link
              to="/skills"
              onClick={onNavigateAway}
              className="text-xs text-primary hover:underline"
            >
              {t("skills.manageLink")}
            </Link>
          </div>
        </div>

        {recommendQuery.isLoading && primaryCandidates.length === 0 ? (
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <Loader2 className="size-3.5 animate-spin" />
            <span>{t("common.loading")}</span>
          </div>
        ) : (
          <div className={cn("grid gap-2.5", visibleSkills.length > 1 && "@min-[640px]/review-form:grid-cols-2")}>
            {visibleSkills.map((cand) => {
              const isSelected = cand.skillId === selectedSkillId;
              const isTopRec = recommendation?.primarySkillId === cand.skillId;
              return (
                <button
                  key={cand.skillId}
                  type="button"
                  data-testid={`review-primary-skill-${cand.skillId}`}
                  aria-pressed={isSelected}
                  onClick={() => {
                    setManualOverride(true);
                    setSelectedSkillId(cand.skillId);
                  }}
                  className={cn(
                    "min-w-0 rounded-xl border p-3 text-left [overflow-wrap:anywhere] transition-colors",
                    isSelected
                      ? "ks-glass-pill border-primary bg-primary/10 ring-1 ring-primary/30"
                      : "ks-glass-surface hover:bg-accent/50",
                  )}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-sm font-medium text-foreground">{cand.name}</span>
                    <div className="flex shrink-0 items-center gap-1">
                      {isTopRec && (
                        <Badge
                          data-testid={`review-primary-recommended-${cand.skillId}`}
                          className="border-primary/40 bg-primary/15 text-[10px] text-primary"
                        >
                          <Sparkles className="mr-0.5 size-2.5" />
                          {t("review.studyGuide.recommendedBadge")}
                        </Badge>
                      )}
                      {cand.source !== "builtin" && (
                        <Badge className="bg-muted text-[10px]">
                          {cand.source === "skill_md"
                            ? t("skills.importedBadge")
                            : t("skills.customBadge")}
                        </Badge>
                      )}
                    </div>
                  </div>
                  <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
                    {cand.reason}
                  </p>
                </button>
              );
            })}
          </div>
        )}
      </div>

      {/* Recommended Companion Review Skills */}
      <details className="space-y-2.5 rounded-xl border border-border px-3 py-2" key={scopeId}>
        <summary className="cursor-pointer text-sm font-medium" data-testid="review-addon-toggle">
          {t("review.studyGuide.addonsTitle")}
          <span className="ml-2 text-xs font-normal text-muted-foreground [overflow-wrap:anywhere]">
            {effectiveAddonIds.map((id) =>
              addonCandidates.find((addon) => addon.skillId === id)?.name
              ?? localizedSkillText(skillMap.get(id)?.name ?? {}, i18n.language, id)
            ).join(i18n.language.startsWith("zh") ? "、" : ", ")}
          </span>
        </summary>
        <p className="text-xs text-muted-foreground">
          {t("review.studyGuide.addonsDesc", { max: MAX_ADDON_SKILLS })}
        </p>

        {addonCandidates.length > 0 && (
          <div className="grid gap-2 @min-[640px]/review-form:grid-cols-2">
            {addonCandidates.map((addon) => {
              const isSelected = effectiveAddonIds.includes(addon.skillId);
              const disabled = !isSelected && effectiveAddonIds.length >= MAX_ADDON_SKILLS;
              const sk = skillMap.get(addon.skillId);
              const isEnabledInDb = sk ? sk.enabled : addon.enabled;
              const stars = sk?.source === "community" ? sk.attribution?.stars : undefined;
              return (
                <button
                  key={addon.skillId}
                  type="button"
                  disabled={disabled}
                  aria-pressed={isSelected}
                  data-testid={`review-addon-rec-${addon.skillId}`}
                  onClick={() => toggleAddon(addon.skillId)}
                  className={cn(
                    "min-w-0 rounded-xl border p-2.5 text-left [overflow-wrap:anywhere] transition-colors",
                    isSelected
                      ? "ks-glass-pill border-primary bg-primary/10 ring-1 ring-primary/25"
                      : "ks-glass-surface hover:border-primary/40 hover:bg-accent/40",
                    disabled && "cursor-not-allowed opacity-45",
                  )}
                >
                  <div className="flex flex-wrap items-center justify-between gap-1.5">
                    <span className="flex min-w-0 items-center gap-1.5 text-xs font-medium text-foreground">
                      {isSelected && <Check className="size-3.5 shrink-0 text-primary" />}
                      <span className="truncate">{addon.name}</span>
                    </span>
                    <div className="flex shrink-0 items-center gap-1">
                      {addon.autoSelected && (
                        <Badge className="border-primary/35 bg-primary/10 text-[10px] text-primary">
                          {t("review.studyGuide.recommendedBadge")}
                        </Badge>
                      )}
                      {!isEnabledInDb && (
                        <Badge className="border-amber-500/35 bg-amber-500/10 text-[10px] text-amber-800 dark:text-amber-300">
                          {t("review.studyGuide.willAutoEnable")}
                        </Badge>
                      )}
                      {stars !== undefined && (
                        <Badge className="border-amber-500/30 bg-amber-500/10 text-[10px] text-amber-800 dark:text-amber-300">
                          ★ {formatSkillStars(stars)}
                        </Badge>
                      )}
                    </div>
                  </div>
                  <p className="mt-1 text-[11px] leading-snug text-muted-foreground">
                    {addon.reason}
                  </p>
                </button>
              );
            })}
          </div>
        )}

        <div className="space-y-1">
          <div className="text-[11px] font-medium text-muted-foreground">
            {t("review.studyGuide.moreAddonsLabel")}
          </div>
          <SkillAddonSelector
            stage="review"
            scopeKind={scopeKind}
            excludeSkillId={selectedSkillId || null}
            selectedIds={enabledSelectedAddonIds}
            onChange={handleSelectorAddonChange}
            compact
          />
        </div>
      </details>

      {pendingEnableIds.length > 0 && (
        <div
          data-testid="review-doc-auto-enable-notice"
          className="rounded-lg border border-sky-500/35 bg-sky-500/10 px-3 py-2 text-[11px] text-sky-900 dark:text-sky-200"
        >
          <span>{t("review.studyGuide.autoEnableNotice", { count: pendingEnableIds.length })}</span>
          <Button
            type="button"
            size="sm"
            variant="outline"
            className="ml-2"
            data-testid="review-enable-recommended"
            disabled={busy}
            onClick={() => void enableRecommended()}
          >
            {enabling ? t("skills.addons.enabling") : t("review.v1.enable")}
          </Button>
        </div>
      )}

      <div className="grid gap-4 @min-[640px]/review-form:grid-cols-2">
        {detailValues && (
          <ReviewDetail detailTier={detailTier} detailValues={detailValues} onChange={(tier) => {
            setManualOverride(true);
            setDetailTier(tier);
          }} />
        )}
        <ReviewLanguage outLang={outLang} onChange={setOutLang} />
      </div>

      {/* Scope chapter filter */}
      {readyMaterials.length > 0 && (
        <div className="space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              data-testid="review-scope-all-btn"
              onClick={() => handleModeChange(true)}
              className={cn(
                "rounded-md border px-3 py-1 text-xs font-medium transition-colors",
                selectAllChapters
                  ? "border-primary bg-primary/10 text-primary"
                  : "border-border text-muted-foreground hover:text-foreground",
              )}
            >
              {t("review.studyGuide.scopeAll")}
            </button>
            <button
              type="button"
              data-testid="review-scope-custom-btn"
              onClick={() => handleModeChange(false)}
              className={cn(
                "rounded-md border px-3 py-1 text-xs font-medium transition-colors",
                !selectAllChapters
                  ? "border-primary bg-primary/10 text-primary"
                  : "border-border text-muted-foreground hover:text-foreground",
              )}
            >
              {t("review.studyGuide.scopeCustom")}
            </button>
          </div>

          {!selectAllChapters && (
            <div className="max-h-48 space-y-2 overflow-y-auto rounded-lg border border-border bg-muted/20 p-2.5">
              {retryOutlines && (
                <button type="button" className="text-xs text-primary underline" onClick={retryOutlines}>
                  {t("generate.retryOutlines")}
                </button>
              )}
              {materialGroups.map((group) => {
                const isCollapsed = collapsedMaterials[group.material.id] ?? false;
                const groupIds = group.allSections.map((s) => s.id);
                const allChecked =
                  groupIds.length > 0 &&
                  groupIds.every((id) => selected.has(id));
                return (
                  <div key={group.material.id} className="space-y-1">
                    <div className="flex items-center justify-between gap-2 text-xs">
                      <button
                        type="button"
                        className="flex min-w-0 items-center gap-1 font-medium text-foreground"
                        onClick={() =>
                          setCollapsedMaterials((prev) => ({
                            ...prev,
                            [group.material.id]: !isCollapsed,
                          }))
                        }
                      >
                        {isCollapsed ? (
                          <ChevronRight className="size-3.5 shrink-0" />
                        ) : (
                          <ChevronDown className="size-3.5 shrink-0" />
                        )}
                        <span className="truncate">{group.material.title}</span>
                      </button>
                      {groupIds.length > 0 && (
                        <button
                          type="button"
                          disabled={outlinesPending}
                          onClick={() => toggleMaterialSections(group.allSections)}
                          className="shrink-0 text-[11px] text-primary hover:underline"
                        >
                          {allChecked ? t("export.deselectAll") : t("export.selectAll")}
                        </button>
                      )}
                    </div>
                    {!isCollapsed && (
                      <div className="space-y-1 pl-4">
                        {group.loading ? (
                          <span className="text-[11px] text-muted-foreground">
                            {t("common.loading")}
                          </span>
                        ) : group.failed ? null : group.allSections.length === 0 ? (
                          <span className="text-[11px] text-muted-foreground">{t("generate.noOutlineHint")}</span>
                        ) : (
                          group.allSections.map((sec) => (
                            <label
                              key={sec.id}
                              style={{ paddingLeft: Math.max(0, sec.level - 1) * 12 }}
                              className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground hover:text-foreground"
                            >
                              <input
                                type="checkbox"
                                checked={selected.has(sec.id)}
                                disabled={outlinesPending}
                                onChange={() => toggleSection(sec.id)}
                                className="size-3.5 rounded border-input accent-primary"
                              />
                              <span className="min-w-0 break-words py-1"><DocExcerpt text={sec.title} /></span>
                              <span className="ml-auto shrink-0 text-[10px]">
                                p.{sec.pageStart}–{sec.pageEnd}
                              </span>
                            </label>
                          ))
                        )}
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </div>
      )}

      <ReviewCustomization
        customTitle={customTitle}
        customPrompt={customPrompt}
        setCustomTitle={setCustomTitle}
        setCustomPrompt={setCustomPrompt}
      />

      {startError && (
        <div
          role="alert"
          data-testid="review-doc-start-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
        >
          {startError}
        </div>
      )}
    </fieldset>
  );

  const footer = (
    <ReviewFooter
      layout={layout}
      onCancel={onCancel}
      canStart={canStart}
      busy={busy}
      starting={starting}
      onSubmit={() => void handleStart()}
    >
      {quoteReady && (
        <div
          data-testid="review-doc-cost-estimate"
          role="status"
          className="mr-auto min-w-0 text-xs leading-5 tabular-nums text-muted-foreground"
        >
          {quote.isFetching ? t("generate.estimatingCost") : needsModel ? (
            <Link to="/settings?tab=models" onClick={onNavigateAway}
              className="font-medium text-primary-text hover:underline">
              {t("generate.configureModel")}
            </Link>
          ) : quote.error ? (
            <>
              {errorText(quote.error)}
              <Button type="button" size="sm" variant="ghost" onClick={() => void quote.refetch()}>
                {t("review.v1.retry")}
              </Button>
            </>
          ) : price ? t("generate.estimateCostCny", { cost: price }) : t("generate.costUnavailable")}
        </div>
      )}
    </ReviewFooter>
  );

  if (layout === "modal") {
    return (
      <>
        {body}
        {footer}
      </>
    );
  }

  return (
    <div className="space-y-5">
      {body}
      {footer}
    </div>
  );
}
