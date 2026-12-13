import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Check, Loader2, MessageSquare, Plus, Puzzle, Search, Star, X } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { api, type SkillView } from "@/lib/ipc";
import { cn } from "@/lib/utils";

export const MAX_ADDON_SKILLS = 4;

export type AddonStage =
  | "learn"
  | "preview"
  | "practice"
  | "mistakes"
  | "review"
  | "research"
  | "tutor";

export interface SkillAddonSelectorProps {
  stage: AddonStage;
  scopeKind?: "course" | "plan" | "material" | "paper" | "research_project";
  excludeSkillId?: string | null;
  selectedIds: string[];
  onChange: (ids: string[]) => void;
  compact?: boolean;
  className?: string;
}

export function formatSkillStars(stars: number): string {
  if (!Number.isFinite(stars) || stars < 0) return "0";
  if (stars >= 1_000_000) return `${(stars / 1_000_000).toFixed(1)}M`;
  if (stars >= 1_000) return `${(stars / 1_000).toFixed(1)}k`;
  return String(Math.round(stars));
}

function localizedSkillText(map: Record<string, string>, lang: string, fallback: string): string {
  return map[lang] ?? map["en-US"] ?? map["zh-CN"] ?? Object.values(map)[0] ?? fallback;
}

function isTutorSocraticHint(skill: SkillView, stage: AddonStage): boolean {
  return stage !== "tutor" && skill.attribution?.category === "tutor-socratic";
}

export function SkillAddonSelector({
  stage,
  scopeKind,
  excludeSkillId,
  selectedIds,
  onChange,
  compact = false,
  className,
}: SkillAddonSelectorProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();

  const [popoverOpen, setPopoverOpen] = useState(false);
  const [addonSearch, setAddonSearch] = useState("");
  const [enablingId, setEnablingId] = useState<string | null>(null);
  const [toggleError, setToggleError] = useState<string | null>(null);
  const popoverContainerRef = useRef<HTMLDivElement | null>(null);
  const latestSelectedIdsRef = useRef<string[]>(selectedIds);
  const latestOnChangeRef = useRef(onChange);

  useEffect(() => {
    latestSelectedIdsRef.current = selectedIds;
    latestOnChangeRef.current = onChange;
  }, [onChange, selectedIds]);

  const commitSelection = useCallback((next: string[]) => {
    latestSelectedIdsRef.current = next;
    latestOnChangeRef.current(next);
  }, []);

  const skillsQuery = useQuery({
    queryKey: ["skills"],
    queryFn: async () => {
      const res = await api.skillList();
      return Array.isArray(res) ? res : [];
    },
    retry: false,
  });

  const candidates = useMemo(() => {
    const list = skillsQuery.data ?? [];
    return list.filter((s) => {
      if (s.source === "builtin" || s.source === "research") return false;
      if (excludeSkillId && s.id === excludeSkillId) return false;
      const stageMatch = s.stage === "any" || s.stage === stage;
      if (!stageMatch) return false;
      if (scopeKind && !s.scope.includes(scopeKind)) return false;
      return true;
    });
  }, [excludeSkillId, scopeKind, skillsQuery.data, stage]);

  // Keep selectedIds consistent if a skill becomes excluded, disabled, or deleted.
  useEffect(() => {
    if (!skillsQuery.data || selectedIds.length === 0) return;
    const validEnabledIds = new Set(candidates.filter((s) => s.enabled).map((s) => s.id));
    const pruned = selectedIds.filter((id) => validEnabledIds.has(id));
    if (pruned.length !== selectedIds.length) {
      commitSelection(pruned);
    }
  }, [candidates, commitSelection, selectedIds, skillsQuery.data]);

  useEffect(() => {
    if (!popoverOpen) return;
    const handleMouseDown = (event: MouseEvent) => {
      if (
        popoverContainerRef.current &&
        !popoverContainerRef.current.contains(event.target as Node)
      ) {
        setPopoverOpen(false);
      }
    };
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setPopoverOpen(false);
      }
    };
    document.addEventListener("mousedown", handleMouseDown);
    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("mousedown", handleMouseDown);
      document.removeEventListener("keydown", handleKeyDown);
    };
  }, [popoverOpen]);

  const selectedSet = useMemo(() => new Set(selectedIds), [selectedIds]);
  const atMax = selectedIds.length >= MAX_ADDON_SKILLS;

  const { visibleEnabled, tuckedInteractiveEnabled, disabledCandidates } = useMemo(() => {
    const visible: SkillView[] = [];
    const tucked: SkillView[] = [];
    const disabled: SkillView[] = [];
    for (const s of candidates) {
      if (!s.enabled) {
        disabled.push(s);
      } else if (isTutorSocraticHint(s, stage) && !selectedSet.has(s.id)) {
        tucked.push(s);
      } else {
        visible.push(s);
      }
    }
    return {
      visibleEnabled: visible,
      tuckedInteractiveEnabled: tucked,
      disabledCandidates: disabled,
    };
  }, [candidates, selectedSet, stage]);

  if (candidates.length === 0) {
    return null;
  }

  const popoverCount = disabledCandidates.length + tuckedInteractiveEnabled.length;

  const normalizedAddonQuery = addonSearch.trim().toLowerCase();
  const matchesAddonSearch = (skill: SkillView) => {
    if (!normalizedAddonQuery) return true;
    return (
      skill.id.toLowerCase().includes(normalizedAddonQuery) ||
      (skill.name["zh-CN"] ?? "").toLowerCase().includes(normalizedAddonQuery) ||
      (skill.name["en-US"] ?? "").toLowerCase().includes(normalizedAddonQuery) ||
      (skill.description["zh-CN"] ?? "").toLowerCase().includes(normalizedAddonQuery) ||
      (skill.description["en-US"] ?? "").toLowerCase().includes(normalizedAddonQuery) ||
      (skill.attribution?.category ?? "").toLowerCase().includes(normalizedAddonQuery)
    );
  };
  const filteredTucked = tuckedInteractiveEnabled.filter(matchesAddonSearch);
  const filteredDisabled = disabledCandidates.filter(matchesAddonSearch);

  const toggleSkill = (id: string) => {
    setToggleError(null);
    const current = latestSelectedIdsRef.current;
    if (current.includes(id)) {
      commitSelection(current.filter((item) => item !== id));
      return;
    }
    if (current.length >= MAX_ADDON_SKILLS) return;
    commitSelection([...current, id]);
  };

  const handleEnableAndSelect = async (skill: SkillView) => {
    if (enablingId || latestSelectedIdsRef.current.length >= MAX_ADDON_SKILLS) return;
    setToggleError(null);
    setEnablingId(skill.id);
    try {
      const updated = await api.skillToggle(skill.id, true);
      // Update cached query data synchronously before calling onChange so the pruning effect
      // immediately observes the skill as enabled.
      qc.setQueryData<SkillView[]>(["skills"], (prev) =>
        (prev ?? []).map((item) =>
          item.id === skill.id ? (updated ?? { ...item, enabled: true }) : item,
        ),
      );
      const currentAfterAwait = latestSelectedIdsRef.current;
      if (!currentAfterAwait.includes(skill.id) && currentAfterAwait.length < MAX_ADDON_SKILLS) {
        commitSelection([...currentAfterAwait, skill.id]);
      }
      await qc.invalidateQueries({ queryKey: ["skills"] });
    } catch (err) {
      setToggleError(errorText(err));
    } finally {
      setEnablingId(null);
    }
  };

  const openUpward = stage === "tutor";

  const chipsAndTrigger = (
    <div className="flex flex-wrap items-center gap-1.5">
      {visibleEnabled.map((skill) => {
        const isSelected = selectedSet.has(skill.id);
        const disabled = !isSelected && atMax;
        const label = localizedSkillText(skill.name, i18n.language, skill.id);
        const tutorHint = isTutorSocraticHint(skill, stage);
        const stars = skill.source === "community" ? skill.attribution?.stars : undefined;
        return (
          <button
            key={skill.id}
            type="button"
            aria-pressed={isSelected}
            disabled={disabled}
            data-testid={`skill-addon-chip-${skill.id}`}
            title={
              disabled
                ? t("skills.addons.maxReached", { max: MAX_ADDON_SKILLS })
                : localizedSkillText(skill.description, i18n.language, label)
            }
            onClick={() => toggleSkill(skill.id)}
            className={cn(
              "inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-xs font-medium transition-colors",
              isSelected
                ? "ks-glass-pill border-primary bg-primary/12 text-primary ring-1 ring-primary/30"
                : "ks-glass-surface text-foreground hover:border-primary/40 hover:bg-accent/50",
              disabled && "cursor-not-allowed opacity-45 hover:border-border hover:bg-transparent",
            )}
          >
            {isSelected && <Check className="size-3 shrink-0" />}
            <span className="max-w-[160px] truncate">{label}</span>
            {stars !== undefined && (
              <span className="inline-flex items-center gap-0.5 text-[10px] text-amber-700 dark:text-amber-300">
                <Star className="size-2.5 fill-current" />
                {formatSkillStars(stars)}
              </span>
            )}
            {tutorHint && (
              <span
                data-testid={`skill-addon-tutor-hint-${skill.id}`}
                className="rounded-full bg-indigo-500/15 px-1.5 py-0 text-[10px] text-indigo-700 dark:text-indigo-300"
              >
                {t("skills.addons.bestForTutor")}
              </span>
            )}
          </button>
        );
      })}

      {popoverCount > 0 && (
        <div className="relative" ref={popoverContainerRef}>
          <button
            type="button"
            aria-expanded={popoverOpen}
            aria-haspopup="dialog"
            data-testid="skill-addon-popover-trigger"
            onClick={() => {
              setToggleError(null);
              setPopoverOpen((prev) => !prev);
            }}
            className={cn(
              "inline-flex items-center gap-1 rounded-full border border-dashed px-2.5 py-1 text-xs font-medium transition-colors",
              popoverOpen
                ? "border-primary bg-primary/10 text-primary"
                : "border-border bg-muted/40 text-muted-foreground hover:border-primary/50 hover:text-foreground",
            )}
          >
            <Plus className="size-3 shrink-0" />
            <span>{t("skills.addons.browseMore", { count: popoverCount })}</span>
          </button>

          {popoverOpen && (
            <div
              role="dialog"
              aria-label={t("skills.addons.popoverTitle")}
              data-testid="skill-addon-popover"
              className={cn(
                "ks-glass-dense absolute left-0 z-50 w-80 max-w-[calc(100vw-2rem)] rounded-2xl border p-3 text-card-foreground",
                openUpward ? "bottom-full mb-1.5" : "top-full mt-1.5",
              )}
            >
              <div className="flex items-start justify-between gap-2 pb-2">
                <div className="min-w-0">
                  <div className="text-xs font-semibold text-foreground">
                    {t("skills.addons.popoverTitle")}
                  </div>
                  <p className="text-[11px] text-muted-foreground">
                    {t("skills.addons.popoverDesc", { max: MAX_ADDON_SKILLS })}
                  </p>
                </div>
                <button
                  type="button"
                  aria-label={t("common.close")}
                  onClick={() => setPopoverOpen(false)}
                  className="rounded p-0.5 text-muted-foreground hover:bg-accent hover:text-foreground"
                >
                  <X className="size-3.5" />
                </button>
              </div>

              {atMax && (
                <div className="mb-2 rounded-md border border-amber-500/40 bg-amber-500/10 px-2.5 py-1.5 text-[11px] text-amber-800 dark:text-amber-300">
                  {t("skills.addons.maxReached", { max: MAX_ADDON_SKILLS })}
                </div>
              )}

              {toggleError && (
                <div
                  role="alert"
                  data-testid="skill-addon-error"
                  className="mb-2 rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-1.5 text-[11px] text-destructive"
                >
                  {toggleError}
                </div>
              )}

              {popoverCount >= 4 && (
                <div className="relative mb-2">
                  <Search className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
                  <input
                    type="text"
                    data-testid="skill-addon-search-input"
                    value={addonSearch}
                    onChange={(e) => setAddonSearch(e.target.value)}
                    placeholder={t("skills.addons.searchPlaceholder")}
                    className="h-7 w-full rounded-lg border border-border bg-background/70 pl-8 pr-2 text-xs text-foreground outline-none focus:border-primary"
                  />
                </div>
              )}

              <div className="max-h-64 space-y-3 overflow-y-auto pr-0.5">
                {filteredTucked.length === 0 && filteredDisabled.length === 0 && (
                  <p className="py-3 text-center text-[11px] text-muted-foreground">
                    {t("skills.addons.noMatches")}
                  </p>
                )}
                {filteredTucked.length > 0 && (
                  <div className="space-y-1.5">
                    <div className="flex items-center gap-1 text-[10px] font-semibold uppercase tracking-wide text-indigo-700 dark:text-indigo-300">
                      <MessageSquare className="size-3" />
                      <span>{t("skills.addons.interactiveSection")}</span>
                    </div>
                    {filteredTucked.map((skill) => {
                      const title = localizedSkillText(skill.name, i18n.language, skill.id);
                      const desc = localizedSkillText(skill.description, i18n.language, "");
                      return (
                        <div
                          key={skill.id}
                          className="flex items-start justify-between gap-2 rounded-lg border border-border bg-muted/25 p-2"
                        >
                          <div className="min-w-0 space-y-0.5">
                            <div className="flex flex-wrap items-center gap-1">
                              <span className="truncate text-xs font-medium text-foreground">
                                {title}
                              </span>
                              <Badge
                                data-testid={`skill-addon-tutor-hint-${skill.id}`}
                                className="border-indigo-500/40 bg-indigo-500/10 px-1.5 py-0 text-[10px] text-indigo-700 dark:text-indigo-300"
                              >
                                {t("skills.addons.bestForTutor")}
                              </Badge>
                            </div>
                            {skill.attribution && (
                              <div className="flex flex-wrap items-center gap-1.5 text-[10px] text-muted-foreground">
                                <span className="text-amber-700 dark:text-amber-300">
                                  ★ {formatSkillStars(skill.attribution.stars)}
                                </span>
                                <span className="font-mono">{skill.attribution.license}</span>
                              </div>
                            )}
                            {desc && (
                              <p className="line-clamp-2 text-[11px] text-muted-foreground">
                                {desc}
                              </p>
                            )}
                          </div>
                          <button
                            type="button"
                            disabled={atMax}
                            data-testid={`skill-addon-select-${skill.id}`}
                            onClick={() => toggleSkill(skill.id)}
                            className="shrink-0 rounded-md border border-primary/40 bg-primary/10 px-2 py-1 text-[11px] font-medium text-primary transition-colors hover:bg-primary/20 disabled:cursor-not-allowed disabled:opacity-45"
                          >
                            {t("skills.addons.selectAction")}
                          </button>
                        </div>
                      );
                    })}
                  </div>
                )}

                {filteredDisabled.length > 0 && (
                  <div className="space-y-1.5">
                    <div className="text-[10px] font-semibold uppercase tracking-wide text-muted-foreground">
                      {t("skills.addons.disabledSection")}
                    </div>
                    {filteredDisabled.map((skill) => {
                      const title = localizedSkillText(skill.name, i18n.language, skill.id);
                      const desc = localizedSkillText(skill.description, i18n.language, "");
                      const isEnabling = enablingId === skill.id;
                      const tutorHint = isTutorSocraticHint(skill, stage);
                      return (
                        <div
                          key={skill.id}
                          className="flex items-start justify-between gap-2 rounded-lg border border-border bg-muted/20 p-2"
                        >
                          <div className="min-w-0 space-y-0.5">
                            <div className="flex flex-wrap items-center gap-1">
                              <span className="truncate text-xs font-medium text-foreground">
                                {title}
                              </span>
                              {tutorHint && (
                                <Badge
                                  data-testid={`skill-addon-tutor-hint-${skill.id}`}
                                  className="border-indigo-500/40 bg-indigo-500/10 px-1.5 py-0 text-[10px] text-indigo-700 dark:text-indigo-300"
                                >
                                  {t("skills.addons.bestForTutor")}
                                </Badge>
                              )}
                            </div>
                            <div className="flex flex-wrap items-center gap-1.5 text-[10px] text-muted-foreground">
                              {skill.source === "community" && skill.attribution ? (
                                <>
                                  <span className="text-amber-700 dark:text-amber-300">
                                    ★ {formatSkillStars(skill.attribution.stars)}
                                  </span>
                                  <span className="font-mono">{skill.attribution.license}</span>
                                </>
                              ) : (
                                <span>
                                  {skill.source === "skill_md"
                                    ? t("skills.importedBadge")
                                    : t("skills.customBadge")}
                                </span>
                              )}
                            </div>
                            {desc && (
                              <p className="line-clamp-2 text-[11px] text-muted-foreground">
                                {desc}
                              </p>
                            )}
                          </div>
                          <button
                            type="button"
                            disabled={atMax || enablingId !== null}
                            data-testid={`skill-addon-enable-${skill.id}`}
                            onClick={() => void handleEnableAndSelect(skill)}
                            className="ks-glass-surface inline-flex shrink-0 items-center gap-1 rounded-lg border px-2 py-1 text-[11px] font-medium text-foreground transition-colors hover:border-primary/50 hover:bg-primary/10 hover:text-primary disabled:cursor-not-allowed disabled:opacity-45"
                          >
                            {isEnabling && <Loader2 className="size-3 animate-spin" />}
                            {isEnabling
                              ? t("skills.addons.enabling")
                              : t("skills.addons.enableAndSelect")}
                          </button>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>

              <div className="mt-2.5 flex items-center justify-between border-t border-border pt-2 text-[11px]">
                <span className="text-muted-foreground">
                  {t("skills.addons.selectedCount", {
                    count: selectedIds.length,
                    max: MAX_ADDON_SKILLS,
                  })}
                </span>
                <Link
                  to="/skills"
                  data-testid="skill-addon-manage-link"
                  onClick={() => setPopoverOpen(false)}
                  className="font-medium text-primary hover:underline"
                >
                  {t("skills.manageLink")}
                </Link>
              </div>
            </div>
          )}
        </div>
      )}

      {selectedIds.length > 0 && compact && (
        <button
          type="button"
          data-testid="skill-addon-clear"
          onClick={() => commitSelection([])}
          className="text-[11px] text-muted-foreground hover:text-foreground hover:underline"
        >
          {t("skills.addons.clear")}
        </button>
      )}

      {popoverCount === 0 && compact && (
        <Link
          to="/skills"
          data-testid="skill-addon-manage-link"
          className="text-[11px] text-primary hover:underline"
        >
          {t("skills.manageLink")}
        </Link>
      )}
    </div>
  );

  if (compact) {
    return (
      <div
        data-testid="skill-addon-selector"
        data-stage={stage}
        className={cn(
          "flex flex-wrap items-center gap-2 rounded-lg border border-border/80 bg-muted/25 px-2.5 py-1.5 text-xs",
          className,
        )}
      >
        <span className="inline-flex shrink-0 items-center gap-1 text-[11px] font-medium text-muted-foreground">
          <Puzzle className="size-3 text-primary" />
          {t("skills.addons.compactLabel")}
          {selectedIds.length > 0 && (
            <span className="rounded-full bg-primary/15 px-1.5 py-0 text-[10px] font-semibold text-primary">
              {selectedIds.length}/{MAX_ADDON_SKILLS}
            </span>
          )}
        </span>
        {chipsAndTrigger}
      </div>
    );
  }

  return (
    <div
      data-testid="skill-addon-selector"
      data-stage={stage}
      className={cn("ks-glass-surface space-y-2 rounded-xl border p-3", className)}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-1.5 text-xs font-medium text-foreground">
          <Puzzle className="size-3.5 text-primary" />
          <span>{t("skills.addons.label")}</span>
          {selectedIds.length > 0 && (
            <Badge className="border-primary/40 bg-primary/10 px-1.5 py-0 text-[10px] text-primary">
              {t("skills.addons.selectedCount", {
                count: selectedIds.length,
                max: MAX_ADDON_SKILLS,
              })}
            </Badge>
          )}
        </div>
        <div className="flex items-center gap-2">
          {atMax && (
            <span className="text-[11px] text-amber-700 dark:text-amber-300">
              {t("skills.addons.maxReached", { max: MAX_ADDON_SKILLS })}
            </span>
          )}
          {selectedIds.length > 0 && (
            <button
              type="button"
              data-testid="skill-addon-clear"
              onClick={() => commitSelection([])}
              className="text-xs text-muted-foreground hover:text-foreground hover:underline"
            >
              {t("skills.addons.clear")}
            </button>
          )}
        </div>
      </div>
      {chipsAndTrigger}
    </div>
  );
}
