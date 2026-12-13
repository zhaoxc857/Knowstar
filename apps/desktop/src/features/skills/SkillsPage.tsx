import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { save } from "@tauri-apps/plugin-dialog";
import {
  Check,
  Copy,
  Download,
  ExternalLink,
  FileUp,
  GitCommitHorizontal,
  Info,
  Loader2,
  Package,
  Pencil,
  Plus,
  Puzzle,
  Scale,
  Search,
  Star,
  Trash2,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { formatSkillStars } from "@/components/SkillAddonSelector";
import { EmptyState, PageHeader } from "@/components/common";
import { Button } from "@/components/ui/button";
import {
  Badge,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input, Select } from "@/components/ui/form";
import { SkillEditorModal } from "@/features/skills/SkillEditorModal";
import { SkillImportModal } from "@/features/skills/SkillImportModal";
import { useErrorText } from "@/lib/errors";
import { isSafeGitHubUrl, openExternalGitHubUrl } from "@/lib/external";
import { api, type SkillDetail, type SkillStepDef, type SkillView } from "@/lib/ipc";
import { cn } from "@/lib/utils";

type InspectorTab = "overview" | "prompts" | "yaml";
type SourceFilter = "all" | "builtin" | "research" | "community" | "custom";

function localizedText(map: Record<string, string>, lang: string, fallback: string): string {
  return map[lang] ?? map["en-US"] ?? map["zh-CN"] ?? Object.values(map)[0] ?? fallback;
}

function StepNodeList({ steps, depth = 0 }: { steps: SkillStepDef[]; depth?: number }) {
  const { t } = useTranslation();
  return (
    <div className="space-y-2">
      {steps.map((step) => (
        <div
          key={`${depth}-${step.id}`}
          className="rounded-lg border border-border bg-muted/25 p-3 text-xs"
          style={{ marginLeft: depth > 0 ? `${depth * 16}px` : undefined }}
        >
          <div className="flex flex-wrap items-center gap-2">
            <span className="font-mono font-semibold text-foreground">{step.id}</span>
            <Badge className="ks-glass-surface font-mono text-[10px]">{step.use}</Badge>
            {step.role && (
              <span className="text-muted-foreground">
                {t("skills.inspector.stepRole", { role: step.role })}
              </span>
            )}
            {step.over && <Badge className="ks-glass-surface text-[10px]">over: {step.over}</Badge>}
          </div>
          {step.prompt && (
            <div className="mt-1 font-mono text-[11px] text-muted-foreground">
              {t("skills.inspector.stepPrompt", { prompt: step.prompt })}
            </div>
          )}
          {step.when && (
            <div className="mt-1 font-mono text-[11px] text-muted-foreground">
              {t("skills.inspector.stepWhen", { when: step.when })}
            </div>
          )}
          {step.steps && step.steps.length > 0 && (
            <div className="mt-2">
              <StepNodeList steps={step.steps} depth={depth + 1} />
            </div>
          )}
        </div>
      ))}
    </div>
  );
}

export function SkillsPage() {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();

  const [search, setSearch] = useState("");
  const [stageFilter, setStageFilter] = useState<string>("all");
  const [sourceFilter, setSourceFilter] = useState<SourceFilter>("all");
  const [categoryFilter, setCategoryFilter] = useState<string>("all");
  const [statusFilter, setStatusFilter] = useState<"all" | "enabled" | "disabled">("all");
  const [selectedSlug, setSelectedSlug] = useState<string | null>(null);
  const [inspectorTab, setInspectorTab] = useState<InspectorTab>("overview");
  const [copiedSlug, setCopiedSlug] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [exportingKsskill, setExportingKsskill] = useState(false);
  const [exportKsskillSuccess, setExportKsskillSuccess] = useState<string | null>(null);
  const [backingUpCustom, setBackingUpCustom] = useState(false);

  const [editorState, setEditorState] = useState<{
    mode: "create" | "edit" | "duplicate";
    skill?: SkillDetail | null;
  } | null>(null);
  const [showImport, setShowImport] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<SkillView | null>(null);

  const skillsQuery = useQuery({
    queryKey: ["skills"],
    queryFn: async () => (await api.skillList()) ?? [],
  });

  const allSkills = useMemo(() => skillsQuery.data ?? [], [skillsQuery.data]);

  const sourceCounts = useMemo(() => {
    let builtin = 0;
    let research = 0;
    let community = 0;
    let custom = 0;
    for (const s of allSkills) {
      if (s.source === "builtin") builtin += 1;
      else if (s.source === "research") research += 1;
      else if (s.source === "community") community += 1;
      else if (s.source === "custom" || s.source === "skill_md") custom += 1;
    }
    return {
      all: allSkills.length,
      builtin,
      research,
      community,
      custom,
    };
  }, [allSkills]);

  const communitySkills = useMemo(
    () => allSkills.filter((s) => s.source === "community"),
    [allSkills],
  );
  const enabledCommunityCount = useMemo(
    () => communitySkills.filter((s) => s.enabled).length,
    [communitySkills],
  );

  const filteredSkills = useMemo(() => {
    const q = search.trim().toLowerCase();
    return allSkills.filter((skill) => {
      if (stageFilter !== "all" && skill.stage !== stageFilter) return false;
      if (sourceFilter === "builtin" && skill.source !== "builtin") return false;
      if (sourceFilter === "research" && skill.source !== "research") return false;
      if (sourceFilter === "community" && skill.source !== "community") return false;
      if (sourceFilter === "custom" && skill.source !== "custom" && skill.source !== "skill_md") {
        return false;
      }
      if (categoryFilter !== "all" && skill.attribution?.category !== categoryFilter) {
        return false;
      }
      if (statusFilter === "enabled" && !skill.enabled) return false;
      if (statusFilter === "disabled" && skill.enabled) return false;
      if (!q) return true;
      const zhName = (skill.name["zh-CN"] ?? "").toLowerCase();
      const enName = (skill.name["en-US"] ?? "").toLowerCase();
      const zhDesc = (skill.description["zh-CN"] ?? "").toLowerCase();
      const enDesc = (skill.description["en-US"] ?? "").toLowerCase();
      const repo = (skill.attribution?.repo ?? "").toLowerCase();
      const author = (skill.attribution?.author ?? "").toLowerCase();
      const category = (skill.attribution?.category ?? "").toLowerCase();
      const license = (skill.attribution?.license ?? "").toLowerCase();
      return (
        skill.id.toLowerCase().includes(q) ||
        zhName.includes(q) ||
        enName.includes(q) ||
        zhDesc.includes(q) ||
        enDesc.includes(q) ||
        repo.includes(q) ||
        author.includes(q) ||
        category.includes(q) ||
        license.includes(q)
      );
    });
  }, [allSkills, categoryFilter, search, sourceFilter, stageFilter, statusFilter]);

  useEffect(() => {
    if (filteredSkills.length === 0) {
      setSelectedSlug(null);
      return;
    }
    if (!selectedSlug || !filteredSkills.some((s) => s.id === selectedSlug)) {
      setSelectedSlug(filteredSkills[0].id);
    }
  }, [filteredSkills, selectedSlug]);

  const detailQuery = useQuery({
    queryKey: ["skill", selectedSlug],
    queryFn: () => api.skillGet(selectedSlug!),
    enabled: Boolean(selectedSlug),
  });

  useEffect(() => {
    setExportKsskillSuccess(null);
  }, [selectedSlug]);

  const toggleMutation = useMutation({
    mutationFn: ({ slug, enabled }: { slug: string; enabled: boolean }) =>
      api.skillToggle(slug, enabled),
    onSuccess: async (updated) => {
      setActionError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["skills"] }),
        qc.invalidateQueries({ queryKey: ["skill", updated.id] }),
      ]);
    },
    onError: (err) => {
      setActionError(errorText(err));
    },
  });

  const bulkCommunityMutation = useMutation({
    mutationFn: async (enabled: boolean) => {
      const targets = communitySkills.filter((s) => s.enabled !== enabled);
      if (targets.length === 0) return;
      const results = await Promise.allSettled(
        targets.map((s) => api.skillToggle(s.id, enabled)),
      );
      const firstRejected = results.find(
        (r): r is PromiseRejectedResult => r.status === "rejected",
      );
      if (firstRejected) {
        throw firstRejected.reason;
      }
    },
    onSuccess: async () => {
      setActionError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["skills"] }),
        selectedSlug
          ? qc.invalidateQueries({ queryKey: ["skill", selectedSlug] })
          : Promise.resolve(),
      ]);
    },
    onError: async (err) => {
      setActionError(errorText(err));
      await qc.invalidateQueries({ queryKey: ["skills"] });
    },
  });

  const deleteMutation = useMutation({
    mutationFn: (slug: string) => api.skillDeleteCustom(slug),
    onSuccess: async (_res, slug) => {
      setActionError(null);
      setDeleteTarget(null);
      if (selectedSlug === slug) {
        setSelectedSlug(null);
      }
      await qc.invalidateQueries({ queryKey: ["skills"] });
    },
    onError: (err) => {
      setActionError(errorText(err));
      setDeleteTarget(null);
    },
  });

  const handleSavedOrImported = async (detail: SkillDetail, opts?: { keepOpen?: boolean }) => {
    setEditorState(null);
    if (!opts?.keepOpen) {
      setShowImport(false);
    }
    setActionError(null);
    setSelectedSlug(detail.id);
    await Promise.all([
      qc.invalidateQueries({ queryKey: ["skills"] }),
      qc.invalidateQueries({ queryKey: ["skill", detail.id] }),
    ]);
  };

  const handleExportKsskill = async (skillDetail: SkillDetail) => {
    if (exportingKsskill) return;
    setActionError(null);
    setExportKsskillSuccess(null);
    try {
      const remappedFileName =
        skillDetail.source === "builtin" ||
        skillDetail.source === "research" ||
        skillDetail.source === "community"
          ? `${skillDetail.id.replace(/^(?:ks|community)\./, "custom.")}.ksskill`
          : `${skillDetail.id}.ksskill`;
      const outputPath = await save({
        defaultPath: remappedFileName,
        filters: [{ name: "KnowStar Skill Package", extensions: ["ksskill"] }],
      });
      if (typeof outputPath !== "string" || !outputPath.trim()) return;
      setExportingKsskill(true);
      const res = await api.skillExportKsskill(skillDetail.id, outputPath.trim());
      setExportKsskillSuccess(t("skills.exportKsskillSuccess", { path: res.outputPath }));
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setExportingKsskill(false);
    }
  };

  const handleBackupCustomSkills = async () => {
    if (backingUpCustom) return;
    setActionError(null);
    setExportKsskillSuccess(null);
    try {
      const outputPath = await save({
        defaultPath: "knowstar-custom-skills-backup.zip",
        filters: [{ name: "ZIP Archive", extensions: ["zip"] }],
      });
      if (typeof outputPath !== "string" || !outputPath.trim()) return;
      setBackingUpCustom(true);
      const res = await api.skillExportCustomBundle(outputPath.trim());
      setExportKsskillSuccess(
        t("skills.backupCustomSuccess", {
          count: res.exportedCount,
          path: res.outputPath,
        }),
      );
    } catch (err) {
      setActionError(errorText(err));
    } finally {
      setBackingUpCustom(false);
    }
  };

  const handleExportMd = (detail: SkillDetail) => {
    const content = detail.skillMd;
    const blob = new Blob([content], { type: "text/markdown;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = `${detail.id}.md`;
    document.body.appendChild(a);
    a.click();
    a.remove();
    URL.revokeObjectURL(url);
  };

  const handleCopyMd = async (detail: SkillDetail) => {
    if (navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(detail.skillMd);
      setCopiedSlug(detail.id);
      window.setTimeout(() => setCopiedSlug((cur) => (cur === detail.id ? null : cur)), 1800);
    }
  };

  const detail = detailQuery.data;

  return (
    <div className="space-y-6" data-testid="skills-page">
      <PageHeader
        title={t("skills.title")}
        description={t("skills.desc")}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {sourceCounts.custom > 0 && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="skills-backup-custom-btn"
                disabled={backingUpCustom}
                onClick={() => void handleBackupCustomSkills()}
              >
                {backingUpCustom ? (
                  <Loader2 className="size-4 animate-spin" />
                ) : (
                  <Package className="size-4" />
                )}
                {t("skills.backupCustomBtn")}
              </Button>
            )}
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="skills-import-btn"
              onClick={() => setShowImport(true)}
            >
              <FileUp className="size-4" />
              {t("skills.importMd")}
            </Button>
            <Button
              type="button"
              size="sm"
              data-testid="skills-create-btn"
              onClick={() => setEditorState({ mode: "create", skill: null })}
            >
              <Plus className="size-4" />
              {t("skills.create")}
            </Button>
          </div>
        }
      />

      <div className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div
            role="tablist"
            aria-label={t("skills.allSources")}
            className="inline-flex flex-wrap items-center rounded-lg border border-border bg-muted/35 p-1 text-xs"
          >
            {(
              [
                { value: "all", label: t("skills.sources.all"), count: sourceCounts.all },
                { value: "builtin", label: t("skills.sources.builtin"), count: sourceCounts.builtin },
                { value: "research", label: t("skills.sources.research"), count: sourceCounts.research },
                {
                  value: "community",
                  label: t("skills.sources.community"),
                  count: sourceCounts.community,
                },
                {
                  value: "custom",
                  label: t("skills.sources.customShort"),
                  count: sourceCounts.custom,
                },
              ] as const
            ).map((tab) => {
              const active = sourceFilter === tab.value;
              return (
                <button
                  key={tab.value}
                  type="button"
                  role="tab"
                  aria-selected={active}
                  data-testid={`skills-source-tab-${tab.value}`}
                  onClick={() => setSourceFilter(tab.value)}
                  className={cn(
                    "inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 font-medium transition-colors",
                    active
                      ? "ks-glass-pill border text-foreground"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <span>{tab.label}</span>
                  <span
                    className={cn(
                      "rounded-full px-1.5 py-0 text-[10px] tabular-nums",
                      active ? "bg-primary/15 text-primary" : "bg-muted text-muted-foreground",
                    )}
                  >
                    {tab.count}
                  </span>
                </button>
              );
            })}
          </div>

          {communitySkills.length > 0 && (
            <div
              data-testid="skills-community-bulk-controls"
              className="flex flex-wrap items-center gap-2 text-xs"
            >
              <span className="text-muted-foreground">
                {t("skills.communityBulk.summary", {
                  enabled: enabledCommunityCount,
                  total: communitySkills.length,
                })}
              </span>
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="skills-community-enable-all"
                disabled={
                  bulkCommunityMutation.isPending ||
                  enabledCommunityCount === communitySkills.length
                }
                onClick={() => bulkCommunityMutation.mutate(true)}
                className="h-7 px-2.5 text-xs"
              >
                {bulkCommunityMutation.isPending && bulkCommunityMutation.variables === true && (
                  <Loader2 className="size-3 animate-spin" />
                )}
                {bulkCommunityMutation.isPending && bulkCommunityMutation.variables === true
                  ? t("skills.communityBulk.updating")
                  : t("skills.communityBulk.enableAll")}
              </Button>
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="skills-community-disable-all"
                disabled={bulkCommunityMutation.isPending || enabledCommunityCount === 0}
                onClick={() => bulkCommunityMutation.mutate(false)}
                className="h-7 px-2.5 text-xs"
              >
                {bulkCommunityMutation.isPending && bulkCommunityMutation.variables === false && (
                  <Loader2 className="size-3 animate-spin" />
                )}
                {bulkCommunityMutation.isPending && bulkCommunityMutation.variables === false
                  ? t("skills.communityBulk.updating")
                  : t("skills.communityBulk.disableAll")}
              </Button>
            </div>
          )}
        </div>

        <div className="flex flex-wrap items-center gap-3">
          <div className="relative min-w-[220px] flex-1">
            <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              data-testid="skills-search-input"
              className="pl-9"
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              placeholder={t("skills.searchPlaceholder")}
            />
          </div>

          <Select
            data-testid="skills-stage-filter"
            className="w-40"
            value={stageFilter}
            onChange={(e) => setStageFilter(e.target.value)}
            aria-label={t("skills.allStages")}
          >
            <option value="all">{t("skills.allStages")}</option>
            {(["preview", "learn", "practice", "mistakes", "review", "research", "any"] as const).map((st) => (
              <option key={st} value={st}>
                {t(`skills.stages.${st}`)}
              </option>
            ))}
          </Select>

          <Select
            data-testid="skills-source-filter"
            className="w-40"
            value={sourceFilter}
            onChange={(e) => setSourceFilter(e.target.value as SourceFilter)}
            aria-label={t("skills.allSources")}
          >
            <option value="all">{t("skills.sources.all")}</option>
            <option value="builtin">{t("skills.sources.builtin")}</option>
            <option value="research">{t("skills.sources.research")}</option>
            <option value="community">{t("skills.sources.community")}</option>
            <option value="custom">{t("skills.sources.custom")}</option>
          </Select>

          <Select
            data-testid="skills-category-filter"
            className="w-40"
            value={categoryFilter}
            onChange={(e) => setCategoryFilter(e.target.value)}
            aria-label={t("skills.allCategories")}
          >
            <option value="all">{t("skills.allCategories")}</option>
            {(
              [
                "notes",
                "writing-polish",
                "academic",
                "research",
                "critical-thinking",
                "diagrams",
                "reflection",
                "accessibility",
                "tutor-socratic",
                "slides",
              ] as const
            ).map((cat) => (
              <option key={cat} value={cat}>
                {t(`skills.categories.${cat}`)}
              </option>
            ))}
          </Select>

          <Select
            data-testid="skills-status-filter"
            className="w-36"
            value={statusFilter}
            onChange={(e) =>
              setStatusFilter(e.target.value as "all" | "enabled" | "disabled")
            }
            aria-label={t("skills.allStatuses")}
          >
            <option value="all">{t("skills.allStatuses")}</option>
            <option value="enabled">{t("skills.statusEnabled")}</option>
            <option value="disabled">{t("skills.statusDisabled")}</option>
          </Select>
        </div>
      </div>

      {(skillsQuery.error || actionError) && (
        <div
          role="alert"
          data-testid="skills-error-alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
        >
          {actionError ?? errorText(skillsQuery.error)}
        </div>
      )}

      {exportKsskillSuccess && (
        <div
          role="status"
          data-testid="skill-export-ksskill-success"
          className="rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
        >
          {exportKsskillSuccess}
        </div>
      )}

      {skillsQuery.isLoading ? (
        <div className="py-12 text-center text-sm text-muted-foreground">
          {t("common.loading")}
        </div>
      ) : filteredSkills.length === 0 ? (
        <EmptyState
          icon={Puzzle}
          title={t("skills.empty")}
          description={t("skills.emptyDesc")}
        />
      ) : (
        <div className="grid gap-6 lg:grid-cols-[minmax(300px,380px)_1fr]">
          <div className="space-y-2.5" data-testid="skills-list">
            {filteredSkills.map((skill) => {
              const selected = skill.id === selectedSlug;
              const title = localizedText(skill.name, i18n.language, skill.id);
              const desc = localizedText(skill.description, i18n.language, "");
              const isBuiltin = skill.source === "builtin";
              const isResearch = skill.source === "research";
              const isCommunity = skill.source === "community";
              const attr = skill.attribution;
              return (
                <div
                  key={skill.id}
                  data-testid={`skill-card-${skill.id}`}
                  role="button"
                  tabIndex={0}
                  onClick={() => setSelectedSlug(skill.id)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter" || e.key === " ") {
                      e.preventDefault();
                      setSelectedSlug(skill.id);
                    }
                  }}
                  className={cn(
                    "cursor-pointer rounded-xl border p-3.5 transition-colors",
                    selected
                      ? "ks-glass-pill border-primary bg-primary/8"
                      : "ks-glass-surface hover:bg-accent/40",
                    !skill.enabled && "opacity-75",
                  )}
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0">
                      <div className="truncate text-sm font-semibold text-foreground">{title}</div>
                      <div className="truncate font-mono text-[11px] text-muted-foreground">
                        {skill.id} · v{skill.version}
                      </div>
                    </div>

                    <button
                      type="button"
                      role="switch"
                      aria-checked={skill.enabled}
                      aria-label={t("skills.toggleAria", { name: title })}
                      data-testid={`skill-toggle-${skill.id}`}
                      disabled={toggleMutation.isPending || bulkCommunityMutation.isPending}
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleMutation.mutate({
                          slug: skill.id,
                          enabled: !skill.enabled,
                        });
                      }}
                      className={cn(
                        "shrink-0 rounded-full border px-2.5 py-0.5 text-[11px] font-medium transition-colors",
                        skill.enabled
                          ? "border-emerald-500/40 bg-emerald-500/15 text-emerald-700 dark:text-emerald-300"
                          : "border-border bg-muted text-muted-foreground",
                      )}
                    >
                      {skill.enabled ? t("skills.enabled") : t("skills.disabled")}
                    </button>
                  </div>

                  {desc && (
                    <p className="mt-1.5 line-clamp-2 text-xs text-muted-foreground">{desc}</p>
                  )}

                  <div className="mt-2.5 flex flex-wrap items-center gap-1.5">
                    <Badge
                      className={cn(
                        "text-[10px]",
                        isBuiltin
                          ? "bg-muted text-muted-foreground"
                          : isResearch
                            ? "border-sky-500/40 bg-sky-500/10 text-sky-700 dark:text-sky-300"
                            : isCommunity
                              ? "border-indigo-500/40 bg-indigo-500/10 text-indigo-700 dark:text-indigo-300"
                              : "border-primary/40 bg-primary/10 text-primary",
                      )}
                    >
                      {isBuiltin
                        ? t("skills.builtinBadge")
                        : isResearch
                          ? t("skills.researchBadge")
                          : isCommunity
                            ? t("skills.communityBadge")
                            : skill.source === "skill_md"
                              ? t("skills.importedBadge")
                              : t("skills.customBadge")}
                    </Badge>
                    {isCommunity && attr && (
                      <>
                        <Badge
                          data-testid={`skill-stars-${skill.id}`}
                          className="gap-0.5 border-amber-500/40 bg-amber-500/10 text-[10px] tabular-nums text-amber-800 dark:text-amber-300"
                        >
                          ★ {formatSkillStars(attr.stars)}
                        </Badge>
                        <Badge
                          data-testid={`skill-license-${skill.id}`}
                          className="ks-glass-surface font-mono text-[10px] text-muted-foreground"
                        >
                          {attr.license}
                        </Badge>
                        {attr.category && (
                          <Badge className="ks-glass-surface text-[10px] text-muted-foreground">
                            {t(`skills.categories.${attr.category}`, {
                              defaultValue: attr.category,
                            })}
                          </Badge>
                        )}
                      </>
                    )}
                    <Badge className="ks-glass-surface text-[10px]">
                      {t(`skills.stages.${skill.stage}`, { defaultValue: skill.stage })}
                    </Badge>
                    <Badge className="ks-glass-surface font-mono text-[10px]">{skill.outputType}</Badge>
                  </div>
                </div>
              );
            })}
          </div>

          <div data-testid="skill-inspector">
            {detailQuery.isLoading ? (
              <Card>
                <CardContent className="py-12 text-center text-sm text-muted-foreground">
                  {t("common.loading")}
                </CardContent>
              </Card>
            ) : detailQuery.error ? (
              <div
                role="alert"
                className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-xs text-destructive"
              >
                {errorText(detailQuery.error)}
              </div>
            ) : !detail ? (
              <Card>
                <CardContent className="py-12 text-center text-sm text-muted-foreground">
                  {t("skills.selectPrompt")}
                </CardContent>
              </Card>
            ) : (
              <Card>
                <CardHeader className="border-b border-border pb-4">
                  <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="min-w-0">
                      <CardTitle className="text-lg">
                        {localizedText(detail.name, i18n.language, detail.id)}
                      </CardTitle>
                      <CardDescription className="mt-1">
                        {localizedText(detail.description, i18n.language, "")}
                      </CardDescription>
                    </div>

                    <div className="flex flex-wrap items-center gap-2">
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        data-testid="skill-duplicate-btn"
                        onClick={() => setEditorState({ mode: "duplicate", skill: detail })}
                      >
                        <Copy className="size-3.5" />
                        {t("skills.actions.duplicate")}
                      </Button>

                      {detail.source !== "builtin" &&
                        detail.source !== "research" &&
                        detail.source !== "community" && (
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          data-testid="skill-edit-btn"
                          onClick={() => setEditorState({ mode: "edit", skill: detail })}
                        >
                          <Pencil className="size-3.5" />
                          {t("skills.actions.edit")}
                        </Button>
                      )}

                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        data-testid="skill-export-md-btn"
                        onClick={() => handleExportMd(detail)}
                      >
                        <Download className="size-3.5" />
                        {t("skills.actions.exportMd")}
                      </Button>

                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        data-testid="skill-export-ksskill-btn"
                        disabled={exportingKsskill}
                        onClick={() => void handleExportKsskill(detail)}
                      >
                        {exportingKsskill ? (
                          <Loader2 className="size-3.5 animate-spin" />
                        ) : (
                          <Package className="size-3.5" />
                        )}
                        {t("skills.exportKsskill")}
                      </Button>

                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        data-testid="skill-copy-md-btn"
                        onClick={() => void handleCopyMd(detail)}
                      >
                        {copiedSlug === detail.id ? (
                          <Check className="size-3.5 text-emerald-600" />
                        ) : (
                          <Copy className="size-3.5" />
                        )}
                        {copiedSlug === detail.id
                          ? t("skills.actions.copied")
                          : t("skills.actions.copyMd")}
                      </Button>

                      {detail.source !== "builtin" &&
                        detail.source !== "research" &&
                        detail.source !== "community" && (
                        <Button
                          type="button"
                          variant="destructive"
                          size="sm"
                          data-testid={`skill-delete-${detail.id}`}
                          onClick={() => setDeleteTarget(detail)}
                        >
                          <Trash2 className="size-3.5" />
                          {t("skills.actions.delete")}
                        </Button>
                      )}
                    </div>
                  </div>

                  {detail.source === "builtin" && (
                    <p className="mt-2 rounded-md bg-muted/50 px-3 py-1.5 text-xs text-muted-foreground">
                      {t("skills.readonlyBuiltinHint")}
                    </p>
                  )}

                  {detail.source === "research" && (
                    <p className="mt-2 rounded-md bg-muted/50 px-3 py-1.5 text-xs text-muted-foreground">
                      {t("skills.readonlyResearchHint")}
                    </p>
                  )}

                  {detail.source === "community" && (
                    <div className="mt-2 space-y-2.5">
                      <p className="rounded-md bg-muted/50 px-3 py-1.5 text-xs text-muted-foreground">
                        {t("skills.readonlyCommunityHint")}
                      </p>

                      {detail.attribution && (
                        <div
                          data-testid="skill-attribution-card"
                          className="space-y-2.5 rounded-lg border border-indigo-500/30 bg-indigo-500/5 p-3 text-xs"
                        >
                          <div className="flex flex-wrap items-center justify-between gap-2">
                            <div className="flex flex-wrap items-center gap-2">
                              <span className="font-semibold text-foreground">
                                {t("skills.attribution.title")}
                              </span>
                              {isSafeGitHubUrl(detail.attribution.repoUrl) ? (
                                <a
                                  href={detail.attribution.repoUrl}
                                  target="_blank"
                                  rel="noopener noreferrer"
                                  data-testid="skill-attribution-repo-link"
                                  onClick={(e) => {
                                    e.preventDefault();
                                    void openExternalGitHubUrl(detail.attribution!.repoUrl);
                                  }}
                                  className="inline-flex items-center gap-1 font-mono font-medium text-primary hover:underline"
                                >
                                  {detail.attribution.repo}
                                  <ExternalLink className="size-3" />
                                </a>
                              ) : (
                                <span className="font-mono text-muted-foreground">
                                  {detail.attribution.repo}
                                </span>
                              )}
                            </div>

                            {isSafeGitHubUrl(detail.attribution.url) && (
                              <a
                                href={detail.attribution.url}
                                target="_blank"
                                rel="noopener noreferrer"
                                data-testid="skill-attribution-file-link"
                                onClick={(e) => {
                                  e.preventDefault();
                                  void openExternalGitHubUrl(detail.attribution!.url);
                                }}
                                className="inline-flex items-center gap-1 text-[11px] font-medium text-primary hover:underline"
                              >
                                {t("skills.attribution.sourceFile")}
                                <ExternalLink className="size-3" />
                              </a>
                            )}
                          </div>

                          <div className="grid gap-2 sm:grid-cols-2 lg:grid-cols-3">
                            <div className="ks-glass-surface flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5">
                              <Star className="size-3.5 shrink-0 fill-amber-500 text-amber-500" />
                              <span className="font-medium tabular-nums">
                                {detail.attribution.stars.toLocaleString()}
                              </span>
                              <span className="truncate text-[11px] text-muted-foreground">
                                ({t("skills.attribution.verifiedAt", {
                                  date: detail.attribution.starsVerifiedAt,
                                })})
                              </span>
                            </div>

                            <div className="ks-glass-surface flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5">
                              <Scale className="size-3.5 shrink-0 text-muted-foreground" />
                              <span className="text-muted-foreground">
                                {t("skills.attribution.license")}:
                              </span>
                              <span className="font-mono font-medium">
                                {detail.attribution.license}
                              </span>
                            </div>

                            <div className="ks-glass-surface flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5">
                              <GitCommitHorizontal className="size-3.5 shrink-0 text-muted-foreground" />
                              <span className="text-muted-foreground">
                                {t("skills.attribution.commit")}:
                              </span>
                              <span
                                className="font-mono font-medium"
                                title={detail.attribution.commitSha}
                              >
                                {detail.attribution.commitSha.slice(0, 8)}
                              </span>
                            </div>

                            <div className="ks-glass-surface truncate rounded-lg border px-2.5 py-1.5">
                              <span className="text-muted-foreground">
                                {t("skills.attribution.author")}:{" "}
                              </span>
                              <span className="font-medium">{detail.attribution.author}</span>
                            </div>

                            <div className="ks-glass-surface truncate rounded-lg border px-2.5 py-1.5">
                              <span className="text-muted-foreground">
                                {t("skills.attribution.category")}:{" "}
                              </span>
                              <span className="font-medium">
                                {t(`skills.categories.${detail.attribution.category}`, {
                                  defaultValue: detail.attribution.category,
                                })}
                              </span>
                            </div>
                          </div>

                          {detail.attribution.adaptedNote && (
                            <div
                              data-testid="skill-adapted-note"
                              className="flex items-start gap-2 rounded-md border border-amber-500/35 bg-amber-500/10 px-2.5 py-2 text-[11px] text-amber-900 dark:text-amber-200"
                            >
                              <Info className="mt-0.5 size-3.5 shrink-0" />
                              <div>
                                <span className="font-semibold">
                                  {t("skills.attribution.adaptedTitle")}:{" "}
                                </span>
                                <span>{detail.attribution.adaptedNote}</span>
                              </div>
                            </div>
                          )}
                        </div>
                      )}
                    </div>
                  )}

                  <div className="mt-3 grid gap-2 text-xs sm:grid-cols-4">
                    <div className="rounded-md border border-border bg-muted/20 px-2.5 py-1.5">
                      <span className="text-muted-foreground">{t("skills.inspector.metaVersion")}: </span>
                      <span className="font-mono font-medium">{detail.version}</span>
                    </div>
                    <div className="rounded-md border border-border bg-muted/20 px-2.5 py-1.5">
                      <span className="text-muted-foreground">{t("skills.inspector.metaStage")}: </span>
                      <span className="font-medium">
                        {t(`skills.stages.${detail.stage}`, { defaultValue: detail.stage })}
                      </span>
                    </div>
                    <div className="rounded-md border border-border bg-muted/20 px-2.5 py-1.5">
                      <span className="text-muted-foreground">{t("skills.inspector.metaOutput")}: </span>
                      <span className="font-mono font-medium">{detail.outputType}</span>
                    </div>
                    <div className="rounded-md border border-border bg-muted/20 px-2.5 py-1.5">
                      <span className="text-muted-foreground">{t("skills.inspector.metaScope")}: </span>
                      <span className="font-medium">
                        {detail.scope
                          .map((sc) => t(`skills.scopes.${sc}`, { defaultValue: sc }))
                          .join(", ")}
                      </span>
                    </div>
                  </div>
                </CardHeader>

                <CardContent className="space-y-4 pt-4">
                  <div className="inline-flex rounded-lg border border-border bg-muted/30 p-1 text-xs">
                    {(["overview", "prompts", "yaml"] as const).map((tab) => {
                      const labelKey =
                        tab === "overview"
                          ? "skills.inspector.tabOverview"
                          : tab === "prompts"
                            ? "skills.inspector.tabPrompts"
                            : "skills.inspector.tabYaml";
                      return (
                        <button
                          key={tab}
                          type="button"
                          data-testid={`skill-tab-${tab}`}
                          onClick={() => setInspectorTab(tab)}
                          className={cn(
                            "rounded-md px-3 py-1 font-medium transition-colors",
                            inspectorTab === tab
                              ? "ks-glass-pill border text-foreground"
                              : "text-muted-foreground hover:text-foreground",
                          )}
                        >
                          {t(labelKey)}
                        </button>
                      );
                    })}
                  </div>

                  {inspectorTab === "overview" && (
                    <div className="space-y-4">
                      <div className="space-y-2">
                        <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                          {t("skills.inspector.stepsTitle")}
                        </h4>
                        <StepNodeList steps={detail.steps} />
                      </div>

                      <div className="space-y-1.5">
                        <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                          {t("skills.inspector.outputTitle")}
                        </h4>
                        <div className="rounded-lg border border-border bg-muted/25 p-3 font-mono text-xs">
                          type: {detail.output.type} · from: {detail.output.from}
                        </div>
                      </div>

                      {Object.keys(detail.params).length > 0 && (
                        <div className="space-y-1.5">
                          <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                            {t("skills.inspector.paramsTitle")}
                          </h4>
                          <pre className="overflow-x-auto rounded-lg border border-border bg-muted/25 p-3 font-mono text-xs">
                            {JSON.stringify(detail.params, null, 2)}
                          </pre>
                        </div>
                      )}
                    </div>
                  )}

                  {inspectorTab === "prompts" && (
                    <div className="space-y-3">
                      {Object.keys(detail.promptTemplates).length === 0 ? (
                        <p className="text-xs text-muted-foreground">
                          {t("skills.inspector.noPrompts")}
                        </p>
                      ) : (
                        Object.entries(detail.promptTemplates)
                          .sort(([a], [b]) => a.localeCompare(b))
                          .map(([key, body]) => (
                            <div key={key} className="space-y-1">
                              <div className="font-mono text-xs font-semibold text-foreground">
                                {key}
                              </div>
                              <pre className="max-h-72 overflow-auto rounded-lg border border-border bg-muted/25 p-3 font-mono text-xs whitespace-pre-wrap">
                                {body}
                              </pre>
                            </div>
                          ))
                      )}
                    </div>
                  )}

                  {inspectorTab === "yaml" && (
                    <div className="space-y-4">
                      <div className="space-y-1.5">
                        <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                          {t("skills.inspector.yamlTitle")}
                        </h4>
                        <pre className="max-h-72 overflow-auto rounded-lg border border-border bg-muted/25 p-3 font-mono text-xs whitespace-pre-wrap">
                          {detail.definitionYaml}
                        </pre>
                      </div>
                      <div className="space-y-1.5">
                        <h4 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                          {t("skills.inspector.skillMdTitle")}
                        </h4>
                        <pre className="max-h-72 overflow-auto rounded-lg border border-border bg-muted/25 p-3 font-mono text-xs whitespace-pre-wrap">
                          {detail.skillMd}
                        </pre>
                      </div>
                    </div>
                  )}
                </CardContent>
              </Card>
            )}
          </div>
        </div>
      )}

      {editorState && (
        <SkillEditorModal
          mode={editorState.mode}
          initialSkill={editorState.skill}
          onClose={() => setEditorState(null)}
          onSaved={(saved) => void handleSavedOrImported(saved)}
        />
      )}

      {showImport && (
        <SkillImportModal
          onClose={() => setShowImport(false)}
          onImported={(imported, opts) => void handleSavedOrImported(imported, opts)}
        />
      )}

      <ConfirmModal
        isOpen={Boolean(deleteTarget)}
        title={t("skills.deleteTitle")}
        description={t("skills.deleteConfirm", {
          name: deleteTarget
            ? localizedText(deleteTarget.name, i18n.language, deleteTarget.id)
            : "",
        })}
        confirmLabel={t("common.delete")}
        variant="destructive"
        isPending={deleteMutation.isPending}
        onCancel={() => setDeleteTarget(null)}
        onConfirm={() => {
          if (deleteTarget) {
            deleteMutation.mutate(deleteTarget.id);
          }
        }}
      />
    </div>
  );
}
