import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  CheckCircle2,
  ChevronDown,
  Database,
  Edit3,
  Loader2,
  Lock,
  Plus,
  Save,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Trash2,
  Unlock,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { DocRenderer } from "@/components/DocRenderer";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { EmptyState } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  researchWorkbenchApi,
  type DatasetArchitectRunResult,
  type DatasetRole,
  type DatasetSpecStatus,
  type EpistemicMode,
  type EpistemicValidationReport,
  type ResearchDatasetSpec,
} from "@/lib/researchWorkbenchIpc";
import { cn } from "@/lib/utils";

const DATASET_ROLES: readonly DatasetRole[] = [
  "primary",
  "benchmark",
  "synthetic",
  "evaluation",
] as const;

const DATASET_STATUSES: readonly DatasetSpecStatus[] = [
  "draft",
  "validated",
  "frozen",
] as const;

function statusBadgeClass(status: DatasetSpecStatus): string {
  switch (status) {
    case "frozen":
      return "border-violet-500/45 bg-violet-500/15 text-violet-700 dark:text-violet-300";
    case "validated":
      return "border-emerald-500/45 bg-emerald-500/15 text-emerald-700 dark:text-emerald-300";
    case "draft":
      return "bg-muted/75 text-muted-foreground";
  }
}

function roleBadgeClass(role: DatasetRole): string {
  switch (role) {
    case "primary":
      return "border-primary/40 bg-primary/12 text-primary";
    case "benchmark":
      return "border-sky-500/40 bg-sky-500/12 text-sky-700 dark:text-sky-300";
    case "synthetic":
      return "border-amber-500/40 bg-amber-500/12 text-amber-800 dark:text-amber-300";
    case "evaluation":
      return "border-indigo-500/40 bg-indigo-500/12 text-indigo-700 dark:text-indigo-300";
  }
}

function normalizeJsonRecord(raw: unknown, fallbackRaw?: unknown): Record<string, unknown> {
  const candidate = raw !== undefined ? raw : fallbackRaw;
  if (!candidate) return {};
  if (typeof candidate === "string") {
    const trimmed = candidate.trim();
    if (!trimmed) return {};
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      return parsed && typeof parsed === "object" && !Array.isArray(parsed)
        ? (parsed as Record<string, unknown>)
        : {};
    } catch {
      return {};
    }
  }
  if (typeof candidate === "object" && !Array.isArray(candidate)) {
    return candidate as Record<string, unknown>;
  }
  return {};
}

function normalizeStringArray(raw: unknown, fallbackRaw?: unknown): string[] {
  const candidate = raw !== undefined ? raw : fallbackRaw;
  if (!candidate) return [];
  let arr: unknown[] | null = null;
  if (Array.isArray(candidate)) {
    arr = candidate;
  } else if (typeof candidate === "string") {
    const trimmed = candidate.trim();
    if (!trimmed) return [];
    if (trimmed.startsWith("[")) {
      try {
        const parsed = JSON.parse(trimmed) as unknown;
        if (Array.isArray(parsed)) arr = parsed;
      } catch {
        arr = trimmed.split("\n");
      }
    } else {
      arr = trimmed.split("\n");
    }
  }
  if (!arr) return [];
  return arr
    .map((item) => (typeof item === "string" ? item.trim() : JSON.stringify(item)))
    .filter(Boolean);
}

function formatObjectForInput(obj: Record<string, unknown>): string {
  if (!obj || Object.keys(obj).length === 0) return "";
  return JSON.stringify(obj, null, 2);
}

function parseJsonObjectInput(text: string, errorMessage: string): Record<string, unknown> {
  const trimmed = text.trim();
  if (!trimmed) return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    throw new Error(errorMessage);
  }
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(errorMessage);
  }
  return parsed as Record<string, unknown>;
}

function parseLineOrJsonArrayInput(text: string): string[] {
  const trimmed = text.trim();
  if (!trimmed) return [];
  if (trimmed.startsWith("[")) {
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      if (Array.isArray(parsed)) {
        return parsed
          .map((x) => (typeof x === "string" ? x.trim() : JSON.stringify(x)))
          .filter(Boolean);
      }
    } catch {
      // Fallback to newline split
    }
  }
  return trimmed
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
}

interface DatasetSpecFormDraft {
  id: string | null;
  name: string;
  role: DatasetRole;
  status: DatasetSpecStatus;
  sourceProvenance: string;
  sampleSizeTarget: string;
  license: string;
  schemaText: string;
  splitText: string;
  leakageText: string;
  qualityRubric: string;
  biasNotes: string;
}

export interface WorkbenchDatasetPanelProps {
  projectId: string;
  epistemicMode?: EpistemicMode;
  onEpistemicReport?: (report: EpistemicValidationReport) => void;
  autoRunToken?: number;
  onConsumeAutoRun?: () => void;
}

export function WorkbenchDatasetPanel({
  projectId,
  epistemicMode = "exploration",
  onEpistemicReport,
  autoRunToken = 0,
  onConsumeAutoRun,
}: WorkbenchDatasetPanelProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();

  const [focus, setFocus] = useState("");
  const [actionError, setActionError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [lastRun, setLastRun] = useState<DatasetArchitectRunResult | null>(null);
  const [draft, setDraft] = useState<DatasetSpecFormDraft | null>(null);
  const [advancedOpen, setAdvancedOpen] = useState(false);
  const [deleteTarget, setDeleteTarget] = useState<ResearchDatasetSpec | null>(null);

  const specsQuery = useQuery({
    queryKey: ["researchDatasetSpecs", projectId],
    queryFn: async () => (await researchWorkbenchApi.datasetSpecsList(projectId)) ?? [],
  });

  const specs = useMemo(() => specsQuery.data ?? [], [specsQuery.data]);

  const runArchitectMutation = useMutation({
    mutationFn: () =>
      researchWorkbenchApi.runDatasetArchitect(
        {
          projectId,
          focus: focus.trim() || null,
          taskGoal: focus.trim() || null,
          epistemicMode,
          outLang: i18n.language,
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (res) => {
      setLastRun(res);
      const report = res.epistemicReport ?? res.outcome?.epistemicReport ?? null;
      if (report) {
        onEpistemicReport?.(report);
      }
      setNotice(
        t("researchDataset.architectDoneNotice", {
          count: res.specs?.length ?? specs.length,
        }),
      );
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["researchDatasetSpecs", projectId] }),
        qc.invalidateQueries({ queryKey: ["agentMemories"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const lastHandledTokenRef = useRef(0);
  useEffect(() => {
    if (autoRunToken === 0) {
      lastHandledTokenRef.current = 0;
      return;
    }
    if (autoRunToken !== lastHandledTokenRef.current && !runArchitectMutation.isPending) {
      lastHandledTokenRef.current = autoRunToken;
      onConsumeAutoRun?.();
      runArchitectMutation.mutate();
    }
  }, [autoRunToken, onConsumeAutoRun, runArchitectMutation]);

  const upsertMutation = useMutation({
    mutationFn: async (formDraft: DatasetSpecFormDraft) => {
      const schemaObj = parseJsonObjectInput(
        formDraft.schemaText,
        t("researchDataset.invalidJsonError"),
      );
      const splitObj = parseJsonObjectInput(
        formDraft.splitText,
        t("researchDataset.invalidJsonError"),
      );
      const leakageArr = parseLineOrJsonArrayInput(formDraft.leakageText);
      return researchWorkbenchApi.datasetSpecUpsert({
        id: formDraft.id,
        projectId,
        name: formDraft.name.trim(),
        role: formDraft.role,
        status: formDraft.status,
        sourceProvenance: formDraft.sourceProvenance.trim() || null,
        sampleSizeTarget: formDraft.sampleSizeTarget.trim() || null,
        license: formDraft.license.trim() || null,
        schema: schemaObj,
        schemaJson: JSON.stringify(schemaObj),
        splitStrategy: splitObj,
        splitStrategyJson: JSON.stringify(splitObj),
        leakageChecks: leakageArr,
        leakageChecksJson: JSON.stringify(leakageArr),
        qualityRubric: formDraft.qualityRubric.trim() || null,
        biasNotes: formDraft.biasNotes.trim() || null,
      });
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (saved) => {
      setDraft(null);
      setNotice(t("researchDataset.savedNotice", { name: saved.name }));
      await qc.invalidateQueries({ queryKey: ["researchDatasetSpecs", projectId] });
    },
    onError: (err) =>
      setActionError(err instanceof Error && !("code" in err) ? err.message : errorText(err)),
  });

  const quickStatusMutation = useMutation({
    mutationFn: ({ spec, nextStatus }: { spec: ResearchDatasetSpec; nextStatus: DatasetSpecStatus }) => {
      const schemaObj = normalizeJsonRecord(spec.schema, spec.schemaJson);
      const splitObj = normalizeJsonRecord(spec.splitStrategy, spec.splitStrategyJson);
      const leakageArr = normalizeStringArray(spec.leakageChecks, spec.leakageChecksJson);
      return researchWorkbenchApi.datasetSpecUpsert({
        id: spec.id,
        projectId,
        name: spec.name,
        role: spec.role,
        status: nextStatus,
        sourceProvenance: spec.sourceProvenance,
        sampleSizeTarget: spec.sampleSizeTarget,
        license: spec.license,
        schema: schemaObj,
        schemaJson: JSON.stringify(schemaObj),
        splitStrategy: splitObj,
        splitStrategyJson: JSON.stringify(splitObj),
        leakageChecks: leakageArr,
        leakageChecksJson: JSON.stringify(leakageArr),
        qualityRubric: spec.qualityRubric,
        biasNotes: spec.biasNotes,
      });
    },
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async (saved) => {
      setNotice(t("researchDataset.savedNotice", { name: saved.name }));
      await qc.invalidateQueries({ queryKey: ["researchDatasetSpecs", projectId] });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => researchWorkbenchApi.datasetSpecDelete(projectId, id),
    onMutate: () => {
      setActionError(null);
      setNotice(null);
    },
    onSuccess: async () => {
      setDeleteTarget(null);
      setNotice(t("researchDataset.deletedNotice"));
      await qc.invalidateQueries({ queryKey: ["researchDatasetSpecs", projectId] });
    },
    onError: (err) => {
      setDeleteTarget(null);
      setActionError(errorText(err));
    },
  });

  const openCreateDraft = () => {
    setActionError(null);
    setNotice(null);
    setAdvancedOpen(false);
    setDraft({
      id: null,
      name: "",
      role: "primary",
      status: "draft",
      sourceProvenance: "",
      sampleSizeTarget: "",
      license: "",
      schemaText: "",
      splitText: "",
      leakageText: "",
      qualityRubric: "",
      biasNotes: "",
    });
  };

  const openEditDraft = (spec: ResearchDatasetSpec) => {
    setActionError(null);
    setNotice(null);
    setAdvancedOpen(
      Boolean(spec.qualityRubric || spec.biasNotes || spec.sampleSizeTarget || spec.license),
    );
    setDraft({
      id: spec.id,
      name: spec.name,
      role: spec.role,
      status: spec.status,
      sourceProvenance: spec.sourceProvenance ?? "",
      sampleSizeTarget: spec.sampleSizeTarget ?? "",
      license: spec.license ?? "",
      schemaText: formatObjectForInput(normalizeJsonRecord(spec.schema, spec.schemaJson)),
      splitText: formatObjectForInput(
        normalizeJsonRecord(spec.splitStrategy, spec.splitStrategyJson),
      ),
      leakageText: normalizeStringArray(spec.leakageChecks, spec.leakageChecksJson).join("\n"),
      qualityRubric: spec.qualityRubric ?? "",
      biasNotes: spec.biasNotes ?? "",
    });
  };

  const renderRoleLabel = (role: DatasetRole) => {
    switch (role) {
      case "primary":
        return t("researchDataset.roles.primary");
      case "benchmark":
        return t("researchDataset.roles.benchmark");
      case "synthetic":
        return t("researchDataset.roles.synthetic");
      case "evaluation":
        return t("researchDataset.roles.evaluation");
    }
  };

  const renderStatusLabel = (status: DatasetSpecStatus) => {
    switch (status) {
      case "draft":
        return t("researchDataset.statuses.draft");
      case "validated":
        return t("researchDataset.statuses.validated");
      case "frozen":
        return t("researchDataset.statuses.frozen");
    }
  };

  const activeEpistemicReport =
    lastRun?.epistemicReport ?? lastRun?.outcome?.epistemicReport ?? null;

  return (
    <div className="space-y-4" data-testid="workbench-dataset-panel">
      {actionError && (
        <div
          role="alert"
          data-testid="dataset-error-banner"
          className="rounded-xl border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
        >
          {actionError}
        </div>
      )}

      {notice && (
        <div
          role="status"
          data-testid="dataset-notice-banner"
          className="flex items-center gap-2 rounded-xl border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
        >
          <CheckCircle2 className="size-3.5 shrink-0" />
          <span>{notice}</span>
        </div>
      )}

      {/* Stage 3 Specialized Agent Runner: Dataset Architect */}
      <Card data-testid="dataset-architect-card">
        <CardHeader className="pb-2">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="flex items-center gap-2 text-base">
                <Sparkles className="size-4 text-primary" />
                {t("researchDataset.architectCardTitle")}
              </CardTitle>
              <CardDescription className="mt-0.5 text-xs">
                {t("researchDataset.architectCardDesc")}
              </CardDescription>
            </div>
            {activeEpistemicReport && (
              <Badge
                data-testid="dataset-epistemic-badge"
                className={
                  activeEpistemicReport.passed
                    ? "border-emerald-500/40 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300"
                    : "border-rose-500/40 bg-rose-500/12 text-rose-700 dark:text-rose-300"
                }
              >
                {activeEpistemicReport.passed ? (
                  <ShieldCheck className="mr-1 size-3" />
                ) : (
                  <ShieldAlert className="mr-1 size-3" />
                )}
                {activeEpistemicReport.passed
                  ? t("epistemic.passedBadge")
                  : t("epistemic.blockedBadge", { errors: activeEpistemicReport.errorCount })}
              </Badge>
            )}
          </div>
        </CardHeader>
        <CardContent className="space-y-3 text-xs">
          <div className="flex flex-col gap-2 sm:flex-row">
            <Input
              data-testid="dataset-architect-focus-input"
              value={focus}
              onChange={(e) => setFocus(e.target.value)}
              placeholder={t("researchDataset.focusPlaceholder")}
              className="flex-1 text-xs"
            />
            <Button
              type="button"
              size="sm"
              data-testid="run-dataset-architect-btn"
              disabled={runArchitectMutation.isPending}
              onClick={() => runArchitectMutation.mutate()}
            >
              {runArchitectMutation.isPending ? (
                <Loader2 className="size-3.5 animate-spin" />
              ) : (
                <Sparkles className="size-3.5" />
              )}
              {runArchitectMutation.isPending
                ? t("researchDataset.runningArchitect")
                : t("researchDataset.runArchitectBtn")}
            </Button>
          </div>

          {lastRun?.outcome?.finalText && (
            <div
              data-testid="dataset-architect-report"
              className="ks-glass-surface space-y-1.5 rounded-xl border border-[var(--ks-glass-border)] p-3.5"
            >
              <div className="text-xs font-semibold text-foreground">
                {t("researchDataset.architectSummaryTitle")}
              </div>
              <DocRenderer
                content={
                  activeEpistemicReport?.sanitizedText?.trim() || lastRun.outcome.finalText
                }
                autoResolveCitations={false}
              />
            </div>
          )}
        </CardContent>
      </Card>

      {/* Dataset Specifications Ledger */}
      <Card data-testid="dataset-specs-ledger">
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3 pb-3">
          <div>
            <CardTitle className="flex items-center gap-2 text-base">
              <Database className="size-4 text-primary" />
              {t("researchDataset.title")}
            </CardTitle>
            <CardDescription className="mt-0.5 text-xs">
              {t("researchDataset.desc")}
            </CardDescription>
          </div>
          <Button
            type="button"
            size="sm"
            data-testid="dataset-new-spec-btn"
            onClick={openCreateDraft}
          >
            <Plus className="size-3.5" />
            {t("researchDataset.newSpecBtn")}
          </Button>
        </CardHeader>

        <CardContent className="space-y-4 text-xs">
          {/* Create / Edit Form */}
          {draft && (
            <div
              data-testid="dataset-spec-form"
              className="ks-glass-surface space-y-3 rounded-2xl border border-[var(--ks-glass-border)] p-4"
            >
              <div className="flex items-center justify-between">
                <span className="text-sm font-semibold text-foreground">
                  {draft.id ? t("researchDataset.formEditTitle") : t("researchDataset.formCreateTitle")}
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

              <div className="grid gap-3 md:grid-cols-3">
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchDataset.nameLabel")}</Label>
                  <Input
                    data-testid="dataset-name-input"
                    value={draft.name}
                    onChange={(e) =>
                      setDraft((prev) => (prev ? { ...prev, name: e.target.value } : prev))
                    }
                    placeholder={t("researchDataset.namePlaceholder")}
                    className="h-8 text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchDataset.roleLabel")}</Label>
                  <Select
                    data-testid="dataset-role-select"
                    value={draft.role}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev ? { ...prev, role: e.target.value as DatasetRole } : prev,
                      )
                    }
                    className="h-8 text-xs"
                  >
                    {DATASET_ROLES.map((r) => (
                      <option key={r} value={r}>
                        {renderRoleLabel(r)}
                      </option>
                    ))}
                  </Select>
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchDataset.statusLabel")}</Label>
                  <Select
                    data-testid="dataset-status-select"
                    value={draft.status}
                    onChange={(e) =>
                      setDraft((prev) =>
                        prev ? { ...prev, status: e.target.value as DatasetSpecStatus } : prev,
                      )
                    }
                    className="h-8 text-xs"
                  >
                    {DATASET_STATUSES.map((st) => (
                      <option key={st} value={st}>
                        {renderStatusLabel(st)}
                      </option>
                    ))}
                  </Select>
                </div>
              </div>

              <div className="space-y-1">
                <Label className="text-xs">{t("researchDataset.provenanceLabel")}</Label>
                <Input
                  data-testid="dataset-provenance-input"
                  value={draft.sourceProvenance}
                  onChange={(e) =>
                    setDraft((prev) =>
                      prev ? { ...prev, sourceProvenance: e.target.value } : prev,
                    )
                  }
                  placeholder={t("researchDataset.provenancePlaceholder")}
                  className="h-8 text-xs"
                />
              </div>

              <div className="grid gap-3 md:grid-cols-2">
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchDataset.schemaLabel")}</Label>
                  <Textarea
                    rows={3}
                    data-testid="dataset-schema-input"
                    value={draft.schemaText}
                    onChange={(e) =>
                      setDraft((prev) => (prev ? { ...prev, schemaText: e.target.value } : prev))
                    }
                    placeholder={t("researchDataset.schemaPlaceholder")}
                    className="font-mono text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">{t("researchDataset.splitLabel")}</Label>
                  <Textarea
                    rows={3}
                    data-testid="dataset-split-input"
                    value={draft.splitText}
                    onChange={(e) =>
                      setDraft((prev) => (prev ? { ...prev, splitText: e.target.value } : prev))
                    }
                    placeholder={t("researchDataset.splitPlaceholder")}
                    className="font-mono text-xs"
                  />
                </div>
              </div>

              <div className="space-y-1">
                <Label className="text-xs">{t("researchDataset.leakageLabel")}</Label>
                <Textarea
                  rows={2}
                  data-testid="dataset-leakage-input"
                  value={draft.leakageText}
                  onChange={(e) =>
                    setDraft((prev) => (prev ? { ...prev, leakageText: e.target.value } : prev))
                  }
                  placeholder={t("researchDataset.leakagePlaceholder")}
                  className="text-xs"
                />
              </div>

              {/* Progressive disclosure for Governance, Bias, Rubric & Licensing */}
              <details
                open={advancedOpen}
                className="ks-glass-surface rounded-xl border border-[var(--ks-glass-border)] p-3"
              >
                <summary
                  data-testid="dataset-advanced-toggle"
                  onClick={(e) => {
                    e.preventDefault();
                    setAdvancedOpen((prev) => !prev);
                  }}
                  className="flex cursor-pointer list-none items-center justify-between font-medium text-foreground"
                >
                  <span>{t("common.advancedOptions")}</span>
                  <ChevronDown className="size-3.5 text-muted-foreground" />
                </summary>
                <div className="mt-3 space-y-3">
                  <div className="grid gap-3 md:grid-cols-2">
                    <div className="space-y-1">
                      <Label className="text-xs">{t("researchDataset.sampleSizeLabel")}</Label>
                      <Input
                        data-testid="dataset-sample-size-input"
                        value={draft.sampleSizeTarget}
                        onChange={(e) =>
                          setDraft((prev) =>
                            prev ? { ...prev, sampleSizeTarget: e.target.value } : prev,
                          )
                        }
                        placeholder={t("researchDataset.sampleSizePlaceholder")}
                        className="h-8 text-xs"
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">{t("researchDataset.licenseLabel")}</Label>
                      <Input
                        data-testid="dataset-license-input"
                        value={draft.license}
                        onChange={(e) =>
                          setDraft((prev) =>
                            prev ? { ...prev, license: e.target.value } : prev,
                          )
                        }
                        placeholder={t("researchDataset.licensePlaceholder")}
                        className="h-8 text-xs"
                      />
                    </div>
                  </div>
                  <div className="grid gap-3 md:grid-cols-2">
                    <div className="space-y-1">
                      <Label className="text-xs">{t("researchDataset.qualityRubricLabel")}</Label>
                      <Textarea
                        rows={2}
                        data-testid="dataset-rubric-input"
                        value={draft.qualityRubric}
                        onChange={(e) =>
                          setDraft((prev) =>
                            prev ? { ...prev, qualityRubric: e.target.value } : prev,
                          )
                        }
                        placeholder={t("researchDataset.qualityRubricPlaceholder")}
                        className="text-xs"
                      />
                    </div>
                    <div className="space-y-1">
                      <Label className="text-xs">{t("researchDataset.biasNotesLabel")}</Label>
                      <Textarea
                        rows={2}
                        data-testid="dataset-bias-input"
                        value={draft.biasNotes}
                        onChange={(e) =>
                          setDraft((prev) =>
                            prev ? { ...prev, biasNotes: e.target.value } : prev,
                          )
                        }
                        placeholder={t("researchDataset.biasNotesPlaceholder")}
                        className="text-xs"
                      />
                    </div>
                  </div>
                </div>
              </details>

              <div className="flex justify-end gap-2">
                <Button
                  type="button"
                  size="sm"
                  data-testid="dataset-save-btn"
                  disabled={!draft.name.trim() || upsertMutation.isPending}
                  onClick={() => upsertMutation.mutate(draft)}
                >
                  {upsertMutation.isPending ? (
                    <Loader2 className="size-3.5 animate-spin" />
                  ) : (
                    <Save className="size-3.5" />
                  )}
                  {t("common.save")}
                </Button>
              </div>
            </div>
          )}

          {/* Dataset Spec Cards */}
          {specs.length === 0 ? (
            <EmptyState
              icon={Database}
              title={t("researchDataset.emptyTitle")}
              description={t("researchDataset.emptyDesc")}
            />
          ) : (
            <div className="space-y-3" data-testid="dataset-specs-list">
              {specs.map((spec) => {
                const isFrozen = spec.status === "frozen";
                const schemaObj = normalizeJsonRecord(spec.schema, spec.schemaJson);
                const splitObj = normalizeJsonRecord(spec.splitStrategy, spec.splitStrategyJson);
                const leakageChecks = normalizeStringArray(
                  spec.leakageChecks,
                  spec.leakageChecksJson,
                );

                return (
                  <div
                    key={spec.id}
                    data-testid={`dataset-spec-card-${spec.id}`}
                    className="ks-glass-surface space-y-2.5 rounded-2xl border border-[var(--ks-glass-border)] p-4"
                  >
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <div className="min-w-0 flex-1 space-y-1">
                        <div className="flex flex-wrap items-center gap-2">
                          <span className="text-sm font-semibold text-foreground">{spec.name}</span>
                          <Badge className={cn("text-[10px]", roleBadgeClass(spec.role))}>
                            {renderRoleLabel(spec.role)}
                          </Badge>
                          <Badge
                            data-testid={`dataset-status-badge-${spec.id}`}
                            className={cn("text-[10px]", statusBadgeClass(spec.status))}
                          >
                            {isFrozen && <Lock className="mr-1 size-2.5" />}
                            {renderStatusLabel(spec.status)}
                          </Badge>
                          {spec.sampleSizeTarget && (
                            <Badge className="bg-muted/70 text-[10px] text-muted-foreground">
                              {spec.sampleSizeTarget}
                            </Badge>
                          )}
                          {spec.license && (
                            <Badge className="bg-muted/70 text-[10px] text-muted-foreground">
                              {spec.license}
                            </Badge>
                          )}
                        </div>
                        {spec.sourceProvenance && (
                          <p className="text-muted-foreground">{spec.sourceProvenance}</p>
                        )}
                      </div>

                      <div className="flex flex-wrap items-center gap-1.5">
                        {isFrozen ? (
                          <Button
                            type="button"
                            variant="outline"
                            size="sm"
                            data-testid={`dataset-unfreeze-btn-${spec.id}`}
                            disabled={quickStatusMutation.isPending}
                            onClick={() =>
                              quickStatusMutation.mutate({ spec, nextStatus: "validated" })
                            }
                          >
                            <Unlock className="size-3.5" />
                            {t("researchDataset.unfreezeBtn")}
                          </Button>
                        ) : (
                          <>
                            <Button
                              type="button"
                              variant="outline"
                              size="sm"
                              data-testid={`dataset-freeze-btn-${spec.id}`}
                              disabled={quickStatusMutation.isPending}
                              onClick={() =>
                                quickStatusMutation.mutate({ spec, nextStatus: "frozen" })
                              }
                            >
                              <Lock className="size-3.5" />
                              {t("researchDataset.freezeBtn")}
                            </Button>
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon"
                              aria-label={t("common.edit")}
                              data-testid={`dataset-edit-btn-${spec.id}`}
                              onClick={() => openEditDraft(spec)}
                            >
                              <Edit3 className="size-3.5" />
                            </Button>
                            <Button
                              type="button"
                              variant="ghost"
                              size="icon"
                              aria-label={t("common.delete")}
                              data-testid={`dataset-delete-btn-${spec.id}`}
                              onClick={() => setDeleteTarget(spec)}
                            >
                              <Trash2 className="size-3.5 text-destructive" />
                            </Button>
                          </>
                        )}
                      </div>
                    </div>

                    {isFrozen && (
                      <div
                        data-testid={`dataset-frozen-guard-${spec.id}`}
                        className="flex items-center gap-2 rounded-xl border border-violet-500/35 bg-violet-500/10 px-3 py-2 text-[11px] text-violet-800 dark:text-violet-200"
                      >
                        <Lock className="size-3.5 shrink-0" />
                        <span>{t("researchDataset.frozenGuardHint")}</span>
                      </div>
                    )}

                    {leakageChecks.length > 0 && (
                      <div className="flex flex-wrap gap-1.5">
                        {leakageChecks.map((chk, idx) => (
                          <Badge
                            key={idx}
                            className="border-emerald-500/35 bg-emerald-500/10 text-[10px] text-emerald-700 dark:text-emerald-300"
                          >
                            <ShieldCheck className="mr-1 size-2.5" />
                            {chk}
                          </Badge>
                        ))}
                      </div>
                    )}

                    {(Object.keys(schemaObj).length > 0 ||
                      Object.keys(splitObj).length > 0 ||
                      spec.qualityRubric ||
                      spec.biasNotes) && (
                      <details className="rounded-xl border border-border/60 px-3 py-2">
                        <summary
                          data-testid={`dataset-details-toggle-${spec.id}`}
                          className="flex cursor-pointer list-none items-center justify-between text-[11px] font-medium text-muted-foreground hover:text-foreground"
                        >
                          <span>
                            {t("researchDataset.schemaLabel")} / {t("researchDataset.splitLabel")}
                          </span>
                          <ChevronDown className="size-3.5" />
                        </summary>
                        <div className="mt-2.5 grid gap-2.5 md:grid-cols-2">
                          {Object.keys(schemaObj).length > 0 && (
                            <pre className="ks-glass-field overflow-x-auto rounded-lg border border-border/60 p-2 font-mono text-[11px]">
                              {JSON.stringify(schemaObj, null, 2)}
                            </pre>
                          )}
                          {Object.keys(splitObj).length > 0 && (
                            <pre className="ks-glass-field overflow-x-auto rounded-lg border border-border/60 p-2 font-mono text-[11px]">
                              {JSON.stringify(splitObj, null, 2)}
                            </pre>
                          )}
                          {spec.qualityRubric && (
                            <div className="space-y-0.5">
                              <div className="font-semibold text-foreground">
                                {t("researchDataset.qualityRubricLabel")}
                              </div>
                              <p className="text-muted-foreground">{spec.qualityRubric}</p>
                            </div>
                          )}
                          {spec.biasNotes && (
                            <div className="space-y-0.5">
                              <div className="font-semibold text-foreground">
                                {t("researchDataset.biasNotesLabel")}
                              </div>
                              <p className="text-muted-foreground">{spec.biasNotes}</p>
                            </div>
                          )}
                        </div>
                      </details>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </CardContent>
      </Card>

      <ConfirmModal
        isOpen={Boolean(deleteTarget)}
        title={t("researchDataset.deleteConfirmTitle")}
        description={t("researchDataset.deleteConfirmDesc", {
          name: deleteTarget?.name ?? "",
        })}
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
