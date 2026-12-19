import { useEffect, useMemo, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import {
  Check,
  Copy,
  Database,
  Edit3,
  FileSpreadsheet,
  FileUp,
  FlaskConical,
  Hash,
  Loader2,
  Plus,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import {
  WorkbenchDeepLinkScope,
  WorkbenchNoticeBanner,
  useWorkbenchDeepLink,
} from "@/features/research/workbenchShared";
import { useErrorText } from "@/lib/errors";
import { invalidateResearchResultsMutation } from "@/lib/researchCacheSync";
import {
  researchWorkbenchApi,
  type ResultFact,
  type ResultFactImportReport,
  type ResultFactStatus,
} from "@/lib/researchWorkbenchIpc";
import { cn } from "@/lib/utils";

const FACT_STATUSES: readonly ResultFactStatus[] = ["observed", "null", "pending"] as const;

function factStatusClass(status: ResultFactStatus): string {
  switch (status) {
    case "observed":
      return "border-emerald-500/40 bg-emerald-500/15 text-emerald-700 dark:text-emerald-300";
    case "pending":
      return "border-amber-500/40 bg-amber-500/15 text-amber-700 dark:text-amber-300";
    case "null":
      return "bg-muted text-muted-foreground";
  }
}

export interface WorkbenchResultsPanelProps {
  projectId: string;
}

export function WorkbenchResultsPanel(props: WorkbenchResultsPanelProps) {
  return (
    <WorkbenchDeepLinkScope>
      <WorkbenchResultsPanelInner {...props} />
    </WorkbenchDeepLinkScope>
  );
}

function WorkbenchResultsPanelInner({ projectId }: WorkbenchResultsPanelProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const { searchParams, navigateToProjectTarget, clearFocusParams } = useWorkbenchDeepLink();
  const focusedFactCode = searchParams.get("fact")?.trim().toUpperCase() || null;
  const rowRefs = useRef<Map<string, HTMLTableRowElement>>(new Map());
  const lastRevealedFactRef = useRef<string | null>(null);

  const [actionError, setActionError] = useState<string | null>(null);
  const [lastImportReport, setLastImportReport] = useState<ResultFactImportReport | null>(null);
  const [statusFilter, setStatusFilter] = useState<ResultFactStatus | "all">("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [copiedCode, setCopiedCode] = useState<string | null>(null);

  // Paste CSV/TSV/JSON modal state
  const [pasteModalOpen, setPasteModalOpen] = useState(false);
  const [pasteFormat, setPasteFormat] = useState<"auto" | "csv" | "tsv" | "json">("auto");
  const [pasteSourceName, setPasteSourceName] = useState("");
  const [pasteText, setPasteText] = useState("");

  // Manual Add/Edit fact state
  const [editingFact, setEditingFact] = useState<{
    id?: string | null;
    factCode: string;
    metric: string;
    value: string;
    uncertainty: string;
    unit: string;
    condition: string;
    sourceFile: string | null;
    locator: string | null;
    sha256: string | null;
    status: ResultFactStatus;
  } | null>(null);

  const factsQuery = useQuery({
    queryKey: ["researchResultFacts", projectId],
    queryFn: async () => (await researchWorkbenchApi.resultFactsList(projectId)) ?? [],
  });

  const facts = useMemo(() => factsQuery.data ?? [], [factsQuery.data]);

  const counts = useMemo(() => {
    const out: Record<ResultFactStatus, number> = { observed: 0, null: 0, pending: 0 };
    for (const f of facts) {
      out[f.status] = (out[f.status] ?? 0) + 1;
    }
    return out;
  }, [facts]);

  const filteredFacts = useMemo(() => {
    const kw = searchQuery.trim().toLowerCase();
    return facts.filter((f) => {
      if (statusFilter !== "all" && f.status !== statusFilter) return false;
      if (!kw) return true;
      return (
        f.factCode.toLowerCase().includes(kw) ||
        f.metric.toLowerCase().includes(kw) ||
        f.value.toLowerCase().includes(kw) ||
        (f.condition ?? "").toLowerCase().includes(kw) ||
        (f.sourceFile ?? "").toLowerCase().includes(kw)
      );
    });
  }, [facts, searchQuery, statusFilter]);

  useEffect(() => {
    if (!focusedFactCode) {
      lastRevealedFactRef.current = null;
      return;
    }
    if (facts.length === 0) return;
    const targetFact = facts.find((f) => f.factCode.toUpperCase() === focusedFactCode);
    if (!targetFact) return;
    if (lastRevealedFactRef.current !== focusedFactCode) {
      lastRevealedFactRef.current = focusedFactCode;
      if (statusFilter !== "all" && targetFact.status !== statusFilter) {
        setStatusFilter("all");
      }
      if (
        searchQuery.trim() &&
        !targetFact.factCode.toLowerCase().includes(searchQuery.trim().toLowerCase())
      ) {
        setSearchQuery("");
      }
    }
    const rowEl = rowRefs.current.get(focusedFactCode);
    if (rowEl && typeof rowEl.scrollIntoView === "function") {
      rowEl.scrollIntoView({ block: "nearest" });
    }
  }, [facts, focusedFactCode, searchQuery, statusFilter]);

  const importFileMutation = useMutation({
    mutationFn: async () => {
      const selected = await openDialog({
        multiple: false,
        filters: [{ name: "CSV / TSV / JSON", extensions: ["csv", "tsv", "json"] }],
      });
      if (!selected || Array.isArray(selected)) return null;
      return researchWorkbenchApi.resultFactsImportFile(projectId, selected);
    },
    onMutate: () => setActionError(null),
    onSuccess: async (report) => {
      if (!report) return;
      setLastImportReport(report);
      await invalidateResearchResultsMutation(qc, projectId);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const importTextMutation = useMutation({
    mutationFn: () =>
      researchWorkbenchApi.resultFactsImportText(
        projectId,
        pasteFormat,
        pasteText,
        pasteSourceName.trim() || null,
      ),
    onMutate: () => setActionError(null),
    onSuccess: async (report) => {
      setLastImportReport(report);
      setPasteModalOpen(false);
      setPasteText("");
      setPasteSourceName("");
      await invalidateResearchResultsMutation(qc, projectId);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const upsertFactMutation = useMutation({
    mutationFn: (draft: NonNullable<typeof editingFact>) =>
      researchWorkbenchApi.resultFactsUpsert({
        id: draft.id ?? null,
        projectId,
        factCode: draft.factCode.trim() || null,
        metric: draft.metric.trim(),
        value: draft.value.trim(),
        uncertainty: draft.uncertainty.trim() || null,
        unit: draft.unit.trim() || null,
        condition: draft.condition.trim() || null,
        sourceFile: draft.sourceFile,
        locator: draft.locator,
        sha256: draft.sha256,
        status: draft.status,
      }),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setEditingFact(null);
      await invalidateResearchResultsMutation(qc, projectId);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const handleCopyFactToken = async (factCode: string) => {
    const token = `{{fact:${factCode}}}`;
    try {
      await navigator.clipboard?.writeText(token);
    } catch {
      // Clipboard API may be unavailable in headless test environments
    }
    setCopiedCode(factCode);
    setTimeout(() => {
      setCopiedCode((prev) => (prev === factCode ? null : prev));
    }, 1500);
  };

  const openEditFact = (f?: ResultFact) => {
    setEditingFact({
      id: f?.id ?? null,
      factCode: f?.factCode ?? "",
      metric: f?.metric ?? "",
      value: f?.value ?? "",
      uncertainty: f?.uncertainty ?? "",
      unit: f?.unit ?? "",
      condition: f?.condition ?? "",
      sourceFile: f?.sourceFile ?? null,
      locator: f?.locator ?? null,
      sha256: f?.sha256 ?? null,
      status: f?.status ?? "observed",
    });
  };

  return (
    <div className="space-y-4" data-testid="workbench-results-panel">
      <WorkbenchNoticeBanner error={actionError} errorTestId="results-error-banner" />

      {focusedFactCode && (
        <div
          role="status"
          data-testid="results-focused-fact-banner"
          className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-primary/40 bg-primary/10 px-3 py-2 text-xs text-primary"
        >
          <span className="flex items-center gap-1.5 font-medium">
            <Hash className="size-3.5 shrink-0" />
            {t("researchFlow.handoffs.focusedFactBanner", { code: focusedFactCode })}
          </span>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            data-testid="results-clear-fact-focus-btn"
            className="h-6 px-2 text-xs"
            onClick={() => clearFocusParams(["fact"])}
          >
            <X className="size-3" />
            {t("researchFlow.handoffs.clearFocus")}
          </Button>
        </div>
      )}

      {lastImportReport && (
        <div
          role="status"
          data-testid="results-import-report"
          className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-800 dark:text-emerald-200"
        >
          <div className="flex flex-wrap items-center gap-2">
            <FileSpreadsheet className="size-4 shrink-0" />
            <span>
              {t("researchWorkbench.results.importSuccess", {
                count: lastImportReport.importedCount,
                source: lastImportReport.sourceFile,
              })}
            </span>
            <Badge
              data-testid="import-report-sha256"
              title={lastImportReport.sha256}
              className="ks-glass-surface border-emerald-500/40 font-mono text-[10px]"
            >
              <Hash className="mr-0.5 size-3" />
              SHA-256: {lastImportReport.sha256.slice(0, 12)}
            </Badge>
          </div>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            className="h-6 px-1.5"
            onClick={() => setLastImportReport(null)}
          >
            <X className="size-3.5" />
          </Button>
        </div>
      )}

      <Card>
        <CardHeader className="space-y-3 pb-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div>
              <CardTitle className="flex items-center gap-2 text-base">
                <Database className="size-4 text-primary" />
                {t("researchWorkbench.results.title")}
              </CardTitle>
              <CardDescription className="text-xs">
                {t("researchWorkbench.results.desc")}
              </CardDescription>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-testid="import-facts-file-btn"
                disabled={importFileMutation.isPending}
                onClick={() => importFileMutation.mutate()}
              >
                {importFileMutation.isPending ? (
                  <Loader2 className="size-3.5 animate-spin" />
                ) : (
                  <FileUp className="size-3.5" />
                )}
                {t("researchWorkbench.results.importFileBtn")}
              </Button>
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-testid="import-facts-paste-btn"
                onClick={() => setPasteModalOpen((v) => !v)}
              >
                <FileSpreadsheet className="size-3.5" />
                {t("researchWorkbench.results.pasteImportBtn")}
              </Button>
              <Button
                type="button"
                size="sm"
                data-testid="add-fact-btn"
                onClick={() => openEditFact()}
              >
                <Plus className="size-3.5" />
                {t("researchWorkbench.results.addFactBtn")}
              </Button>
            </div>
          </div>

          {/* Paste CSV/TSV/JSON Drawer */}
          {pasteModalOpen && (
            <div
              data-testid="import-text-modal"
              className="ks-glass-surface space-y-3 rounded-xl border border-[var(--ks-glass-border)] p-3.5 text-xs"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <span className="font-semibold">
                  {t("researchWorkbench.results.pasteModalTitle")}
                </span>
                <div className="flex items-center gap-2">
                  <Select
                    data-testid="import-format-select"
                    value={pasteFormat}
                    onChange={(e) =>
                      setPasteFormat(e.target.value as "auto" | "csv" | "tsv" | "json")
                    }
                    className="h-7 w-28 text-xs"
                  >
                    <option value="auto">Auto</option>
                    <option value="csv">CSV</option>
                    <option value="tsv">TSV</option>
                    <option value="json">JSON</option>
                  </Select>
                  <Input
                    data-testid="import-source-name-input"
                    value={pasteSourceName}
                    onChange={(e) => setPasteSourceName(e.target.value)}
                    placeholder={t("researchWorkbench.results.sourceFilePlaceholder")}
                    className="h-7 w-48 text-xs"
                  />
                </div>
              </div>
              <Textarea
                data-testid="import-text-area"
                rows={5}
                value={pasteText}
                onChange={(e) => setPasteText(e.target.value)}
                placeholder={t("researchWorkbench.results.pastePlaceholder")}
                className="font-mono text-xs"
              />
              <div className="flex justify-end gap-2">
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  onClick={() => setPasteModalOpen(false)}
                >
                  {t("common.cancel")}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  data-testid="import-text-submit-btn"
                  disabled={!pasteText.trim() || importTextMutation.isPending}
                  onClick={() => importTextMutation.mutate()}
                >
                  {importTextMutation.isPending && (
                    <Loader2 className="size-3.5 animate-spin" />
                  )}
                  {t("researchWorkbench.results.importSubmitBtn")}
                </Button>
              </div>
            </div>
          )}

          {/* Manual Add/Edit Form */}
          {editingFact && (
            <div
              data-testid="fact-editor-form"
              className="space-y-3 rounded-lg border border-border bg-muted/20 p-3.5 text-xs"
            >
              <div className="grid gap-2 sm:grid-cols-3 md:grid-cols-6">
                <div className="space-y-1">
                  <Label className="text-[11px]">{t("researchWorkbench.results.colCode")}</Label>
                  <Input
                    data-testid="fact-code-input"
                    value={editingFact.factCode}
                    readOnly={Boolean(editingFact.id)}
                    aria-readonly={Boolean(editingFact.id) || undefined}
                    onChange={(e) => {
                      if (editingFact.id) return;
                      setEditingFact((p) => (p ? { ...p, factCode: e.target.value } : null));
                    }}
                    placeholder="N001 (auto)"
                    className={cn(
                      "h-8 text-xs",
                      editingFact.id && "cursor-not-allowed bg-muted/50 font-mono text-muted-foreground",
                    )}
                  />
                </div>
                <div className="space-y-1 sm:col-span-2">
                  <Label className="text-[11px]">{t("researchWorkbench.results.colMetric")}</Label>
                  <Input
                    data-testid="fact-metric-input"
                    value={editingFact.metric}
                    onChange={(e) =>
                      setEditingFact((p) => (p ? { ...p, metric: e.target.value } : null))
                    }
                    placeholder="Top-1 Accuracy"
                    className="h-8 text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-[11px]">{t("researchWorkbench.results.colValue")}</Label>
                  <Input
                    data-testid="fact-value-input"
                    value={editingFact.value}
                    onChange={(e) =>
                      setEditingFact((p) => (p ? { ...p, value: e.target.value } : null))
                    }
                    placeholder="94.2"
                    className="h-8 text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-[11px]">
                    {t("researchWorkbench.results.uncertaintyLabel")}
                  </Label>
                  <Input
                    value={editingFact.uncertainty}
                    onChange={(e) =>
                      setEditingFact((p) => (p ? { ...p, uncertainty: e.target.value } : null))
                    }
                    placeholder="±0.3"
                    className="h-8 text-xs"
                  />
                </div>
                <div className="space-y-1">
                  <Label className="text-[11px]">{t("researchWorkbench.results.unitLabel")}</Label>
                  <Input
                    value={editingFact.unit}
                    onChange={(e) =>
                      setEditingFact((p) => (p ? { ...p, unit: e.target.value } : null))
                    }
                    placeholder="%"
                    className="h-8 text-xs"
                  />
                </div>
              </div>
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2">
                  <Input
                    value={editingFact.condition}
                    onChange={(e) =>
                      setEditingFact((p) => (p ? { ...p, condition: e.target.value } : null))
                    }
                    placeholder={t("researchWorkbench.results.colCondition")}
                    className="h-8 w-64 text-xs"
                  />
                  <Select
                    data-testid="fact-status-select"
                    value={editingFact.status}
                    onChange={(e) =>
                      setEditingFact((p) =>
                        p ? { ...p, status: e.target.value as ResultFactStatus } : null,
                      )
                    }
                    className="h-8 w-32 text-xs"
                  >
                    {FACT_STATUSES.map((st) => (
                      <option key={st} value={st}>
                        {t(`researchWorkbench.results.statuses.${st}`)}
                      </option>
                    ))}
                  </Select>
                </div>
                <div className="flex gap-2">
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    onClick={() => setEditingFact(null)}
                  >
                    {t("common.cancel")}
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    data-testid="fact-save-btn"
                    disabled={
                      !editingFact.metric.trim() ||
                      !editingFact.value.trim() ||
                      upsertFactMutation.isPending
                    }
                    onClick={() => upsertFactMutation.mutate(editingFact)}
                  >
                    {t("common.save")}
                  </Button>
                </div>
              </div>
            </div>
          )}

          {/* Filter & Search Bar */}
          <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
            <div className="flex flex-wrap items-center gap-1.5">
              <button
                type="button"
                data-testid="facts-filter-all"
                onClick={() => setStatusFilter("all")}
                className={cn(
                  "rounded-full border px-2.5 py-0.5 font-medium transition-colors",
                  statusFilter === "all"
                    ? "border-primary bg-primary/10 text-primary"
                    : "border-border text-muted-foreground hover:text-foreground",
                )}
              >
                {t("researchWorkbench.results.filterAll")} ({facts.length})
              </button>
              {FACT_STATUSES.map((st) => (
                <button
                  key={st}
                  type="button"
                  data-testid={`facts-filter-${st}`}
                  onClick={() => setStatusFilter(st)}
                  className={cn(
                    "rounded-full border px-2.5 py-0.5 font-medium transition-colors",
                    statusFilter === st
                      ? "border-primary bg-primary/10 text-primary"
                      : "border-border text-muted-foreground hover:text-foreground",
                  )}
                >
                  {t(`researchWorkbench.results.statuses.${st}`)} ({counts[st]})
                </button>
              ))}
            </div>
            <Input
              data-testid="facts-search-input"
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={t("researchWorkbench.results.searchPlaceholder")}
              className="h-8 w-56 text-xs"
            />
          </div>
        </CardHeader>
        <CardContent>
          {filteredFacts.length === 0 ? (
            <p className="py-6 text-center text-xs text-muted-foreground">
              {t("researchWorkbench.results.empty")}
            </p>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left text-xs" data-testid="result-facts-table">
                <thead>
                  <tr className="border-b border-border text-muted-foreground">
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.results.colCode")}
                    </th>
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.results.colMetric")}
                    </th>
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.results.colValue")}
                    </th>
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.results.colCondition")}
                    </th>
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.results.colStatus")}
                    </th>
                    <th className="py-2 pr-3 font-medium">
                      {t("researchWorkbench.results.colProvenance")}
                    </th>
                    <th className="py-2 text-right font-medium">
                      {t("researchWorkbench.results.colActions")}
                    </th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-border/60">
                  {filteredFacts.map((fact) => {
                    const isCopied = copiedCode === fact.factCode;
                    const isFocused = focusedFactCode === fact.factCode.toUpperCase();
                    return (
                      <tr
                        key={fact.id}
                        ref={(el) => {
                          const key = fact.factCode.toUpperCase();
                          if (el) {
                            rowRefs.current.set(key, el);
                          } else {
                            rowRefs.current.delete(key);
                          }
                        }}
                        data-testid={`fact-row-${fact.factCode}`}
                        data-focused-fact={isFocused ? "true" : undefined}
                        className={cn(
                          "transition-colors",
                          isFocused && "bg-primary/10 ring-1 ring-inset ring-primary/50",
                        )}
                      >
                        <td className="py-2 pr-3 align-middle">
                          <button
                            type="button"
                            data-testid={`copy-fact-${fact.factCode}`}
                            onClick={() => void handleCopyFactToken(fact.factCode)}
                            title={t("researchWorkbench.results.copyTokenTitle")}
                            className="inline-flex items-center gap-1 rounded border border-primary/30 bg-primary/5 px-1.5 py-0.5 font-mono text-[11px] font-medium text-primary hover:bg-primary/15"
                          >
                            {isCopied ? (
                              <Check className="size-3 text-emerald-600" />
                            ) : (
                              <Copy className="size-3" />
                            )}
                            {`{{fact:${fact.factCode}}}`}
                          </button>
                        </td>
                        <td className="py-2 pr-3 align-middle font-medium text-foreground">
                          {fact.metric}
                        </td>
                        <td className="py-2 pr-3 align-middle font-mono text-foreground">
                          {fact.value}
                          {fact.uncertainty ? ` ${fact.uncertainty}` : ""}
                          {fact.unit ? (fact.unit === "%" ? "%" : ` ${fact.unit}`) : ""}
                        </td>
                        <td className="py-2 pr-3 align-middle text-muted-foreground">
                          {fact.condition ?? "—"}
                        </td>
                        <td className="py-2 pr-3 align-middle">
                          <Badge className={cn("text-[10px]", factStatusClass(fact.status))}>
                            {t(`researchWorkbench.results.statuses.${fact.status}`)}
                          </Badge>
                        </td>
                        <td className="py-2 pr-3 align-middle text-[11px] text-muted-foreground">
                          <div className="flex flex-wrap items-center gap-1.5">
                            {fact.sourceFile && <span>{fact.sourceFile}</span>}
                            {fact.locator && (
                              <span className="font-mono text-[10px]">({fact.locator})</span>
                            )}
                            {fact.sha256 && (
                              <Badge
                                title={fact.sha256}
                                className="bg-muted font-mono text-[10px]"
                              >
                                {fact.sha256.slice(0, 10)}
                              </Badge>
                            )}
                            {!fact.sourceFile && !fact.sha256 && <span>—</span>}
                          </div>
                        </td>
                        <td className="py-2 text-right align-middle">
                          <div className="inline-flex items-center justify-end gap-1">
                            <Button
                              type="button"
                              size="sm"
                              variant="ghost"
                              data-testid={`bind-fact-experiment-${fact.factCode}`}
                              className="h-7 px-2 text-[11px]"
                              onClick={() =>
                                navigateToProjectTarget({
                                  tab: "experiments",
                                  factCode: fact.factCode,
                                })
                              }
                            >
                              <FlaskConical className="size-3.5" />
                              {t("researchFlow.handoffs.bindInExperiments")}
                            </Button>
                            <Button
                              type="button"
                              size="sm"
                              variant="ghost"
                              data-testid={`edit-fact-${fact.factCode}`}
                              className="h-7 px-2"
                              onClick={() => openEditFact(fact)}
                            >
                              <Edit3 className="size-3.5" />
                            </Button>
                          </div>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  );
}
