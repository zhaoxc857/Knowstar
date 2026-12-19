import { useEffect, useId, useState } from "react";
import { createPortal } from "react-dom";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  CheckCircle2,
  Download,
  FolderOpen,
  Loader2,
  RefreshCw,
  RotateCcw,
  Send,
  X,
  XCircle,
} from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { SETTINGS_KEY } from "@/app/useSettings";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Input, Label } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { collectArtifactMermaidImages } from "@/lib/exportMermaid";
import {
  exportCancelDownload,
  exportDownloadTools,
  type ExportToolDownloadProgress,
  type ExportToolName,
} from "@/lib/exportToolsIpc";
import {
  api,
  isAppError,
  type AcademicVenue,
  type ArtifactSummary,
  type ExportFormat,
  type ExportResult,
  type ObsidianPushResult,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";

export interface ExportDialogTestIds {
  backdrop?: string;
  modal?: string;
  formatPrefix?: string;
  venueSelector?: string;
  venuePrefix?: string;
  toolsStatus?: string;
  recheckTools?: string;
  toolsError?: string;
  includeCitations?: string;
  outputPath?: string;
  browseBtn?: string;
  toolMissingBanner?: string;
  fontsWarning?: string;
  error?: string;
  success?: string;
  cancelBtn?: string;
  submitBtn?: string;
}

export interface ExportDialogProps {
  isOpen: boolean;
  onClose: () => void;
  title: string;
  subtitle: string;
  defaultFileNameBase: string;
  submitLabel?: string;
  disabledSubmit?: boolean;
  sessionKey?: string;
  availableFormats?: readonly ExportFormat[];
  defaultVenue?: AcademicVenue;
  showVenueForPdf?: boolean;
  obsidianContext?: {
    artifacts: ArtifactSummary[];
    projectId?: string | null;
  };
  testIds?: ExportDialogTestIds;
  onExport: (params: {
    format: ExportFormat;
    outputPath: string;
    includeCitations: boolean;
    venue?: AcademicVenue;
  }) => Promise<ExportResult>;
}

export interface ExportModalProps {
  isOpen: boolean;
  onClose: () => void;
  artifacts: ArtifactSummary[];
  availableFormats?: readonly ExportFormat[];
  projectId?: string | null;
  defaultVenue?: AcademicVenue;
}

const FORMAT_OPTIONS: readonly ExportFormat[] = [
  "markdown",
  "markdown_zip",
  "docx",
  "pdf",
  "html",
  "latex_zip",
] as const;

const ACADEMIC_VENUES: readonly AcademicVenue[] = [
  "neurips",
  "iclr",
  "acl",
  "ieee",
  "generic",
] as const;

const FORMAT_EXTENSIONS: Record<ExportFormat, string> = {
  markdown: "md",
  markdown_zip: "zip",
  docx: "docx",
  pdf: "pdf",
  html: "html",
  latex_zip: "zip",
};

function sanitizeFilename(raw: string): string {
  const withoutControl = Array.from(raw)
    .filter((ch) => ch.charCodeAt(0) >= 32)
    .join("");
  const cleaned = withoutControl
    .replace(/[<>:"/\\|?*]/g, "-")
    .replace(/\s+/g, " ")
    .trim()
    .replace(/^[.\s]+|[.\s]+$/g, "");
  if (!cleaned) return "knowstar-export";
  return cleaned.slice(0, 80);
}

function replaceKnownExtension(path: string, nextExt: string): string {
  if (!path.trim()) return path;
  if (/\.(md|zip|docx|pdf|html)$/i.test(path.trim())) {
    return path.trim().replace(/\.(md|zip|docx|pdf|html)$/i, `.${nextExt}`);
  }
  return path;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function ExportDialog({
  isOpen,
  onClose,
  sessionKey,
  ...rest
}: ExportDialogProps) {
  if (!isOpen) return null;
  const dialog = <ExportDialogInner key={sessionKey ?? "default"} onClose={onClose} {...rest} />;
  if (typeof document !== "undefined" && document.body) {
    return createPortal(dialog, document.body);
  }
  return dialog;
}

export function ExportModal({
  isOpen,
  onClose,
  artifacts,
  availableFormats,
  projectId,
  defaultVenue,
}: ExportModalProps) {
  const { t } = useTranslation();
  const baseName =
    artifacts.length === 1
      ? sanitizeFilename(artifacts[0].title)
      : sanitizeFilename(t("export.bundleDefaultName"));
  const subtitle =
    artifacts.length === 1
      ? artifacts[0].title
      : t("export.selectedCount", { count: artifacts.length });
  const isResearchContext =
    Boolean(projectId) || artifacts.some((a) => a.stage === "research");

  return (
    <ExportDialog
      isOpen={isOpen}
      onClose={onClose}
      sessionKey={`${artifacts.map((a) => a.id).join(",")}:${projectId ?? ""}:${defaultVenue ?? ""}:${(availableFormats ?? FORMAT_OPTIONS).join(",")}`}
      title={t("export.title")}
      subtitle={subtitle}
      defaultFileNameBase={baseName}
      disabledSubmit={artifacts.length === 0}
      availableFormats={availableFormats}
      defaultVenue={defaultVenue ?? (isResearchContext ? "neurips" : "generic")}
      showVenueForPdf={isResearchContext}
      obsidianContext={{ artifacts, projectId }}
      onExport={async ({ format, outputPath, includeCitations, venue }) => {
        const artifactIds = artifacts.map((a) => a.id);
        const mermaidImages =
          format === "pdf" || format === "docx"
            ? await collectArtifactMermaidImages(artifactIds)
            : undefined;
        return api.exportArtifact(
          {
            format,
            artifactIds,
            outputPath,
            includeCitations,
            ...(venue ? { venue } : {}),
            ...(projectId ? { projectId } : {}),
          },
          mermaidImages && Object.keys(mermaidImages).length > 0
            ? mermaidImages
            : undefined,
        );
      }}
    />
  );
}

function ExportDialogInner({
  onClose,
  title,
  subtitle,
  defaultFileNameBase,
  submitLabel,
  disabledSubmit = false,
  availableFormats,
  defaultVenue = "generic",
  showVenueForPdf = false,
  obsidianContext,
  testIds,
  onExport,
}: Omit<ExportDialogProps, "isOpen" | "sessionKey">) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const titleId = useId();
  const pathInputId = useId();
  const citationsInputId = useId();
  const obsidianVaultInputId = useId();
  const obsidianSubfolderInputId = useId();
  const obsidianWikilinkInputId = useId();

  const formatOptions =
    availableFormats && availableFormats.length > 0 ? availableFormats : FORMAT_OPTIONS;
  const [format, setFormat] = useState<ExportFormat>(() =>
    formatOptions.includes("markdown") ? "markdown" : formatOptions[0],
  );
  const [venue, setVenue] = useState<AcademicVenue>(defaultVenue);
  const [includeCitations, setIncludeCitations] = useState(true);
  const [outputPath, setOutputPath] = useState("");
  const [exportResult, setExportResult] = useState<ExportResult | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [obsidianVaultDraft, setObsidianVaultDraft] = useState<string | null>(null);
  const [obsidianSubfolder, setObsidianSubfolder] = useState("");
  const [useWikilinkEmbeds, setUseWikilinkEmbeds] = useState(true);
  const [obsidianResult, setObsidianResult] = useState<ObsidianPushResult | null>(null);
  const [obsidianError, setObsidianError] = useState<string | null>(null);
  const [downloadingTools, setDownloadingTools] = useState(false);
  const [toolDownloadProgress, setToolDownloadProgress] =
    useState<ExportToolDownloadProgress | null>(null);
  const [toolDownloadError, setToolDownloadError] = useState<string | null>(null);
  const [toolDownloadNotice, setToolDownloadNotice] = useState<string | null>(null);

  const canPushToObsidian = Boolean(
    obsidianContext &&
      obsidianContext.artifacts.length > 0 &&
      !obsidianContext.artifacts.some((a) => a.outputType === "interactive_html"),
  );

  const ids = {
    backdrop: testIds?.backdrop ?? "export-modal-backdrop",
    modal: testIds?.modal ?? "export-modal",
    formatPrefix: testIds?.formatPrefix ?? "export-format",
    venueSelector: testIds?.venueSelector ?? "export-venue-selector",
    venuePrefix: testIds?.venuePrefix ?? "export-venue",
    toolsStatus: testIds?.toolsStatus ?? "export-tools-status",
    recheckTools: testIds?.recheckTools ?? "export-recheck-tools",
    toolsError: testIds?.toolsError ?? "export-tools-error",
    includeCitations: testIds?.includeCitations ?? "export-include-citations",
    outputPath: testIds?.outputPath ?? "export-output-path",
    browseBtn: testIds?.browseBtn ?? "export-browse-btn",
    toolMissingBanner: testIds?.toolMissingBanner ?? "export-tool-missing-banner",
    fontsWarning: testIds?.fontsWarning ?? "export-fonts-warning",
    error: testIds?.error ?? "export-error",
    success: testIds?.success ?? "export-success",
    cancelBtn: testIds?.cancelBtn ?? "export-cancel-btn",
    submitBtn: testIds?.submitBtn ?? "export-submit-btn",
  };

  const toolsQuery = useQuery({
    queryKey: ["exportTools"],
    queryFn: api.exportCheckTools,
    staleTime: 30_000,
  });

  const settingsQuery = useQuery({
    queryKey: SETTINGS_KEY,
    queryFn: async () => (await api.settingsGet()) ?? null,
    enabled: canPushToObsidian,
    staleTime: 30_000,
  });

  const obsidianVaultPath =
    obsidianVaultDraft ?? settingsQuery.data?.obsidianVaultPath ?? "";

  const exportMutation = useMutation({
    mutationFn: (params: {
      format: ExportFormat;
      outputPath: string;
      includeCitations: boolean;
      venue?: AcademicVenue;
    }) => onExport(params),
    onMutate: () => {
      setErrorMsg(null);
      setExportResult(null);
    },
    onSuccess: (res) => setExportResult(res),
    onError: (err) => setErrorMsg(errorText(err)),
  });

  const obsidianPushMutation = useMutation({
    mutationFn: async () => {
      if (!obsidianContext) return null;
      let targetVault = obsidianVaultPath.trim();
      if (!targetVault) {
        const picked = (await open({
          directory: true,
          multiple: false,
        })) as string | string[] | null;
        const pickedDir = Array.isArray(picked)
          ? picked.find((item): item is string => typeof item === "string" && Boolean(item.trim()))
          : typeof picked === "string" && picked.trim()
            ? picked.trim()
            : null;
        if (!pickedDir) return null;
        targetVault = pickedDir;
        setObsidianVaultDraft(pickedDir);
      }
      return api.obsidianPushArtifacts({
        artifactIds: obsidianContext.artifacts.map((a) => a.id),
        vaultPath: targetVault,
        subfolder: obsidianSubfolder.trim() || null,
        includeCitations,
        useWikilinkEmbeds,
        ...(obsidianContext.projectId ? { projectId: obsidianContext.projectId } : {}),
      });
    },
    onMutate: () => {
      setObsidianError(null);
      setObsidianResult(null);
    },
    onSuccess: (res) => {
      if (res) setObsidianResult(res);
    },
    onError: (err) => setObsidianError(errorText(err)),
  });

  const anyPending =
    exportMutation.isPending || obsidianPushMutation.isPending || downloadingTools;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !anyPending) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [anyPending, onClose]);

  const handleBrowseObsidianVault = async () => {
    try {
      const picked = (await open({
        directory: true,
        multiple: false,
      })) as string | string[] | null;
      const pickedDir = Array.isArray(picked)
        ? picked.find((item): item is string => typeof item === "string" && Boolean(item.trim()))
        : typeof picked === "string" && picked.trim()
          ? picked.trim()
          : null;
      if (pickedDir) {
        setObsidianVaultDraft(pickedDir);
        setObsidianError(null);
        setObsidianResult(null);
      }
    } catch (err) {
      setObsidianError(errorText(err));
    }
  };

  const ext = FORMAT_EXTENSIONS[format];
  const baseName = sanitizeFilename(defaultFileNameBase);
  const defaultFileName = `${baseName}.${ext}`;

  const getDialogFilter = (fmt: ExportFormat) => {
    switch (fmt) {
      case "markdown":
        return { name: t("export.filters.markdown"), extensions: ["md"] };
      case "markdown_zip":
        return { name: t("export.filters.markdownZip"), extensions: ["zip"] };
      case "docx":
        return { name: t("export.filters.docx"), extensions: ["docx"] };
      case "pdf":
        return { name: t("export.filters.pdf"), extensions: ["pdf"] };
      case "html":
        return { name: t("export.filters.html"), extensions: ["html"] };
      case "latex_zip":
        return { name: t("export.filters.latexZip"), extensions: ["zip"] };
    }
  };

  const showVenueSelector =
    format === "latex_zip" || (showVenueForPdf && format === "pdf");

  const tools = toolsQuery.data;
  const toolsMissingForSelectedFormat = Boolean(
    tools &&
      ((format === "docx" && !tools.pandocAvailable) ||
        (format === "pdf" && (!tools.pandocAvailable || !tools.typstAvailable))),
  );
  const cjkFontWarning = Boolean(
    format === "pdf" &&
      tools?.pandocAvailable &&
      tools?.typstAvailable &&
      !tools.fontsAvailable,
  );
  const anyToolMissing = Boolean(
    tools && (!tools.pandocAvailable || !tools.typstAvailable),
  );
  const missingToolsForFormat: ExportToolName[] =
    format === "docx"
      ? tools && !tools.pandocAvailable
        ? ["pandoc"]
        : []
      : format === "pdf"
        ? [
            ...(tools && !tools.pandocAvailable ? (["pandoc"] as const) : []),
            ...(tools && !tools.typstAvailable ? (["typst"] as const) : []),
          ]
        : [];

  const downloadCtaLabel =
    format === "docx" ||
    (missingToolsForFormat.length === 1 && missingToolsForFormat[0] === "pandoc")
      ? t("export.toolsStatus.downloadDocxBtn")
      : missingToolsForFormat.length === 1 && missingToolsForFormat[0] === "typst"
        ? t("export.toolsStatus.downloadTypstBtn")
        : t("export.toolsStatus.downloadPdfBtn");

  const toolDownloadPercent = Math.min(
    100,
    Math.max(0, Math.round(toolDownloadProgress?.percent ?? 0)),
  );
  const activeToolLabel =
    toolDownloadProgress?.tool === "typst"
      ? "Typst"
      : toolDownloadProgress?.tool === "pandoc"
        ? "Pandoc"
        : missingToolsForFormat[0] === "typst"
          ? "Typst"
          : "Pandoc";

  const handleDownloadTools = async () => {
    if (downloadingTools || missingToolsForFormat.length === 0) return;
    setDownloadingTools(true);
    setToolDownloadError(null);
    setToolDownloadNotice(null);
    setToolDownloadProgress({
      tool: missingToolsForFormat[0],
      stage: "downloading",
      downloadedBytes: 0,
      totalBytes: null,
      percent: 0,
    });
    try {
      const updated = await exportDownloadTools(
        { tools: missingToolsForFormat, force: false },
        (ev) => {
          setToolDownloadProgress(ev);
        },
      );
      qc.setQueryData(["exportTools"], updated);
      await qc.invalidateQueries({ queryKey: ["exportTools"] });
      setToolDownloadNotice(t("export.toolsStatus.downloadSuccess"));
    } catch (err) {
      if (isAppError(err) && err.code === "cancelled") {
        setToolDownloadNotice(t("export.toolsStatus.downloadCancelled"));
      } else {
        setToolDownloadError(errorText(err));
      }
    } finally {
      setDownloadingTools(false);
      setToolDownloadProgress(null);
    }
  };

  const handleCancelDownloadTools = async () => {
    try {
      await exportCancelDownload();
    } catch {
      // Cancellation error is surfaced via exportDownloadTools rejection
    }
  };

  const handleSelectFormat = (next: ExportFormat) => {
    if (anyPending) return;
    setFormat(next);
    setOutputPath((prev) => replaceKnownExtension(prev, FORMAT_EXTENSIONS[next]));
    setErrorMsg(null);
    setExportResult(null);
    setToolDownloadError(null);
    setToolDownloadNotice(null);
  };

  const handleBrowse = async () => {
    if (anyPending) return;
    try {
      const picked = await save({
        title: t("export.saveDialogTitle"),
        defaultPath: outputPath.trim() || defaultFileName,
        filters: [getDialogFilter(format)],
      });
      if (picked) {
        setOutputPath(picked);
        setErrorMsg(null);
        setExportResult(null);
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  };

  const handleExport = async () => {
    if (disabledSubmit || anyPending) return;
    let targetPath = outputPath.trim();
    if (!targetPath) {
      try {
        const picked = await save({
          title: t("export.saveDialogTitle"),
          defaultPath: defaultFileName,
          filters: [getDialogFilter(format)],
        });
        if (!picked) return;
        targetPath = picked;
        setOutputPath(picked);
      } catch (err) {
        setErrorMsg(errorText(err));
        return;
      }
    }

    await exportMutation
      .mutateAsync({
        format,
        outputPath: targetPath,
        includeCitations,
        ...(showVenueSelector ? { venue } : {}),
      })
      .catch(() => {
        // Error state already captured by onError
      });
  };

  return (
    <div
      data-testid={ids.backdrop}
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget && !anyPending) {
          onClose();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid={ids.modal}
        className="ks-glass-dense flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border border-border"
      >
        <div className="flex items-start justify-between gap-3 border-b border-border px-5 py-4">
          <div className="min-w-0">
            <h2 id={titleId} className="text-base font-semibold">
              {title}
            </h2>
            <p className="mt-0.5 truncate text-xs text-muted-foreground">
              {subtitle}
            </p>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.close")}
            disabled={anyPending}
            onClick={onClose}
          >
            <X className="size-4" />
          </Button>
        </div>

        <div className="flex-1 space-y-5 overflow-y-auto px-5 py-4">
          <div className="space-y-2">
            <Label>{t("export.formatLabel")}</Label>
            <div className="grid gap-2 sm:grid-cols-2" role="radiogroup">
              {formatOptions.map((fmt) => {
                const selected = format === fmt;
                const badgeExt = `.${FORMAT_EXTENSIONS[fmt]}`;
                return (
                  <button
                    key={fmt}
                    type="button"
                    data-testid={`${ids.formatPrefix}-${fmt}`}
                    aria-pressed={selected}
                    disabled={anyPending}
                    onClick={() => handleSelectFormat(fmt)}
                    className={cn(
                      "flex flex-col items-start gap-1 rounded-lg border p-3 text-left transition-colors",
                      selected
                        ? "ks-glass-pill border-primary bg-primary/10"
                        : "ks-glass-surface hover:bg-accent/45",
                    )}
                  >
                    <div className="flex w-full items-center justify-between gap-2">
                      <span className="text-sm font-medium">
                        {t(`export.formats.${fmt}`)}
                      </span>
                      <Badge className="bg-muted text-[11px]">{badgeExt}</Badge>
                    </div>
                    <p className="text-xs text-muted-foreground">
                      {t(`export.formatDesc.${fmt}`)}
                    </p>
                  </button>
                );
              })}
            </div>
          </div>

          {showVenueSelector && (
            <div
              data-testid={ids.venueSelector}
              className="space-y-2 rounded-lg border border-border bg-muted/20 p-3"
            >
              <div className="space-y-0.5">
                <Label>{t("export.venueLabel")}</Label>
                <p className="text-xs text-muted-foreground">
                  {t("export.venueDesc")}
                </p>
              </div>
              <div className="flex flex-wrap gap-1.5" role="radiogroup">
                {ACADEMIC_VENUES.map((v) => {
                  const active = venue === v;
                  return (
                    <button
                      key={v}
                      type="button"
                      data-testid={`${ids.venuePrefix}-${v}`}
                      aria-pressed={active}
                      disabled={anyPending}
                      onClick={() => {
                        setVenue(v);
                        setErrorMsg(null);
                        setExportResult(null);
                      }}
                      className={cn(
                        "rounded-md border px-3 py-1.5 text-xs font-medium transition-colors",
                        active
                          ? "border-primary bg-primary text-primary-foreground"
                          : "ks-glass-surface text-foreground hover:bg-accent/55",
                      )}
                    >
                      {t(`export.venues.${v}`)}
                    </button>
                  );
                })}
              </div>
              <p className="text-[11px] text-muted-foreground">
                {t(`export.venueHints.${venue}`)}
              </p>
            </div>
          )}

          <div
            data-testid={ids.toolsStatus}
            className="rounded-lg border border-border bg-muted/30 p-3 text-xs"
          >
            <div className="flex flex-wrap items-center justify-between gap-2">
              <span className="font-medium text-foreground">
                {t("export.toolsStatus.title")}
              </span>
              <div className="flex items-center gap-2">
                {anyToolMissing && (
                  <Link
                    to="/settings?tab=general"
                    onClick={(e) => {
                      if (anyPending) {
                        e.preventDefault();
                        return;
                      }
                      onClose();
                    }}
                    className="text-primary underline-offset-2 hover:underline"
                  >
                    {t("export.toolsStatus.goSettings")}
                  </Link>
                )}
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  data-testid={ids.recheckTools}
                  disabled={toolsQuery.isFetching || anyPending}
                  onClick={() => void toolsQuery.refetch()}
                  className="h-7 px-2 text-xs"
                >
                  <RefreshCw
                    className={cn(
                      "size-3",
                      toolsQuery.isFetching && "animate-spin",
                    )}
                  />
                  {t("export.toolsStatus.recheck")}
                </Button>
              </div>
            </div>

            {toolsQuery.isLoading ? (
              <p className="mt-2 text-muted-foreground">
                {t("export.toolsStatus.checking")}
              </p>
            ) : toolsQuery.isError ? (
              <p
                role="alert"
                data-testid={ids.toolsError}
                className="mt-2 flex items-center gap-1.5 text-destructive"
              >
                <XCircle className="size-3.5 shrink-0" />
                <span>{errorText(toolsQuery.error)}</span>
              </p>
            ) : tools ? (
              <div className="mt-2 flex flex-wrap gap-3">
                <span
                  className="inline-flex items-center gap-1"
                  title={tools.pandocPath ?? undefined}
                >
                  {tools.pandocAvailable ? (
                    <CheckCircle2 className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                  ) : (
                    <XCircle className="size-3.5 text-destructive" />
                  )}
                  {tools.pandocAvailable
                    ? t("export.toolsStatus.pandocReady")
                    : t("export.toolsStatus.pandocMissing")}
                </span>
                <span
                  className="inline-flex items-center gap-1"
                  title={tools.typstPath ?? undefined}
                >
                  {tools.typstAvailable ? (
                    <CheckCircle2 className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                  ) : (
                    <XCircle className="size-3.5 text-destructive" />
                  )}
                  {tools.typstAvailable
                    ? t("export.toolsStatus.typstReady")
                    : t("export.toolsStatus.typstMissing")}
                </span>
                <span className="inline-flex items-center gap-1">
                  {tools.fontsAvailable ? (
                    <CheckCircle2 className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                  ) : (
                    <AlertTriangle className="size-3.5 text-amber-500" />
                  )}
                  {tools.fontsAvailable
                    ? t("export.toolsStatus.fontsReady")
                    : t("export.toolsStatus.fontsMissing")}
                </span>
              </div>
            ) : null}
          </div>

          <label
            htmlFor={citationsInputId}
            className="flex cursor-pointer items-start gap-2.5 rounded-lg border border-border p-3"
          >
            <input
              id={citationsInputId}
              data-testid={ids.includeCitations}
              type="checkbox"
              checked={includeCitations}
              disabled={anyPending}
              onChange={(e) => setIncludeCitations(e.target.checked)}
              className="mt-0.5 size-4 rounded border-input accent-primary"
            />
            <div className="space-y-0.5">
              <div className="text-sm font-medium">
                {t("export.includeCitations")}
              </div>
              <p className="text-xs text-muted-foreground">
                {t("export.includeCitationsDesc")}
              </p>
            </div>
          </label>

          <div className="space-y-1.5">
            <Label htmlFor={pathInputId}>{t("export.outputPathLabel")}</Label>
            <div className="flex gap-2">
              <Input
                id={pathInputId}
                data-testid={ids.outputPath}
                value={outputPath}
                disabled={anyPending}
                onChange={(e) => setOutputPath(e.target.value)}
                placeholder={t("export.outputPathPlaceholder")}
              />
              <Button
                type="button"
                variant="outline"
                data-testid={ids.browseBtn}
                disabled={anyPending}
                onClick={() => void handleBrowse()}
              >
                <FolderOpen className="size-4" />
                {t("export.browse")}
              </Button>
            </div>
          </div>

          {canPushToObsidian && (
            <div
              data-testid="export-obsidian-card"
              className="space-y-3 rounded-xl border border-border bg-muted/20 p-3.5"
            >
              <div className="space-y-0.5">
                <div className="text-sm font-medium">{t("export.obsidian.title")}</div>
                <p className="text-xs text-muted-foreground">
                  {t("export.obsidian.desc")}
                </p>
              </div>

              <div className="grid gap-2.5 sm:grid-cols-2">
                <div className="space-y-1 sm:col-span-2">
                  <Label htmlFor={obsidianVaultInputId} className="text-xs">
                    {t("export.obsidian.vaultLabel")}
                  </Label>
                  <div className="flex gap-2">
                    <Input
                      id={obsidianVaultInputId}
                      data-testid="export-obsidian-vault-path"
                      value={obsidianVaultPath}
                      disabled={anyPending}
                      onChange={(e) => setObsidianVaultDraft(e.target.value)}
                      placeholder={t("export.obsidian.vaultPlaceholder")}
                    />
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      data-testid="export-obsidian-browse-btn"
                      disabled={anyPending}
                      onClick={() => void handleBrowseObsidianVault()}
                    >
                      <FolderOpen className="size-3.5" />
                      {t("export.browse")}
                    </Button>
                  </div>
                </div>

                <div className="space-y-1 sm:col-span-2">
                  <Label htmlFor={obsidianSubfolderInputId} className="text-xs">
                    {t("export.obsidian.subfolderLabel")}
                  </Label>
                  <Input
                    id={obsidianSubfolderInputId}
                    data-testid="export-obsidian-subfolder"
                    value={obsidianSubfolder}
                    disabled={anyPending}
                    onChange={(e) => setObsidianSubfolder(e.target.value)}
                    placeholder={t("export.obsidian.subfolderPlaceholder")}
                  />
                </div>
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2">
                <label
                  htmlFor={obsidianWikilinkInputId}
                  className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground"
                >
                  <input
                    id={obsidianWikilinkInputId}
                    data-testid="export-obsidian-wikilink"
                    type="checkbox"
                    checked={useWikilinkEmbeds}
                    disabled={anyPending}
                    onChange={(e) => setUseWikilinkEmbeds(e.target.checked)}
                    className="size-3.5 rounded border-input accent-primary"
                  />
                  <span>{t("export.obsidian.wikilinkEmbeds")}</span>
                </label>

                <Button
                  type="button"
                  size="sm"
                  variant="secondary"
                  data-testid="export-obsidian-push-btn"
                  disabled={disabledSubmit || anyPending}
                  onClick={() => obsidianPushMutation.mutate()}
                >
                  <Send className="size-3.5" />
                  {obsidianPushMutation.isPending
                    ? t("export.obsidian.pushing")
                    : t("export.obsidian.pushBtn")}
                </Button>
              </div>

              {obsidianError && (
                <div
                  role="alert"
                  data-testid="export-obsidian-error"
                  className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
                >
                  {obsidianError}
                </div>
              )}

              {obsidianResult && (
                <div
                  role="status"
                  data-testid="export-obsidian-success"
                  className="space-y-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-2.5 text-xs text-emerald-700 dark:text-emerald-300"
                >
                  <div className="flex items-center gap-1.5 font-medium">
                    <CheckCircle2 className="size-3.5 shrink-0" />
                    <span>
                      {t("export.obsidian.pushSuccess", {
                        created: obsidianResult.createdCount,
                        updated: obsidianResult.updatedExistingCount,
                        assets: obsidianResult.copiedAssetsCount,
                      })}
                    </span>
                  </div>
                  {obsidianResult.notePaths.map((notePath) => (
                    <code
                      key={notePath}
                      className="ks-glass-surface block break-all rounded border px-2 py-1 text-[11px] text-foreground"
                    >
                      {notePath}
                    </code>
                  ))}
                </div>
              )}
            </div>
          )}

          {toolsMissingForSelectedFormat && (
            <div
              data-testid={ids.toolMissingBanner}
              className="space-y-2.5 rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              <div className="flex flex-wrap items-start justify-between gap-2">
                <div className="flex items-start gap-2">
                  <XCircle className="mt-0.5 size-4 shrink-0" />
                  <span>{t("export.toolsStatus.missingSelected")}</span>
                </div>
                {!downloadingTools && (
                  <Button
                    type="button"
                    size="sm"
                    variant="default"
                    data-testid="export-download-tools-btn"
                    onClick={() => void handleDownloadTools()}
                    className="h-7 shrink-0 px-2.5 text-xs"
                  >
                    <Download className="size-3.5" />
                    {downloadCtaLabel}
                  </Button>
                )}
              </div>

              {downloadingTools && (
                <div className="space-y-1.5 rounded-md border border-border/60 bg-background/80 p-2.5 text-foreground">
                  <div className="flex items-center justify-between gap-2">
                    <span className="inline-flex items-center gap-1.5 font-medium">
                      <Loader2 className="size-3.5 animate-spin text-primary" />
                      {toolDownloadProgress?.stage === "verifying"
                        ? t("export.toolsStatus.verifying", { tool: activeToolLabel })
                        : t("export.toolsStatus.downloading", {
                            tool: activeToolLabel,
                            percent: toolDownloadPercent,
                          })}
                    </span>
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      data-testid="export-cancel-download-btn"
                      onClick={() => void handleCancelDownloadTools()}
                      className="h-6 px-2 text-[11px]"
                    >
                      <X className="size-3" />
                      {t("export.toolsStatus.cancelDownload")}
                    </Button>
                  </div>
                  <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
                    <div
                      role="progressbar"
                      aria-valuemin={0}
                      aria-valuemax={100}
                      aria-valuenow={toolDownloadPercent}
                      data-testid="export-download-tools-progress"
                      className="h-full rounded-full bg-primary transition-[width] duration-150"
                      style={{ width: `${toolDownloadPercent}%` }}
                    />
                  </div>
                  {toolDownloadProgress?.totalBytes != null &&
                    toolDownloadProgress.totalBytes > 0 && (
                      <p className="text-[11px] text-muted-foreground">
                        {t("export.toolsStatus.downloadingBytes", {
                          doneMb: (
                            toolDownloadProgress.downloadedBytes /
                            (1024 * 1024)
                          ).toFixed(1),
                          totalMb: (
                            toolDownloadProgress.totalBytes /
                            (1024 * 1024)
                          ).toFixed(1),
                          percent: toolDownloadPercent,
                        })}
                      </p>
                    )}
                </div>
              )}

              {toolDownloadError && !downloadingTools && (
                <div
                  role="alert"
                  data-testid="export-download-tools-error"
                  className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-destructive/40 bg-background/80 p-2 text-xs text-destructive"
                >
                  <span>{toolDownloadError}</span>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    data-testid="export-retry-download-btn"
                    onClick={() => void handleDownloadTools()}
                    className="h-6 px-2 text-[11px]"
                  >
                    <RotateCcw className="size-3" />
                    {t("export.toolsStatus.retryDownload")}
                  </Button>
                </div>
              )}
            </div>
          )}

          {toolDownloadNotice && !toolsMissingForSelectedFormat && (
            <div
              role="status"
              data-testid="export-download-tools-success"
              className="flex items-center gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
            >
              <CheckCircle2 className="size-4 shrink-0" />
              <span>{toolDownloadNotice}</span>
            </div>
          )}

          {cjkFontWarning && (
            <div
              data-testid={ids.fontsWarning}
              className="flex items-start gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-xs text-amber-700 dark:text-amber-300"
            >
              <AlertTriangle className="mt-0.5 size-4 shrink-0" />
              <span>{t("export.toolsStatus.fontsMissing")}</span>
            </div>
          )}

          {errorMsg && (
            <div
              role="alert"
              data-testid={ids.error}
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {errorMsg}
            </div>
          )}

          {exportResult && (
            <div
              role="status"
              data-testid={ids.success}
              className="space-y-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
            >
              <div className="flex items-center gap-1.5 font-medium">
                <CheckCircle2 className="size-4 shrink-0" />
                <span>
                  {t("export.success", { count: exportResult.artifactCount })}
                </span>
                <span className="text-muted-foreground">
                  ({formatBytes(exportResult.bytesWritten)})
                </span>
              </div>
              <code className="ks-glass-surface block break-all rounded border px-2 py-1 text-[11px] text-foreground">
                {exportResult.outputPath}
              </code>
              {(exportResult.missingCitations > 0 ||
                (exportResult.warnings?.length ?? 0) > 0) && (
                <div
                  data-testid="export-result-warnings"
                  className="space-y-1 rounded-md border border-amber-500/40 bg-amber-500/10 p-2.5 text-amber-800 dark:text-amber-200"
                >
                  <div className="flex items-center gap-1.5 font-medium">
                    <AlertTriangle className="size-3.5 shrink-0" />
                    <span>{t("export.warningsTitle")}</span>
                  </div>
                  <ul className="list-disc space-y-0.5 pl-4 text-[11px]">
                    {exportResult.missingCitations > 0 && (
                      <li data-testid="export-missing-citations-warning">
                        {t("export.missingCitationsWarning", {
                          count: exportResult.missingCitations,
                        })}
                      </li>
                    )}
                    {(exportResult.warnings ?? []).map((warning, idx) => (
                      <li key={idx}>{warning}</li>
                    ))}
                  </ul>
                </div>
              )}
            </div>
          )}
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-border px-5 py-3">
          <Button
            type="button"
            variant="outline"
            data-testid={ids.cancelBtn}
            disabled={anyPending}
            onClick={onClose}
          >
            {t("common.close")}
          </Button>
          <Button
            type="button"
            data-testid={ids.submitBtn}
            disabled={
              disabledSubmit ||
              anyPending ||
              toolsMissingForSelectedFormat
            }
            onClick={() => void handleExport()}
          >
            <Download className="size-4" />
            {exportMutation.isPending
              ? t("export.exporting")
              : (submitLabel ?? t("export.submit"))}
          </Button>
        </div>
      </div>
    </div>
  );
}
