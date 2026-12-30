import { DocExcerpt } from "@/components/DocExcerpt";
import { useEffect, useMemo, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  BookOpenCheck,
  ChevronDown,
  ChevronRight,
  Loader2,
  Sparkles,
} from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { formatSkillStars, SkillAddonSelector } from "@/components/SkillAddonSelector";
import { useGenerationChapters } from "@/components/useGenerationChapters";
import { CostPreview } from "@/components/CostPreview";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type Material,
  type RunSkillRequest,
  type SkillView,
  type TaskView,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { duplicateMaterialNumbers, materialLabel } from "@/lib/materialLabels";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

function reviewStyle(id: string) {
  if (id === "ks.review.study-guide") return "layered";
  if (id === "ks.review.cram-sheet") return "cram";
  return null;
}

export interface GenerationPanelProps {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  materials: Material[];
  onTaskStarted?: (task: TaskView) => void;
}

const DETAIL_TIERS = ["brief", "standard", "deep"] as const;

function getLocalizedSkillText(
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

export function GenerationPanel({
  scopeKind,
  scopeId,
  materials,
  onTaskStarted,
}: GenerationPanelProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const [selectedSkillId, setSelectedSkillId] = useState<string>("");
  const [review, setReview] = useState<"layered" | "cram" | null>(null);
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);
  const [detailTier, setDetailTier] = useState<string>("standard");
  const [outLang, setOutLang] = useState<string>("@ui");
  const [customTitle, setCustomTitle] = useState("");
  const [customPrompt, setCustomPrompt] = useState("");
  const [chapterSearch, setChapterSearch] = useState("");
  const [collapsedMaterials, setCollapsedMaterials] = useState<Record<string, boolean>>({});
  const [starting, setStarting] = useState(false);
  const [startError, setStartError] = useState<string | null>(null);

  const readyMaterials = useMemo(
    () => materials.filter((m) => m.parseStatus === "ready"),
    [materials],
  );

  const skillsQuery = useQuery({
    queryKey: ["skills"],
    queryFn: async () => (await api.skillList()) ?? [],
  });

  const availableSkills = useMemo(
    () =>
      (skillsQuery.data ?? []).filter(
        (s) =>
          s.enabled &&
          (s.stage === "learn" || s.stage === "any" || reviewStyle(s.id) ||
            (s.stage === "review" && (s.source === "custom" || s.source === "skill_md") &&
              s.outputType === "document")) &&
          s.scope.includes(scopeKind),
      ),
    [scopeKind, skillsQuery.data],
  );

  useEffect(() => {
    if (availableSkills.length === 0) {
      if (selectedSkillId) {
        setSelectedSkillId("");
      }
      return;
    }
    if (selectedSkillId && availableSkills.some((s) => s.id === selectedSkillId)) {
      return;
    }
    const preferred =
      availableSkills.find((s) => s.id === "ks.learn.lecture-notes") ??
      availableSkills.find((s) => !reviewStyle(s.id));
    setSelectedSkillId(preferred?.id ?? "");
  }, [availableSkills, selectedSkillId]);

  const selectedSkill = availableSkills.find((s) => s.id === selectedSkillId);
  const detailValues = useMemo(() => getDetailParamValues(selectedSkill), [selectedSkill]);

  const numbers = duplicateMaterialNumbers(materials);
  const {
    materialGroups, selectAllChapters, effectiveSelectedSectionIds,
    selected, canSubmitChapters, outlinesPending, retryOutlines,
    handleModeChange, toggleSection, toggleMaterialSections,
  } = useGenerationChapters({
    scopeKind, scopeId, materials: readyMaterials, search: chapterSearch,
  });

  useEffect(() => {
    setChapterSearch("");
    setCollapsedMaterials({});
    setStartError(null);
  }, [scopeId, scopeKind]);

  const requestPayload: RunSkillRequest | null = useMemo(() => {
    if (!selectedSkill || reviewStyle(selectedSkill.id) || readyMaterials.length === 0) return null;
    if (!canSubmitChapters) return null;

    const effectiveAddonIds = addonSkillIds.filter((id) => id !== selectedSkill.id && !reviewStyle(id));

    return {
      skillId: selectedSkill.id,
      scopeKind,
      scopeId,
      sectionIds: selectAllChapters ? null : effectiveSelectedSectionIds,
      detail: detailValues ? detailTier : null,
      outLang,
      customPrompt: customPrompt.trim() || null,
      title: customTitle.trim() || null,
      ...(effectiveAddonIds.length > 0 ? { addonSkillIds: effectiveAddonIds } : {}),
    };
  }, [
    addonSkillIds,
    customPrompt,
    customTitle,
    detailTier,
    detailValues,
    canSubmitChapters,
    effectiveSelectedSectionIds,
    outLang,
    readyMaterials.length,
    scopeId,
    scopeKind,
    selectAllChapters,
    selectedSkill,
  ]);

  const handleStart = async () => {
    if (!requestPayload || starting) return;
    setStarting(true);
    setStartError(null);
    try {
      const task = await api.taskStartSkill(requestPayload, (ev) =>
        applyTaskEventToCache(qc, ev),
      );
      await qc.invalidateQueries({ queryKey: ["tasks"] });
      openDrawer(task.id);
      onTaskStarted?.(task);
    } catch (err) {
      setStartError(errorText(err));
    } finally {
      setStarting(false);
    }
  };

  const needsChapterSelection = !outlinesPending && !canSubmitChapters;
  const canStart = Boolean(
    selectedSkill && requestPayload && !needsChapterSelection && !starting,
  );

  return (
    <div className="space-y-4" data-testid="generation-panel">
      <Card>
        <CardHeader>
          <CardTitle className="flex items-center gap-2 text-base">
            <Sparkles className="size-4 text-primary" />
            {t("generate.title")}
          </CardTitle>
          <CardDescription>{t("generate.desc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-5">
          {readyMaterials.length === 0 && (
            <div
              data-testid="generate-no-ready-materials"
              className="flex items-center gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-xs text-amber-900 dark:text-amber-200"
            >
              <AlertCircle className="size-4 shrink-0" />
              <span>{t("generate.noReadyMaterials")}</span>
            </div>
          )}

          <div className="space-y-2">
            <div className="flex items-center justify-between gap-2">
              <Label>{t("generate.skillLabel")}</Label>
              <Link to="/skills" className="text-xs text-primary hover:underline">
                {t("skills.manageLink")}
              </Link>
            </div>
            {skillsQuery.isLoading ? (
              <div className="text-xs text-muted-foreground">{t("common.loading")}</div>
            ) : skillsQuery.error ? (
              <div
                role="alert"
                data-testid="generate-skills-error"
                className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
              >
                {errorText(skillsQuery.error)}
              </div>
            ) : availableSkills.length === 0 ? (
              <div className="text-xs text-muted-foreground">{t("generate.noSkills")}</div>
            ) : (
              <div className="grid gap-2.5 @min-[660px]/workspace:grid-cols-2">
                {availableSkills.map((skill) => {
                  const active = skill.id === selectedSkillId;
                  return (
                    <button
                      key={skill.id}
                      type="button"
                      data-testid={`skill-option-${skill.id}`}
                      aria-pressed={active}
                      onClick={() => {
                        const style = reviewStyle(skill.id);
                        if (style) setReview(style);
                        else setSelectedSkillId(skill.id);
                      }}
                      className={cn(
                        "rounded-lg border p-3 text-left transition-colors",
                        active
                          ? "ks-glass-pill border-primary bg-primary/10"
                          : "ks-glass-surface hover:bg-accent/50",
                      )}
                    >
                      <div className="flex items-center justify-between gap-2">
                        <span className="text-sm font-medium text-foreground">
                          {getLocalizedSkillText(skill.name, i18n.language, skill.id)}
                        </span>
                        {skill.source === "community" ? (
                          <div className="flex shrink-0 items-center gap-1">
                            <Badge
                              data-testid={`skill-community-badge-${skill.id}`}
                              className="border-indigo-500/40 bg-indigo-500/10 text-[10px] text-indigo-700 dark:text-indigo-300"
                            >
                              {t("skills.communityBadge")}
                            </Badge>
                            {skill.attribution && (
                              <Badge
                                data-testid={`skill-stars-${skill.id}`}
                                className="border-amber-500/40 bg-amber-500/10 text-[10px] tabular-nums text-amber-800 dark:text-amber-300"
                              >
                                ★ {formatSkillStars(skill.attribution.stars)}
                              </Badge>
                            )}
                          </div>
                        ) : skill.source !== "builtin" ? (
                          <Badge
                            data-testid={`skill-custom-badge-${skill.id}`}
                            className="shrink-0 border-primary/40 bg-primary/10 text-[10px] text-primary"
                          >
                            {skill.source === "skill_md"
                              ? t("skills.importedBadge")
                              : t("skills.customBadge")}
                          </Badge>
                        ) : null}
                      </div>
                      <div className="mt-1 text-xs text-muted-foreground">
                        {getLocalizedSkillText(skill.description, i18n.language, "")}
                      </div>
                    </button>
                  );
                })}
              </div>
            )}
          </div>

          <SkillAddonSelector
            stage="learn"
            scopeKind={scopeKind}
            excludeSkillId={selectedSkillId || null}
            selectedIds={addonSkillIds}
            onChange={setAddonSkillIds}
          />

          <div className="grid gap-4 @min-[660px]/workspace:grid-cols-2">
            {detailValues && (
              <div className="space-y-2">
                <Label>{t("generate.detailLabel")}</Label>
                <div className="inline-flex w-full rounded-md border border-border bg-muted/40 p-1">
                  {detailValues.map((tier) => (
                    <button
                      key={tier}
                      type="button"
                      data-testid={`detail-tier-${tier}`}
                      aria-pressed={detailTier === tier}
                      onClick={() => setDetailTier(tier)}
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
              <Label htmlFor="generate-out-lang">{t("generate.outLangLabel")}</Label>
              <Select
                id="generate-out-lang"
                value={outLang}
                onChange={(e) => setOutLang(e.target.value)}
              >
                <option value="@ui">{t("generate.outLangFollowUi")}</option>
                <option value="zh-CN">中文 (zh-CN)</option>
                <option value="en-US">English (en-US)</option>
              </Select>
            </div>
          </div>

          <div className="ks-glass-surface space-y-2 rounded-xl border p-3.5">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <Label>{t("generate.chaptersLabel")}</Label>
              <div className="flex items-center gap-2">
                <button
                  type="button"
                  data-testid="chapters-mode-all"
                  onClick={() => handleModeChange(true)}
                  className={cn(
                    "rounded-md border px-2.5 py-1 text-xs font-medium transition-colors",
                    selectAllChapters
                      ? "border-primary bg-primary/10 text-primary"
                      : "border-border text-muted-foreground hover:text-foreground",
                  )}
                >
                  {t("generate.allChapters")}
                </button>
                <button
                  type="button"
                  data-testid="chapters-mode-custom"
                  onClick={() => handleModeChange(false)}
                  className={cn(
                    "rounded-md border px-2.5 py-1 text-xs font-medium transition-colors",
                    !selectAllChapters
                      ? "border-primary bg-primary/10 text-primary"
                      : "border-border text-muted-foreground hover:text-foreground",
                  )}
                >
                  {t("generate.customChapters")}
                </button>
              </div>
            </div>

            {!selectAllChapters && (
              <div className="space-y-2.5 pt-1" data-testid="chapter-selector-list">
                <Input
                  value={chapterSearch}
                  onChange={(e) => setChapterSearch(e.target.value)}
                  placeholder={t("generate.chapterSearchPlaceholder")}
                  aria-label={t("generate.chapterSearchPlaceholder")}
                  className="h-8 text-xs"
                />

                <div className="max-h-60 space-y-2 overflow-y-auto pr-1">
                  {retryOutlines && (
                    <button type="button" className="text-xs text-primary underline" onClick={retryOutlines}>
                      {t("generate.retryOutlines")}
                    </button>
                  )}
                  {materialGroups.map(({ material, loading, failed, allSections, filteredSections }) => {
                    const collapsed = collapsedMaterials[material.id] ?? false;
                    const matAllSelected =
                      allSections.length > 0 &&
                      allSections.every((s) => selected.has(s.id));

                    return (
                      <div
                        key={material.id}
                        className="ks-glass-surface rounded-lg border p-2"
                      >
                        <div className="flex items-center justify-between gap-2">
                          <button
                            type="button"
                            onClick={() =>
                              setCollapsedMaterials((prev) => ({
                                ...prev,
                                [material.id]: !collapsed,
                              }))
                            }
                            className="flex min-w-0 items-center gap-1.5 text-left text-xs font-semibold"
                          >
                            {collapsed ? (
                              <ChevronRight className="size-3.5 shrink-0" />
                            ) : (
                              <ChevronDown className="size-3.5 shrink-0" />
                            )}
                            <span className="truncate">
                              {materialLabel(material, numbers, t("common.pages", { count: material.pageCount }))}
                            </span>
                          </button>
                          {allSections.length > 0 && (
                            <button
                              type="button"
                              disabled={outlinesPending}
                              onClick={() => toggleMaterialSections(allSections)}
                              className="shrink-0 text-[11px] text-primary hover:underline"
                            >
                              {matAllSelected
                                ? t("generate.deselectAll")
                                : t("generate.selectAll")}
                            </button>
                          )}
                        </div>

                        {!collapsed && (
                          <div className="mt-2 space-y-1 pl-2">
                            {loading ? (
                              <div className="text-[11px] text-muted-foreground">
                                {t("common.loading")}
                              </div>
                            ) : failed ? null : allSections.length === 0 ? (
                              <div className="text-[11px] text-muted-foreground">
                                {t("generate.noOutlineHint")}
                              </div>
                            ) : filteredSections.length === 0 ? (
                              <div className="text-[11px] text-muted-foreground">
                                {t("generate.noMatchingChapters")}
                              </div>
                            ) : (
                              filteredSections.map((sec) => {
                                const checked = selected.has(sec.id);
                                return (
                                  <label
                                    key={sec.id}
                                    className="flex cursor-pointer items-center justify-between gap-2 rounded px-1.5 py-1 text-xs hover:bg-accent/50"
                                    style={{
                                      paddingLeft: `${Math.max(0, sec.level - 1) * 12 + 6}px`,
                                    }}
                                  >
                                    <span className="flex min-w-0 items-center gap-2">
                                      <input
                                        type="checkbox"
                                        checked={checked}
                                        disabled={outlinesPending}
                                        onChange={() => toggleSection(sec.id)}
                                      />
                                      <span className="min-w-0 break-words py-1"><DocExcerpt text={sec.title} /></span>
                                    </span>
                                    <span className="shrink-0 text-[11px] text-muted-foreground">
                                      {sec.pageEnd > sec.pageStart
                                        ? t("doc.citation.pageRange", {
                                            start: sec.pageStart,
                                            end: sec.pageEnd,
                                          })
                                        : t("doc.citation.page", { page: sec.pageStart })}
                                    </span>
                                  </label>
                                );
                              })
                            )}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>

                {needsChapterSelection && (
                  <p className="text-xs text-destructive">
                    {t("generate.selectAtLeastOneChapter")}
                  </p>
                )}
              </div>
            )}
          </div>

          <details className="rounded-xl border">
            <summary className="cursor-pointer rounded-xl px-3 py-2 text-sm font-medium hover:bg-muted/40">
              {t("layout.options")}
              {(customTitle.trim() || customPrompt.trim()) && (
                <span className="ml-2 text-xs text-primary-text">
                  {[
                    customTitle.trim() && t("generate.customTitleLabel"),
                    customPrompt.trim() && t("generate.customPromptLabel"),
                  ].filter(Boolean).join(" · ")}
                </span>
              )}
            </summary>
            <div className="grid gap-3 px-3 pb-3 @min-[660px]/workspace:grid-cols-2">
              <div className="space-y-1.5">
                <Label htmlFor="generate-custom-title">{t("generate.customTitleLabel")}</Label>
                <Input
                  id="generate-custom-title"
                  value={customTitle}
                  onChange={(e) => setCustomTitle(e.target.value)}
                  placeholder={t("generate.customTitlePlaceholder")}
                />
              </div>
              <div className="space-y-1.5">
                <Label htmlFor="generate-custom-prompt">{t("generate.customPromptLabel")}</Label>
                <Textarea
                  id="generate-custom-prompt"
                  rows={2}
                  value={customPrompt}
                  onChange={(e) => setCustomPrompt(e.target.value)}
                  placeholder={t("generate.customPromptPlaceholder")}
                />
              </div>
            </div>
          </details>

          {startError && (
            <div
              role="alert"
              data-testid="generate-start-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {startError}
            </div>
          )}

          {selectedSkill && selectedSkill.source !== "builtin" && selectedSkill.outputType === "document" && (
            <p data-testid="generate-legacy-notice" className="text-xs text-muted-foreground">
              {t("review.v1.legacy")}
            </p>
          )}
          <div className="flex flex-wrap items-center justify-end gap-2">
            {requestPayload && <CostPreview request={requestPayload} testId="cost-estimate-box" />}
            <Button
              type="button"
              data-testid="start-generation-btn"
              disabled={!canStart}
              onClick={() => void handleStart()}
            >
              {starting ? (
                <Loader2 className="size-4 animate-spin" />
              ) : (
                <BookOpenCheck className="size-4" />
              )}
              {starting ? t("generate.starting") : t("generate.startAction")}
            </Button>
          </div>
        </CardContent>
      </Card>
      <ReviewDocGeneratorModal
        isOpen={review !== null}
        initialStyle={review ?? undefined}
        scopeKind={scopeKind}
        scopeId={scopeId}
        materials={materials}
        onTaskStarted={onTaskStarted}
        onClose={() => setReview(null)}
      />
    </div>
  );
}
