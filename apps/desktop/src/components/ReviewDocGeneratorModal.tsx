import { useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { useQueries, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  BookOpenCheck,
  Check,
  ChevronDown,
  ChevronRight,
  Coins,
  Loader2,
  RotateCcw,
  Sparkles,
  Wand2,
  X,
} from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import {
  MAX_ADDON_SKILLS,
  SkillAddonSelector,
  formatSkillStars,
} from "@/components/SkillAddonSelector";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  isAppError,
  type Material,
  type MaterialDetail,
  type RecommendedSkillItem,
  type RunSkillCommandArgs,
  type SectionNode,
  type SkillView,
  type TaskView,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

export interface ReviewDocGeneratorModalProps {
  isOpen: boolean;
  onClose: () => void;
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  scopeLabel?: string | null;
  materials: Material[];
  initialGoalHint?: string;
  onTaskStarted?: (task: TaskView) => void;
}

const DETAIL_TIERS = ["brief", "standard", "deep"] as const;

const GOAL_PRESETS = [
  { key: "comprehensive", hintKey: "review.studyGuide.presets.comprehensiveHint" },
  { key: "cram", hintKey: "review.studyGuide.presets.cramHint" },
  { key: "deepFormula", hintKey: "review.studyGuide.presets.deepFormulaHint" },
  { key: "obsidian", hintKey: "review.studyGuide.presets.obsidianHint" },
] as const;

function localizedSkillText(
  map: Record<string, string>,
  lang: string,
  fallback: string,
): string {
  return map[lang] ?? map["en-US"] ?? map["zh-CN"] ?? Object.values(map)[0] ?? fallback;
}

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

export function ReviewDocGeneratorModal({
  isOpen,
  onClose,
  scopeKind,
  scopeId,
  scopeLabel,
  materials,
  initialGoalHint = "",
  onTaskStarted,
}: ReviewDocGeneratorModalProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const [goalHint, setGoalHint] = useState(initialGoalHint);
  const [debouncedGoalHint, setDebouncedGoalHint] = useState(initialGoalHint);
  const [selectedSkillId, setSelectedSkillId] = useState<string>("ks.review.study-guide");
  const [selectedAddonIds, setSelectedAddonIds] = useState<string[]>([]);
  const [detailTier, setDetailTier] = useState<string>("standard");
  const [outLang, setOutLang] = useState<string>("@ui");
  const [customTitle, setCustomTitle] = useState<string>("");
  const [customPrompt, setCustomPrompt] = useState<string>("");
  const [selectAllChapters, setSelectAllChapters] = useState<boolean>(true);
  const [selectedSectionIds, setSelectedSectionIds] = useState<string[]>([]);
  const [collapsedMaterials, setCollapsedMaterials] = useState<Record<string, boolean>>({});
  const [manualOverride, setManualOverride] = useState<boolean>(false);
  const [starting, setStarting] = useState<boolean>(false);
  const [startError, setStartError] = useState<string | null>(null);

  const readyMaterials = useMemo(
    () => materials.filter((m) => m.parseStatus === "ready"),
    [materials],
  );

  // Reset modal transient state each time it opens or targets a new scope.
  useEffect(() => {
    if (!isOpen) return;
    setGoalHint(initialGoalHint);
    setDebouncedGoalHint(initialGoalHint);
    setManualOverride(false);
    setSelectAllChapters(true);
    setSelectedSectionIds([]);
    setCollapsedMaterials({});
    setCustomTitle("");
    setCustomPrompt("");
    setStartError(null);
  }, [initialGoalHint, isOpen, scopeId, scopeKind]);

  useEffect(() => {
    if (!isOpen) return;
    const timer = window.setTimeout(() => {
      setDebouncedGoalHint(goalHint);
    }, 220);
    return () => window.clearTimeout(timer);
  }, [goalHint, isOpen]);

  // Close on Escape key while open.
  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !starting) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isOpen, onClose, starting]);

  const effectiveOutLang =
    outLang === "@ui"
      ? i18n.language.toLowerCase().startsWith("zh")
        ? "zh-CN"
        : "en-US"
      : outLang;

  const skillsQuery = useQuery({
    queryKey: ["skills"],
    queryFn: async () => (await api.skillList()) ?? [],
    enabled: isOpen,
  });

  const recommendQuery = useQuery({
    queryKey: [
      "reviewSkillRecommend",
      scopeKind,
      scopeId,
      effectiveOutLang,
      debouncedGoalHint.trim(),
      readyMaterials.length,
    ],
    queryFn: () =>
      api.skillRecommendForReview({
        scopeKind,
        scopeId,
        outLang: effectiveOutLang,
        goalHint: debouncedGoalHint.trim() || null,
      }),
    enabled: isOpen && Boolean(scopeId) && readyMaterials.length > 0,
    retry: false,
  });

  const recommendation = recommendQuery.data;

  // Apply smart recommendations automatically until the user manually overrides them.
  useEffect(() => {
    if (!isOpen || !recommendation || manualOverride) return;
    setSelectedSkillId(recommendation.primarySkillId);
    setDetailTier(recommendation.recommendedDetail);
    setSelectedAddonIds(
      recommendation.addonCandidates
        .filter((a) => a.autoSelected)
        .map((a) => a.skillId)
        .slice(0, MAX_ADDON_SKILLS),
    );
  }, [isOpen, manualOverride, recommendation]);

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

  const addonCandidates = useMemo(
    () =>
      (recommendation?.addonCandidates ?? []).filter(
        (item) => item.skillId !== selectedSkillId,
      ),
    [recommendation, selectedSkillId],
  );

  // Keep selectedSkillId valid if candidates list changes.
  useEffect(() => {
    if (!isOpen || primaryCandidates.length === 0) return;
    if (!primaryCandidates.some((c) => c.skillId === selectedSkillId)) {
      setSelectedSkillId(primaryCandidates[0].skillId);
    }
  }, [isOpen, primaryCandidates, selectedSkillId]);

  const selectedSkill = skillMap.get(selectedSkillId);
  const detailValues = useMemo(() => getDetailParamValues(selectedSkill), [selectedSkill]);

  const materialDetailQueries = useQueries({
    queries: isOpen
      ? readyMaterials.map((m) => ({
          queryKey: ["material", m.id],
          queryFn: () => api.materialGet(m.id),
          staleTime: 60_000,
        }))
      : [],
  });

  const materialGroups = useMemo(() => {
    return readyMaterials.map((m, idx) => {
      const detail = materialDetailQueries[idx]?.data as MaterialDetail | undefined;
      const allSections = [...(detail?.sections ?? [])].sort((a, b) => a.ord - b.ord);
      return {
        material: m,
        loading: materialDetailQueries[idx]?.isLoading ?? false,
        allSections,
      };
    });
  }, [materialDetailQueries, readyMaterials]);

  const allSectionIds = useMemo(
    () => materialGroups.flatMap((g) => g.allSections.map((s) => s.id)),
    [materialGroups],
  );
  const allSectionIdSet = useMemo(() => new Set(allSectionIds), [allSectionIds]);
  const effectiveSelectedSectionIds = useMemo(
    () => selectedSectionIds.filter((id) => allSectionIdSet.has(id)),
    [allSectionIdSet, selectedSectionIds],
  );

  const effectiveAddonIds = useMemo(
    () => selectedAddonIds.filter((id) => id !== selectedSkillId).slice(0, MAX_ADDON_SKILLS),
    [selectedAddonIds, selectedSkillId],
  );

  const pendingAutoEnableIds = useMemo(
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
    () => effectiveAddonIds.filter((id) => !pendingAutoEnableIds.includes(id)),
    [effectiveAddonIds, pendingAutoEnableIds],
  );

  const mergedCustomPrompt = useMemo(() => {
    const parts = [goalHint.trim(), customPrompt.trim()].filter(Boolean);
    return parts.length > 0 ? parts.join("\n") : null;
  }, [customPrompt, goalHint]);

  const estimatePayload: RunSkillCommandArgs | null = useMemo(() => {
    if (!isOpen || !selectedSkillId || readyMaterials.length === 0) return null;
    if (!selectAllChapters && effectiveSelectedSectionIds.length === 0) return null;
    return {
      skillId: selectedSkillId,
      scopeKind,
      scopeId,
      sectionIds: selectAllChapters ? null : effectiveSelectedSectionIds,
      detail: detailValues ? detailTier : null,
      outLang,
      customPrompt: mergedCustomPrompt,
      title: customTitle.trim() || null,
      ...(enabledSelectedAddonIds.length > 0
        ? { addonSkillIds: enabledSelectedAddonIds }
        : {}),
    };
  }, [
    customTitle,
    detailTier,
    detailValues,
    effectiveSelectedSectionIds,
    enabledSelectedAddonIds,
    isOpen,
    mergedCustomPrompt,
    outLang,
    readyMaterials.length,
    scopeId,
    scopeKind,
    selectAllChapters,
    selectedSkillId,
  ]);

  const [debouncedEstimatePayload, setDebouncedEstimatePayload] =
    useState<RunSkillCommandArgs | null>(estimatePayload);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      setDebouncedEstimatePayload(estimatePayload);
    }, 250);
    return () => window.clearTimeout(timer);
  }, [estimatePayload]);

  const costQuery = useQuery({
    queryKey: ["cost-estimate", "review-doc", debouncedEstimatePayload],
    queryFn: () => api.skillEstimateCost(debouncedEstimatePayload!),
    enabled: Boolean(isOpen && debouncedEstimatePayload),
    retry: false,
  });

  if (!isOpen) {
    return null;
  }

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
    for (const id of [...pendingAutoEnableIds, ...nextEnabledIds]) {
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

  const handleModeChange = (useAll: boolean) => {
    setSelectAllChapters(useAll);
    if (!useAll && effectiveSelectedSectionIds.length === 0 && allSectionIds.length > 0) {
      setSelectedSectionIds(allSectionIds);
    }
  };

  const toggleSection = (sectionId: string) => {
    setSelectedSectionIds((prev) =>
      prev.includes(sectionId) ? prev.filter((id) => id !== sectionId) : [...prev, sectionId],
    );
  };

  const toggleMaterialSections = (sections: SectionNode[]) => {
    const ids = sections.map((s) => s.id);
    if (ids.length === 0) return;
    const allChecked = ids.every((id) => effectiveSelectedSectionIds.includes(id));
    setSelectedSectionIds((prev) => {
      if (allChecked) {
        return prev.filter((id) => !ids.includes(id));
      }
      const next = new Set(prev);
      for (const id of ids) next.add(id);
      return Array.from(next);
    });
  };

  const handleStart = async () => {
    if (!selectedSkillId || readyMaterials.length === 0 || starting) return;
    if (!selectAllChapters && effectiveSelectedSectionIds.length === 0) return;

    setStarting(true);
    setStartError(null);
    try {
      // Seamlessly auto-enable any recommended community add-on skills chosen by the user.
      for (const addonId of pendingAutoEnableIds) {
        const updated = await api.skillToggle(addonId, true);
        qc.setQueryData<SkillView[]>(["skills"], (prev) =>
          (prev ?? []).map((item) =>
            item.id === addonId ? (updated ?? { ...item, enabled: true }) : item,
          ),
        );
      }

      const payload: RunSkillCommandArgs = {
        skillId: selectedSkillId,
        scopeKind,
        scopeId,
        sectionIds: selectAllChapters ? null : effectiveSelectedSectionIds,
        detail: detailValues ? detailTier : null,
        outLang,
        customPrompt: mergedCustomPrompt,
        title: customTitle.trim() || null,
        ...(effectiveAddonIds.length > 0 ? { addonSkillIds: effectiveAddonIds } : {}),
      };

      const task = await api.taskStartSkill(payload, (ev) => applyTaskEventToCache(qc, ev));
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["tasks"] }),
        qc.invalidateQueries({ queryKey: ["skills"] }),
      ]);
      openDrawer(task.id);
      onTaskStarted?.(task);
      onClose();
    } catch (err) {
      setStartError(errorText(err));
    } finally {
      setStarting(false);
    }
  };

  const needsChapterSelection = !selectAllChapters && effectiveSelectedSectionIds.length === 0;
  const canStart = Boolean(
    selectedSkillId && readyMaterials.length > 0 && !needsChapterSelection && !starting,
  );
  const estimateErrorIsRoleUnconfigured =
    isAppError(costQuery.error) && costQuery.error.code === "role_not_configured";

  const stats = recommendation?.scopeStats;
  const displayMaterialCount = stats?.materialCount ?? readyMaterials.length;
  const displayPages =
    stats?.totalPages ?? readyMaterials.reduce((sum, m) => sum + Math.max(0, m.pageCount), 0);
  const displaySections = stats?.sectionCount ?? allSectionIds.length;

  const modal = (
    <div
      data-testid="review-doc-generator-modal"
      role="dialog"
      aria-modal="true"
      aria-label={t("review.studyGuide.title")}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-sm"
      onClick={(e) => {
        if (e.target === e.currentTarget && !starting) {
          onClose();
        }
      }}
    >
      <div className="ks-glass-dense flex max-h-[90vh] w-full max-w-3xl flex-col overflow-hidden rounded-2xl border shadow-2xl">
        {/* Header */}
        <div className="flex items-start justify-between gap-3 border-b px-5 py-4">
          <div className="min-w-0 space-y-1">
            <div className="flex items-center gap-2">
              <BookOpenCheck className="size-5 shrink-0 text-primary" />
              <h2 className="truncate text-base font-semibold text-foreground">
                {t("review.studyGuide.title")}
                {scopeLabel ? ` · ${scopeLabel}` : ""}
              </h2>
            </div>
            <p className="text-xs text-muted-foreground">{t("review.studyGuide.desc")}</p>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.close")}
            disabled={starting}
            onClick={onClose}
            data-testid="review-doc-modal-close"
          >
            <X className="size-4" />
          </Button>
        </div>

        {/* Scrollable body */}
        <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-5 py-4">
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
              className="ks-glass-surface flex flex-wrap items-center gap-2 rounded-xl border px-3 py-2 text-xs"
            >
              <span className="font-medium text-foreground">
                {t("review.studyGuide.scopeSummary", {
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

          {/* Goal presets + hint input */}
          <div className="space-y-2">
            <Label htmlFor="review-doc-goal-input">{t("review.studyGuide.goalLabel")}</Label>
            <div className="flex flex-wrap gap-1.5">
              {GOAL_PRESETS.map((preset) => {
                const presetHint = t(preset.hintKey);
                const active = goalHint.trim() === presetHint;
                return (
                  <button
                    key={preset.key}
                    type="button"
                    data-testid={`review-goal-preset-${preset.key}`}
                    onClick={() => {
                      setManualOverride(false);
                      setGoalHint(active ? "" : presetHint);
                    }}
                    className={cn(
                      "rounded-full border px-2.5 py-1 text-xs font-medium transition-colors",
                      active
                        ? "ks-glass-pill border-primary bg-primary/12 text-primary"
                        : "ks-glass-surface text-muted-foreground hover:border-primary/40 hover:text-foreground",
                    )}
                  >
                    {t(`review.studyGuide.presets.${preset.key}`)}
                  </button>
                );
              })}
            </div>
            <Input
              id="review-doc-goal-input"
              data-testid="review-doc-goal-input"
              value={goalHint}
              onChange={(e) => {
                setManualOverride(false);
                setGoalHint(e.target.value);
              }}
              placeholder={t("review.studyGuide.goalPlaceholder")}
              disabled={starting}
            />
          </div>

          {/* Primary Review Skill Selection */}
          <div className="space-y-2">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <Label className="flex items-center gap-1.5">
                <Wand2 className="size-3.5 text-primary" />
                {t("review.studyGuide.primarySkillLabel")}
              </Label>
              <div className="flex items-center gap-2">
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
                  onClick={onClose}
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
              <div className="grid gap-2.5 sm:grid-cols-2">
                {primaryCandidates.map((cand) => {
                  const active = cand.skillId === selectedSkillId;
                  const isTopRec = recommendation?.primarySkillId === cand.skillId;
                  return (
                    <button
                      key={cand.skillId}
                      type="button"
                      data-testid={`review-primary-skill-${cand.skillId}`}
                      aria-pressed={active}
                      onClick={() => {
                        setManualOverride(true);
                        setSelectedSkillId(cand.skillId);
                      }}
                      className={cn(
                        "rounded-xl border p-3 text-left transition-colors",
                        active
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
          <div className="space-y-2.5">
            <div className="space-y-0.5">
              <Label>{t("review.studyGuide.addonsTitle")}</Label>
              <p className="text-[11px] text-muted-foreground">
                {t("review.studyGuide.addonsDesc", { max: MAX_ADDON_SKILLS })}
              </p>
            </div>

            {addonCandidates.length > 0 && (
              <div className="grid gap-2 sm:grid-cols-2">
                {addonCandidates.map((addon) => {
                  const isSelected = effectiveAddonIds.includes(addon.skillId);
                  const disabled = !isSelected && effectiveAddonIds.length >= MAX_ADDON_SKILLS;
                  const sk = skillMap.get(addon.skillId);
                  const isEnabledInDb = sk ? sk.enabled : addon.enabled;
                  const stars =
                    sk?.source === "community" ? sk.attribution?.stars : undefined;
                  return (
                    <button
                      key={addon.skillId}
                      type="button"
                      disabled={disabled}
                      aria-pressed={isSelected}
                      data-testid={`review-addon-rec-${addon.skillId}`}
                      onClick={() => toggleAddon(addon.skillId)}
                      className={cn(
                        "rounded-xl border p-2.5 text-left transition-colors",
                        isSelected
                          ? "ks-glass-pill border-primary bg-primary/10 ring-1 ring-primary/25"
                          : "ks-glass-surface hover:border-primary/40 hover:bg-accent/40",
                        disabled && "cursor-not-allowed opacity-45",
                      )}
                    >
                      <div className="flex items-center justify-between gap-1.5">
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

            {pendingAutoEnableIds.length > 0 && (
              <div
                data-testid="review-doc-auto-enable-notice"
                className="rounded-lg border border-sky-500/35 bg-sky-500/10 px-3 py-2 text-[11px] text-sky-900 dark:text-sky-200"
              >
                {t("review.studyGuide.autoEnableNotice", {
                  count: pendingAutoEnableIds.length,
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
          </div>

          {/* Detail Tier & Language */}
          <div className="grid gap-4 sm:grid-cols-2">
            {detailValues && (
              <div className="space-y-2">
                <Label>{t("generate.detailLabel")}</Label>
                <div className="inline-flex w-full rounded-md border border-border bg-muted/40 p-1">
                  {detailValues.map((tier) => (
                    <button
                      key={tier}
                      type="button"
                      data-testid={`review-detail-tier-${tier}`}
                      aria-pressed={detailTier === tier}
                      onClick={() => {
                        setManualOverride(true);
                        setDetailTier(tier);
                      }}
                      className={cn(
                        "flex-1 rounded px-2.5 py-1.5 text-xs font-medium transition-colors",
                        detailTier === tier
                          ? "ks-glass-pill border text-foreground"
                          : "text-muted-foreground hover:text-foreground",
                      )}
                    >
                      {t(`generate.detailTiers.${tier}`, { defaultValue: tier })}
                    </button>
                  ))}
                </div>
              </div>
            )}

            <div className="space-y-2">
              <Label htmlFor="review-doc-out-lang">{t("generate.outLangLabel")}</Label>
              <Select
                id="review-doc-out-lang"
                value={outLang}
                onChange={(e) => setOutLang(e.target.value)}
              >
                <option value="@ui">{t("generate.outLangFollowUi")}</option>
                <option value="zh-CN">中文 (zh-CN)</option>
                <option value="en-US">English (en-US)</option>
              </Select>
            </div>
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
                  {materialGroups.map((group) => {
                    const isCollapsed = collapsedMaterials[group.material.id] ?? false;
                    const groupIds = group.allSections.map((s) => s.id);
                    const allChecked =
                      groupIds.length > 0 &&
                      groupIds.every((id) => effectiveSelectedSectionIds.includes(id));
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
                            ) : (
                              group.allSections.map((sec) => (
                                <label
                                  key={sec.id}
                                  className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground hover:text-foreground"
                                >
                                  <input
                                    type="checkbox"
                                    checked={effectiveSelectedSectionIds.includes(sec.id)}
                                    onChange={() => toggleSection(sec.id)}
                                    className="size-3.5 rounded border-input accent-primary"
                                  />
                                  <span className="truncate">{sec.title}</span>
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

          {/* Optional title & custom prompt */}
          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="review-doc-title">{t("review.studyGuide.titleLabel")}</Label>
              <Input
                id="review-doc-title"
                value={customTitle}
                onChange={(e) => setCustomTitle(e.target.value)}
                placeholder={t("review.studyGuide.titlePlaceholder")}
                disabled={starting}
              />
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="review-doc-extra-prompt">{t("generate.customPromptLabel")}</Label>
              <Textarea
                id="review-doc-extra-prompt"
                rows={2}
                value={customPrompt}
                onChange={(e) => setCustomPrompt(e.target.value)}
                placeholder={t("generate.customPromptPlaceholder")}
                disabled={starting}
              />
            </div>
          </div>

          {/* Cost estimate */}
          {estimatePayload && (
            <div
              data-testid="review-doc-cost-estimate"
              className="ks-glass-surface rounded-xl border p-3 text-xs"
            >
              <div className="flex items-center gap-1.5 font-medium text-foreground">
                <Coins className="size-3.5 text-primary" />
                <span>{t("generate.costPreviewTitle")}</span>
              </div>
              {costQuery.isLoading ? (
                <div className="mt-1 flex items-center gap-2 text-muted-foreground">
                  <Loader2 className="size-3.5 animate-spin" />
                  <span>{t("generate.estimatingCost")}</span>
                </div>
              ) : estimateErrorIsRoleUnconfigured ? (
                <div className="mt-1 flex flex-wrap items-center justify-between gap-2 text-amber-800 dark:text-amber-300">
                  <span>{errorText(costQuery.error)}</span>
                  <Link
                    to="/settings?tab=models"
                    onClick={onClose}
                    className="font-medium text-primary hover:underline"
                  >
                    {t("playground.goSettings")}
                  </Link>
                </div>
              ) : costQuery.error ? (
                <div className="mt-1 text-destructive">{errorText(costQuery.error)}</div>
              ) : costQuery.data ? (
                <div className="mt-1.5 flex flex-wrap items-center gap-2 text-muted-foreground">
                  <Badge className="ks-glass-surface">
                    {t("generate.estimateTokens", {
                      prompt: costQuery.data.promptTokens,
                      completion: costQuery.data.completionTokens,
                    })}
                  </Badge>
                  <Badge className="ks-glass-surface">
                    {t("generate.estimateSteps", { count: costQuery.data.stepCount })}
                  </Badge>
                  <Badge className="ks-glass-surface">{costQuery.data.modelUsed}</Badge>
                  {costQuery.data.isDeepseekPricing ? (
                    <Badge className="border-primary/40 bg-primary/10 text-primary">
                      {t("generate.estimateCostCny", {
                        cost: costQuery.data.estimatedCostCny.toFixed(4),
                      })}
                    </Badge>
                  ) : (
                    <span>{t("generate.costNonDeepseek")}</span>
                  )}
                </div>
              ) : null}
            </div>
          )}

          {startError && (
            <div
              role="alert"
              data-testid="review-doc-start-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {startError}
            </div>
          )}
        </div>

        {/* Footer */}
        <div className="flex flex-wrap items-center justify-end gap-2 border-t px-5 py-3">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={starting}
            onClick={onClose}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            size="sm"
            data-testid="review-doc-start-btn"
            disabled={!canStart}
            onClick={() => void handleStart()}
          >
            {starting ? (
              <>
                <Loader2 className="size-4 animate-spin" />
                {t("review.studyGuide.starting")}
              </>
            ) : (
              <>
                <Sparkles className="size-4" />
                {t("review.studyGuide.startAction")}
              </>
            )}
          </Button>
        </div>
      </div>
    </div>
  );

  return typeof document !== "undefined" ? createPortal(modal, document.body) : modal;
}
