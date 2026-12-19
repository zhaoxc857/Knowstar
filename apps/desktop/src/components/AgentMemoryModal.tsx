import { useEffect, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  Brain,
  CheckCircle2,
  Edit3,
  Loader2,
  Pin,
  PinOff,
  Plus,
  Search,
  Sparkles,
  Trash2,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { EmptyState } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import {
  agentApi,
  type AgentMemoryCategory,
  type AgentMemoryRecord,
  type AgentMemoryScope,
} from "@/lib/agentIpc";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import { cn } from "@/lib/utils";

export interface AgentMemoryModalProps {
  isOpen: boolean;
  onClose: () => void;
  defaultScopeKind?: AgentMemoryScope;
  defaultScopeId?: string | null;
  scopeTitle?: string | null;
}

const SCOPES: readonly AgentMemoryScope[] = ["global", "course", "research_project"] as const;

const CATEGORIES: readonly AgentMemoryCategory[] = [
  "hypothesis",
  "dataset_spec",
  "weakness_profile",
  "finding",
  "preference",
  "constraint",
] as const;

function categoryBadgeClass(category: AgentMemoryCategory): string {
  switch (category) {
    case "hypothesis":
      return "border-indigo-500/40 bg-indigo-500/12 text-indigo-700 dark:text-indigo-300";
    case "dataset_spec":
      return "border-cyan-500/40 bg-cyan-500/12 text-cyan-700 dark:text-cyan-300";
    case "weakness_profile":
      return "border-rose-500/40 bg-rose-500/12 text-rose-700 dark:text-rose-300";
    case "finding":
      return "border-emerald-500/40 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300";
    case "preference":
      return "border-amber-500/40 bg-amber-500/12 text-amber-800 dark:text-amber-300";
    case "constraint":
      return "border-violet-500/40 bg-violet-500/12 text-violet-700 dark:text-violet-300";
  }
}

interface MemoryDraftState {
  id: string | null;
  scopeKind: AgentMemoryScope;
  scopeId: string;
  category: AgentMemoryCategory;
  memoryKey: string;
  content: string;
  confidencePct: number;
  pinned: boolean;
}

export function AgentMemoryModal({
  isOpen,
  onClose,
  defaultScopeKind = "global",
  defaultScopeId = null,
  scopeTitle = null,
}: AgentMemoryModalProps) {
  if (!isOpen) return null;
  return (
    <AgentMemoryModalBody
      key={`${defaultScopeKind}:${defaultScopeId ?? ""}`}
      onClose={onClose}
      defaultScopeKind={defaultScopeKind}
      defaultScopeId={defaultScopeId}
      scopeTitle={scopeTitle}
    />
  );
}

function AgentMemoryModalBody({
  onClose,
  defaultScopeKind = "global",
  defaultScopeId = null,
  scopeTitle = null,
}: Omit<AgentMemoryModalProps, "isOpen">) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();

  const normalizedDefaultId = (defaultScopeId ?? "").trim();
  const initialScope: AgentMemoryScope =
    defaultScopeKind !== "global" && normalizedDefaultId ? defaultScopeKind : "global";

  const [activeScope, setActiveScope] = useState<AgentMemoryScope>(initialScope);
  const [scopeIdFilter, setScopeIdFilter] = useState<string>(
    initialScope === "global" ? "" : normalizedDefaultId,
  );
  const [includeGlobal, setIncludeGlobal] = useState<boolean>(initialScope !== "global");
  const [pinnedOnly, setPinnedOnly] = useState<boolean>(false);
  const [categoryFilter, setCategoryFilter] = useState<AgentMemoryCategory | "all">("all");
  const [searchQuery, setSearchQuery] = useState<string>("");

  const [draft, setDraft] = useState<MemoryDraftState | null>(null);
  const [confirmClearOpen, setConfirmClearOpen] = useState(false);
  const [confirmDeleteItem, setConfirmDeleteItem] = useState<AgentMemoryRecord | null>(null);
  const [manualFilterId, setManualFilterId] = useState(false);
  const [manualDraftId, setManualDraftId] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  const effectiveScopeId = activeScope === "global" ? "" : scopeIdFilter.trim();

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: async () => (await api.courseList(false)) ?? [],
    enabled: activeScope === "course" || draft?.scopeKind === "course",
  });

  const projectsQuery = useQuery({
    queryKey: ["researchProjects"],
    queryFn: async () => (await api.researchProjectList()) ?? [],
    enabled:
      activeScope === "research_project" || draft?.scopeKind === "research_project",
  });

  const getScopeOptions = (scope: AgentMemoryScope) => {
    if (scope === "course") {
      return (coursesQuery.data ?? []).map((c) => ({ id: c.id, title: c.title }));
    }
    if (scope === "research_project") {
      return (projectsQuery.data ?? []).map((p) => ({ id: p.id, title: p.title }));
    }
    return [];
  };

  const filterScopeOptions = getScopeOptions(activeScope);
  const draftScopeOptions = draft ? getScopeOptions(draft.scopeKind) : [];

  const memoriesQuery = useQuery({
    queryKey: [
      "agentMemories",
      {
        scopeKind: activeScope,
        scopeId: effectiveScopeId,
        includeGlobal: activeScope !== "global" && includeGlobal,
        pinnedOnly,
      },
    ],
    queryFn: async () =>
      (await agentApi.agentMemoriesList({
        scopeKind: activeScope,
        scopeId: effectiveScopeId || null,
        includeGlobal: activeScope !== "global" && includeGlobal,
        pinnedOnly,
        limit: 100,
      })) ?? [],
  });

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !confirmClearOpen && !confirmDeleteItem) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [confirmClearOpen, confirmDeleteItem, onClose]);

  const scopedUnpinnedCount = useMemo(() => {
    if (activeScope !== "global" && !effectiveScopeId) return 0;
    return (memoriesQuery.data ?? []).filter((m) => {
      if (m.pinned) return false;
      if (activeScope === "global") return m.scopeKind === "global";
      return m.scopeKind === activeScope && m.scopeId === effectiveScopeId;
    }).length;
  }, [activeScope, effectiveScopeId, memoriesQuery.data]);

  const filteredMemories = useMemo(() => {
    const list = memoriesQuery.data ?? [];
    const kw = searchQuery.trim().toLowerCase();
    return list.filter((item) => {
      if (categoryFilter !== "all" && item.category !== categoryFilter) {
        return false;
      }
      if (!kw) return true;
      return (
        item.memoryKey.toLowerCase().includes(kw) ||
        item.content.toLowerCase().includes(kw) ||
        (item.sourceAgentId ?? "").toLowerCase().includes(kw)
      );
    });
  }, [categoryFilter, memoriesQuery.data, searchQuery]);

  const upsertMutation = useMutation({
    mutationFn: (payload: {
      id?: string | null;
      scopeKind: AgentMemoryScope;
      scopeId?: string | null;
      category: AgentMemoryCategory;
      memoryKey: string;
      content: string;
      confidence?: number | null;
      pinned?: boolean | null;
    }) => agentApi.agentMemoryUpsert(payload),
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async () => {
      setDraft(null);
      setNotice(t("agentMemory.savedNotice"));
      await qc.invalidateQueries({ queryKey: ["agentMemories"] });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => agentApi.agentMemoryDelete(id),
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async () => {
      setConfirmDeleteItem(null);
      setNotice(t("agentMemory.deletedNotice"));
      await qc.invalidateQueries({ queryKey: ["agentMemories"] });
    },
    onError: (err) => {
      setConfirmDeleteItem(null);
      setActionError(errorText(err));
    },
  });

  const clearMutation = useMutation({
    mutationFn: async () => {
      if (activeScope !== "global" && !effectiveScopeId) {
        throw new Error(t("errors.invalid_input"));
      }
      return agentApi.agentMemoriesClear(
        activeScope,
        activeScope === "global" ? null : effectiveScopeId,
        true,
      );
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (clearedCount) => {
      setConfirmClearOpen(false);
      setNotice(t("agentMemory.clearedNotice", { count: clearedCount ?? 0 }));
      await qc.invalidateQueries({ queryKey: ["agentMemories"] });
    },
    onError: (err) => {
      setConfirmClearOpen(false);
      setActionError(errorText(err));
    },
  });

  const openCreateForm = () => {
    setActionError(null);
    setNotice(null);
    const defaultCat: AgentMemoryCategory =
      activeScope === "research_project"
        ? "hypothesis"
        : activeScope === "course"
          ? "weakness_profile"
          : "preference";
    setDraft({
      id: null,
      scopeKind: activeScope,
      scopeId: activeScope === "global" ? "" : effectiveScopeId || normalizedDefaultId,
      category: defaultCat,
      memoryKey: "",
      content: "",
      confidencePct: 85,
      pinned: false,
    });
  };

  const openEditForm = (item: AgentMemoryRecord) => {
    setActionError(null);
    setNotice(null);
    setDraft({
      id: item.id,
      scopeKind: item.scopeKind,
      scopeId: item.scopeKind === "global" ? "" : item.scopeId,
      category: item.category,
      memoryKey: item.memoryKey,
      content: item.content,
      confidencePct: Math.round((item.confidence ?? 0.85) * 100),
      pinned: Boolean(item.pinned),
    });
  };

  const handleScopeSwitch = (nextScope: AgentMemoryScope) => {
    if (nextScope === activeScope) return;
    setActiveScope(nextScope);
    setManualFilterId(false);
    if (nextScope === "global") {
      setScopeIdFilter("");
      setIncludeGlobal(false);
    } else {
      setScopeIdFilter(
        normalizedDefaultId && defaultScopeKind === nextScope ? normalizedDefaultId : "",
      );
      setIncludeGlobal(true);
    }
  };

  const renderCategoryLabel = (cat: AgentMemoryCategory | "all") => {
    switch (cat) {
      case "all":
        return t("agentMemory.categories.all");
      case "hypothesis":
        return t("agentMemory.categories.hypothesis");
      case "dataset_spec":
        return t("agentMemory.categories.dataset_spec");
      case "weakness_profile":
        return t("agentMemory.categories.weakness_profile");
      case "finding":
        return t("agentMemory.categories.finding");
      case "preference":
        return t("agentMemory.categories.preference");
      case "constraint":
        return t("agentMemory.categories.constraint");
    }
  };

  const renderScopeLabel = (scope: AgentMemoryScope) => {
    switch (scope) {
      case "global":
        return t("agentMemory.scopes.global");
      case "course":
        return t("agentMemory.scopes.course");
      case "research_project":
        return t("agentMemory.scopes.research_project");
    }
  };

  return (
    <div
      data-testid="agent-memory-modal-backdrop"
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-3 sm:p-6"
      onClick={(e) => {
        if (
          e.target === e.currentTarget &&
          !upsertMutation.isPending &&
          !confirmClearOpen &&
          !confirmDeleteItem
        ) {
          onClose();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label={t("agentMemory.modalTitle")}
        data-testid="agent-memory-modal"
        className="ks-glass-dense flex max-h-[88vh] w-full max-w-3xl flex-col overflow-hidden rounded-2xl border border-[var(--ks-glass-border)]"
      >
        {/* Header */}
        <div className="flex items-start justify-between gap-3 border-b border-border/60 px-5 py-4">
          <div className="min-w-0 flex-1 space-y-1">
            <div className="flex flex-wrap items-center gap-2">
              <Brain className="size-4 text-primary" />
              <h2 className="text-base font-semibold text-foreground">
                {t("agentMemory.modalTitle")}
              </h2>
              {scopeTitle && (
                <Badge className="border-primary/35 bg-primary/10 text-xs text-primary">
                  {scopeTitle}
                </Badge>
              )}
            </div>
            <p className="text-xs text-muted-foreground">{t("agentMemory.modalSubtitle")}</p>
          </div>
          <div className="flex shrink-0 items-center gap-2">
            <Button
              type="button"
              size="sm"
              data-testid="memory-new-btn"
              onClick={openCreateForm}
            >
              <Plus className="size-3.5" />
              {t("agentMemory.newMemoryBtn")}
            </Button>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={t("common.close")}
              data-testid="agent-memory-modal-close"
              onClick={onClose}
            >
              <X className="size-4" />
            </Button>
          </div>
        </div>

        {/* Scope & Filter Controls */}
        <div className="space-y-2.5 border-b border-border/60 px-5 py-3 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div
              role="tablist"
              className="ks-glass-surface inline-flex rounded-xl border border-[var(--ks-glass-border)] p-1"
            >
              {SCOPES.map((sc) => (
                <button
                  key={sc}
                  type="button"
                  role="tab"
                  aria-selected={activeScope === sc}
                  data-testid={`memory-scope-tab-${sc}`}
                  onClick={() => handleScopeSwitch(sc)}
                  className={cn(
                    "rounded-lg px-3 py-1 font-medium transition-colors",
                    activeScope === sc
                      ? "ks-glass-pill bg-primary/15 text-primary shadow-xs"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  {renderScopeLabel(sc)}
                </button>
              ))}
            </div>

            <div className="flex flex-wrap items-center gap-2">
              {activeScope !== "global" && (
                <label className="ks-glass-surface inline-flex cursor-pointer items-center gap-1.5 rounded-lg border border-[var(--ks-glass-border)] px-2.5 py-1">
                  <input
                    type="checkbox"
                    data-testid="memory-include-global-checkbox"
                    checked={includeGlobal}
                    onChange={(e) => setIncludeGlobal(e.target.checked)}
                    className="size-3.5 accent-primary"
                  />
                  <span>{t("agentMemory.includeGlobalLabel")}</span>
                </label>
              )}
              <label className="ks-glass-surface inline-flex cursor-pointer items-center gap-1.5 rounded-lg border border-[var(--ks-glass-border)] px-2.5 py-1">
                <input
                  type="checkbox"
                  data-testid="memory-pinned-only-checkbox"
                  checked={pinnedOnly}
                  onChange={(e) => setPinnedOnly(e.target.checked)}
                  className="size-3.5 accent-primary"
                />
                <span>{t("agentMemory.pinnedOnlyLabel")}</span>
              </label>
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="memory-clear-unpinned-btn"
                disabled={
                  clearMutation.isPending ||
                  (activeScope !== "global" && !effectiveScopeId) ||
                  scopedUnpinnedCount === 0
                }
                onClick={() => {
                  if (activeScope !== "global" && !effectiveScopeId) return;
                  setConfirmClearOpen(true);
                }}
              >
                <Trash2 className="size-3.5 text-destructive" />
                {t("agentMemory.clearUnpinnedBtn")}
              </Button>
            </div>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            <div className="relative min-w-[200px] flex-1">
              <Search className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                data-testid="memory-search-input"
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                placeholder={t("agentMemory.searchPlaceholder")}
                className="h-8 pl-8 text-xs"
              />
            </div>
            {activeScope !== "global" && (
              <div className="flex items-center gap-1">
                {filterScopeOptions.length > 0 && !manualFilterId ? (
                  <Select
                    aria-label={t("agentMemory.scopeIdLabel")}
                    data-testid="memory-scope-id-filter"
                    value={scopeIdFilter}
                    onChange={(e) => setScopeIdFilter(e.target.value)}
                    className="h-8 w-48 text-xs"
                  >
                    <option value="">{t("playground.scopeTargetPlaceholder")}</option>
                    {effectiveScopeId &&
                      !filterScopeOptions.some((o) => o.id === effectiveScopeId) && (
                        <option value={effectiveScopeId}>
                          {scopeTitle &&
                          effectiveScopeId === normalizedDefaultId &&
                          activeScope === defaultScopeKind
                            ? `${scopeTitle} (${effectiveScopeId})`
                            : effectiveScopeId}
                        </option>
                      )}
                    {filterScopeOptions.map((opt) => (
                      <option key={opt.id} value={opt.id}>
                        {opt.title}
                      </option>
                    ))}
                  </Select>
                ) : (
                  <Input
                    aria-label={t("agentMemory.scopeIdLabel")}
                    data-testid="memory-scope-id-filter"
                    value={scopeIdFilter}
                    onChange={(e) => setScopeIdFilter(e.target.value)}
                    placeholder={t("agentMemory.scopeIdPlaceholder")}
                    className="h-8 w-44 text-xs"
                  />
                )}
                {filterScopeOptions.length > 0 && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="icon"
                    data-testid="memory-scope-id-mode-toggle"
                    aria-label={t("common.edit")}
                    title={t("common.edit")}
                    onClick={() => setManualFilterId((v) => !v)}
                    className="size-8 shrink-0"
                  >
                    <Edit3 className="size-3.5" />
                  </Button>
                )}
              </div>
            )}
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            {(["all", ...CATEGORIES] as const).map((cat) => (
              <button
                key={cat}
                type="button"
                data-testid={`memory-category-filter-${cat}`}
                onClick={() => setCategoryFilter(cat)}
                className={cn(
                  "rounded-full border px-2.5 py-0.5 text-[11px] font-medium transition-colors",
                  categoryFilter === cat
                    ? "ks-glass-pill border-primary/45 bg-primary/15 text-primary"
                    : "ks-glass-surface border-[var(--ks-glass-border)] text-muted-foreground hover:text-foreground",
                )}
              >
                {renderCategoryLabel(cat)}
              </button>
            ))}
          </div>
        </div>

        {/* Body */}
        <div className="min-h-0 flex-1 space-y-3 overflow-y-auto px-5 py-4">
          {actionError && (
            <div
              role="alert"
              data-testid="memory-error-banner"
              className="rounded-xl border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {actionError}
            </div>
          )}

          {notice && (
            <div
              role="status"
              data-testid="memory-notice-banner"
              className="flex items-center gap-2 rounded-xl border border-emerald-500/40 bg-emerald-500/10 p-2.5 text-xs text-emerald-700 dark:text-emerald-300"
            >
              <CheckCircle2 className="size-3.5 shrink-0" />
              <span>{notice}</span>
            </div>
          )}

          {/* Create / Edit Glass Form */}
          {draft && (
            <div
              data-testid="memory-upsert-form"
              className="ks-glass-surface space-y-3 rounded-2xl border border-[var(--ks-glass-border)] p-4 text-xs"
            >
              <div className="flex items-center justify-between">
                <span className="text-sm font-semibold text-foreground">
                  {draft.id ? t("agentMemory.formTitleEdit") : t("agentMemory.formTitleCreate")}
                </span>
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => setDraft(null)}
                >
                  {t("common.cancel")}
                </Button>
              </div>

              <div className="grid gap-3 sm:grid-cols-3">
                <div className="space-y-1">
                  <Label className="text-xs">{t("agentMemory.scopeLabel")}</Label>
                  <Select
                    data-testid="memory-scope-select"
                    value={draft.scopeKind}
                    onChange={(e) => {
                      const next = e.target.value as AgentMemoryScope;
                      setManualDraftId(false);
                      setDraft((prev) =>
                        prev
                          ? {
                              ...prev,
                              scopeKind: next,
                              scopeId:
                                next === "global"
                                  ? ""
                                  : next === activeScope && effectiveScopeId
                                    ? effectiveScopeId
                                    : next === defaultScopeKind
                                      ? normalizedDefaultId
                                      : "",
                            }
                          : prev,
                      );
                    }}
                    className="h-8 text-xs"
                  >
                    {SCOPES.map((sc) => (
                      <option key={sc} value={sc}>
                        {renderScopeLabel(sc)}
                      </option>
                    ))}
                  </Select>
                </div>

                {draft.scopeKind !== "global" && (
                  <div className="space-y-1">
                    <Label className="text-xs">{t("agentMemory.scopeIdLabel")}</Label>
                    <div className="flex items-center gap-1">
                      {draftScopeOptions.length > 0 && !manualDraftId ? (
                        <Select
                          aria-label={t("agentMemory.scopeIdLabel")}
                          data-testid="memory-scope-id-input"
                          value={draft.scopeId}
                          onChange={(e) =>
                            setDraft((prev) => (prev ? { ...prev, scopeId: e.target.value } : prev))
                          }
                          className="h-8 flex-1 text-xs"
                        >
                          <option value="">{t("playground.scopeTargetPlaceholder")}</option>
                          {draft.scopeId.trim() &&
                            !draftScopeOptions.some((o) => o.id === draft.scopeId.trim()) && (
                              <option value={draft.scopeId.trim()}>{draft.scopeId.trim()}</option>
                            )}
                          {draftScopeOptions.map((opt) => (
                            <option key={opt.id} value={opt.id}>
                              {opt.title}
                            </option>
                          ))}
                        </Select>
                      ) : (
                        <Input
                          aria-label={t("agentMemory.scopeIdLabel")}
                          data-testid="memory-scope-id-input"
                          value={draft.scopeId}
                          onChange={(e) =>
                            setDraft((prev) => (prev ? { ...prev, scopeId: e.target.value } : prev))
                          }
                          placeholder={t("agentMemory.scopeIdPlaceholder")}
                          className="h-8 flex-1 text-xs"
                        />
                      )}
                      {draftScopeOptions.length > 0 && (
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          aria-label={t("common.edit")}
                          title={t("common.edit")}
                          onClick={() => setManualDraftId((v) => !v)}
                          className="size-8 shrink-0"
                        >
                          <Edit3 className="size-3.5" />
                        </Button>
                      )}
                    </div>
                  </div>
                )}

                <div className="space-y-1">
                  <Label className="text-xs">{t("agentMemory.categoryLabel")}</Label>
                  <Select
                    data-testid="memory-category-select"
                    value={draft.category}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev
                          ? { ...prev, category: e.target.value as AgentMemoryCategory }
                          : prev,
                      )
                    }
                    className="h-8 text-xs"
                  >
                    {CATEGORIES.map((cat) => (
                      <option key={cat} value={cat}>
                        {renderCategoryLabel(cat)}
                      </option>
                    ))}
                  </Select>
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-[1fr_180px]">
                <div className="space-y-1">
                  <Label className="text-xs">{t("agentMemory.keyLabel")}</Label>
                  <Input
                    data-testid="memory-key-input"
                    value={draft.memoryKey}
                    onChange={(e) =>
                      setDraft((prev) => (prev ? { ...prev, memoryKey: e.target.value } : prev))
                    }
                    placeholder={t("agentMemory.keyPlaceholder")}
                    className="h-8 font-mono text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">
                    {t("agentMemory.confidenceLabel", { pct: draft.confidencePct })}
                  </Label>
                  <input
                    type="range"
                    min={10}
                    max={100}
                    step={5}
                    data-testid="memory-confidence-slider"
                    value={draft.confidencePct}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev ? { ...prev, confidencePct: Number(e.target.value) } : prev,
                      )
                    }
                    className="mt-1.5 w-full accent-primary"
                  />
                </div>
              </div>

              <div className="space-y-1">
                <Label className="text-xs">{t("agentMemory.contentLabel")}</Label>
                <Textarea
                  rows={3}
                  data-testid="memory-content-input"
                  value={draft.content}
                  onChange={(e) =>
                    setDraft((prev) => (prev ? { ...prev, content: e.target.value } : prev))
                  }
                  placeholder={t("agentMemory.contentPlaceholder")}
                  className="text-xs"
                />
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2">
                <label className="inline-flex cursor-pointer items-center gap-1.5">
                  <input
                    type="checkbox"
                    data-testid="memory-pin-checkbox"
                    checked={draft.pinned}
                    onChange={(e) =>
                      setDraft((prev) => (prev ? { ...prev, pinned: e.target.checked } : prev))
                    }
                    className="size-3.5 accent-primary"
                  />
                  <span>{t("agentMemory.pinLabel")}</span>
                </label>

                <Button
                  type="button"
                  size="sm"
                  data-testid="memory-save-btn"
                  disabled={
                    upsertMutation.isPending ||
                    !draft.memoryKey.trim() ||
                    !draft.content.trim() ||
                    (draft.scopeKind !== "global" && !draft.scopeId.trim())
                  }
                  onClick={() =>
                    upsertMutation.mutate({
                      id: draft.id,
                      scopeKind: draft.scopeKind,
                      scopeId: draft.scopeKind === "global" ? "" : draft.scopeId.trim(),
                      category: draft.category,
                      memoryKey: draft.memoryKey.trim(),
                      content: draft.content.trim(),
                      confidence: Math.min(1, Math.max(0, draft.confidencePct / 100)),
                      pinned: draft.pinned,
                    })
                  }
                >
                  {upsertMutation.isPending && <Loader2 className="size-3.5 animate-spin" />}
                  {t("common.save")}
                </Button>
              </div>
            </div>
          )}

          {/* Memories Ledger */}
          {memoriesQuery.isLoading ? (
            <div className="flex items-center justify-center gap-2 py-10 text-xs text-muted-foreground">
              <Loader2 className="size-4 animate-spin text-primary" />
              <span>{t("common.loading")}</span>
            </div>
          ) : memoriesQuery.error ? (
            <div
              role="alert"
              data-testid="memory-query-error"
              className="rounded-xl border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {errorText(memoriesQuery.error)}
            </div>
          ) : filteredMemories.length === 0 ? (
            <EmptyState
              icon={Sparkles}
              title={t("agentMemory.emptyTitle")}
              description={t("agentMemory.emptyDesc")}
            />
          ) : (
            <div className="space-y-2.5" data-testid="memory-items-list">
              {filteredMemories.map((item) => (
                <div
                  key={item.id}
                  data-testid={`memory-row-${item.id}`}
                  className="ks-glass-surface rounded-xl border border-[var(--ks-glass-border)] p-3.5 text-xs transition-colors"
                >
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="min-w-0 flex-1 space-y-1.5">
                      <div className="flex flex-wrap items-center gap-1.5">
                        <span className="font-mono text-xs font-semibold text-foreground">
                          {item.memoryKey}
                        </span>
                        <Badge
                          data-testid={`memory-category-badge-${item.id}`}
                          className={cn("text-[10px]", categoryBadgeClass(item.category))}
                        >
                          {renderCategoryLabel(item.category)}
                        </Badge>
                        <Badge className="bg-muted/70 text-[10px] text-muted-foreground">
                          {renderScopeLabel(item.scopeKind)}
                        </Badge>
                        {item.pinned && (
                          <Badge
                            data-testid={`memory-pinned-badge-${item.id}`}
                            className="border-amber-500/40 bg-amber-500/12 text-[10px] text-amber-800 dark:text-amber-300"
                          >
                            <Pin className="mr-0.5 size-2.5" />
                            {t("agentMemory.pinnedBadge")}
                          </Badge>
                        )}
                      </div>

                      <p className="whitespace-pre-wrap leading-relaxed text-foreground/95">
                        {item.content}
                      </p>

                      <div className="flex flex-wrap items-center gap-3 text-[11px] text-muted-foreground">
                        {item.sourceAgentId && (
                          <span>{t("agentMemory.sourceAgent", { agent: item.sourceAgentId })}</span>
                        )}
                        <span>
                          {t("agentMemory.confidenceLabel", {
                            pct: Math.round((item.confidence ?? 0.85) * 100),
                          })}
                        </span>
                        <span>{t("agentMemory.accessCount", { count: item.accessCount ?? 0 })}</span>
                      </div>
                    </div>

                    <div className="flex shrink-0 items-center gap-1">
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        title={item.pinned ? t("agentMemory.unpinAction") : t("agentMemory.pinAction")}
                        aria-label={
                          item.pinned ? t("agentMemory.unpinAction") : t("agentMemory.pinAction")
                        }
                        data-testid={`memory-pin-btn-${item.id}`}
                        disabled={upsertMutation.isPending}
                        onClick={() =>
                          upsertMutation.mutate({
                            id: item.id,
                            scopeKind: item.scopeKind,
                            scopeId: item.scopeId,
                            category: item.category,
                            memoryKey: item.memoryKey,
                            content: item.content,
                            confidence: item.confidence,
                            pinned: !item.pinned,
                          })
                        }
                      >
                        {item.pinned ? (
                          <PinOff className="size-3.5 text-amber-600 dark:text-amber-400" />
                        ) : (
                          <Pin className="size-3.5 text-muted-foreground" />
                        )}
                      </Button>

                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        title={t("common.edit")}
                        aria-label={t("common.edit")}
                        data-testid={`memory-edit-btn-${item.id}`}
                        onClick={() => openEditForm(item)}
                      >
                        <Edit3 className="size-3.5" />
                      </Button>

                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        title={t("common.delete")}
                        aria-label={t("common.delete")}
                        data-testid={`memory-delete-btn-${item.id}`}
                        disabled={deleteMutation.isPending}
                        onClick={() => setConfirmDeleteItem(item)}
                      >
                        <Trash2 className="size-3.5 text-destructive" />
                      </Button>
                    </div>
                  </div>
                </div>
              ))}
            </div>
          )}
        </div>

        <ConfirmModal
          isOpen={confirmClearOpen}
          title={t("agentMemory.clearConfirmTitle")}
          description={t("agentMemory.clearConfirmDesc")}
          isPending={clearMutation.isPending}
          onCancel={() => setConfirmClearOpen(false)}
          onConfirm={() => {
            if (activeScope !== "global" && !effectiveScopeId) {
              setConfirmClearOpen(false);
              return;
            }
            clearMutation.mutate();
          }}
        />

        <ConfirmModal
          isOpen={Boolean(confirmDeleteItem)}
          title={
            confirmDeleteItem
              ? `${t("common.delete")} · ${confirmDeleteItem.memoryKey}`
              : t("common.delete")
          }
          description={confirmDeleteItem?.content ?? ""}
          isPending={deleteMutation.isPending}
          onCancel={() => setConfirmDeleteItem(null)}
          onConfirm={() => {
            if (confirmDeleteItem) {
              deleteMutation.mutate(confirmDeleteItem.id);
            }
          }}
        />
      </div>
    </div>
  );
}
