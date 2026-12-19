import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  CheckCircle2,
  Download,
  FolderOpen,
  Loader2,
  RefreshCw,
  RotateCcw,
  Sparkles,
  X,
  XCircle,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { AppUpdateCard } from "@/components/AppUpdateSection";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input, Label, Select } from "@/components/ui/form";
import { isPresetIncompatibleWithTheme, useAppearance } from "@/app/useAppearance";
import { useSettings } from "@/app/useSettings";
import { dispatchOpenOnboarding } from "@/features/onboarding/OnboardingModal";
import { LANG_LABELS, SUPPORTED_LANGS, type Lang } from "@/i18n";
import { useErrorText } from "@/lib/errors";
import {
  exportCancelDownload,
  exportDownloadTools,
  type ExportToolDownloadProgress,
  type ExportToolName,
} from "@/lib/exportToolsIpc";
import { api, isAppError, type SidecarProgress, type Theme } from "@/lib/ipc";

const THEMES: Theme[] = ["system", "light", "dark"];

export function GeneralSettings() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const { settings, error, update } = useSettings();
  const { appearance, updateAppearance } = useAppearance();
  const [pandocDraft, setPandocDraft] = useState<string | null>(null);
  const [typstDraft, setTypstDraft] = useState<string | null>(null);
  const [obsidianVaultDraft, setObsidianVaultDraft] = useState<string | null>(null);
  const [obsidianAssetsDraft, setObsidianAssetsDraft] = useState<string | null>(null);
  const [zoteroDirDraft, setZoteroDirDraft] = useState<string | null>(null);
  const [exportingDiagnostics, setExportingDiagnostics] = useState(false);
  const [diagnosticsSuccess, setDiagnosticsSuccess] = useState<string | null>(null);
  const [diagnosticsError, setDiagnosticsError] = useState<string | null>(null);
  const [downloadingModels, setDownloadingModels] = useState(false);
  const [modelProgress, setModelProgress] = useState<SidecarProgress | null>(null);
  const [modelNotice, setModelNotice] = useState<string | null>(null);
  const [modelError, setModelError] = useState<string | null>(null);
  const [downloadingExportTools, setDownloadingExportTools] = useState(false);
  const [exportToolsProgress, setExportToolsProgress] =
    useState<ExportToolDownloadProgress | null>(null);
  const [exportToolsNotice, setExportToolsNotice] = useState<string | null>(null);
  const [exportToolsError, setExportToolsError] = useState<string | null>(null);

  const toolsQuery = useQuery({
    queryKey: ["exportTools"],
    queryFn: api.exportCheckTools,
    staleTime: 30_000,
  });

  const sidecarQuery = useQuery({
    queryKey: ["sidecarPing"],
    queryFn: async () => (await api.sidecarPing()) ?? null,
    staleTime: 30_000,
  });

  if (error) {
    return (
      <div
        role="alert"
        className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive"
      >
        {errorText(error)}
      </div>
    );
  }

  if (!settings) return null;

  const pandocVal = pandocDraft ?? settings.pandocPath ?? "";
  const typstVal = typstDraft ?? settings.typstPath ?? "";
  const obsidianVaultVal = obsidianVaultDraft ?? settings.obsidianVaultPath ?? "";
  const obsidianAssetsVal = obsidianAssetsDraft ?? settings.obsidianAssetsDir ?? "";
  const zoteroDirVal = zoteroDirDraft ?? settings.zoteroDataDir ?? "";

  const commitPandoc = (raw: string) => {
    const trimmed = raw.trim() || null;
    setPandocDraft(null);
    if ((settings.pandocPath ?? null) !== trimmed) {
      update({ pandocPath: trimmed });
    }
  };

  const commitTypst = (raw: string) => {
    const trimmed = raw.trim() || null;
    setTypstDraft(null);
    if ((settings.typstPath ?? null) !== trimmed) {
      update({ typstPath: trimmed });
    }
  };

  const commitObsidianVault = (raw: string) => {
    const trimmed = raw.trim() || null;
    setObsidianVaultDraft(null);
    if ((settings.obsidianVaultPath ?? null) !== trimmed) {
      update({ obsidianVaultPath: trimmed });
    }
  };

  const commitObsidianAssets = (raw: string) => {
    const trimmed = raw.trim() || null;
    setObsidianAssetsDraft(null);
    if ((settings.obsidianAssetsDir ?? null) !== trimmed) {
      update({ obsidianAssetsDir: trimmed });
    }
  };

  const commitZoteroDir = (raw: string) => {
    const trimmed = raw.trim() || null;
    setZoteroDirDraft(null);
    if ((settings.zoteroDataDir ?? null) !== trimmed) {
      update({ zoteroDataDir: trimmed });
    }
  };

  const browseEcosystemDir = async (which: "obsidian" | "zotero") => {
    setDiagnosticsError(null);
    try {
      const selected = await open({ multiple: false, directory: true });
      const picked = Array.isArray(selected) ? selected[0] : selected;
      if (typeof picked === "string" && picked.trim()) {
        if (which === "obsidian") {
          setObsidianVaultDraft(null);
          update({ obsidianVaultPath: picked.trim() });
        } else {
          setZoteroDirDraft(null);
          update({ zoteroDataDir: picked.trim() });
        }
      }
    } catch (err) {
      setDiagnosticsError(errorText(err));
    }
  };

  const browseTool = async (which: "pandoc" | "typst") => {
    setDiagnosticsError(null);
    try {
      const selected = await open({ multiple: false, directory: false });
      const picked = Array.isArray(selected) ? selected[0] : selected;
      if (typeof picked === "string" && picked.trim()) {
        if (which === "pandoc") {
          setPandocDraft(null);
          update({ pandocPath: picked.trim() });
        } else {
          setTypstDraft(null);
          update({ typstPath: picked.trim() });
        }
      }
    } catch (err) {
      setDiagnosticsError(errorText(err));
    }
  };

  const handleExportDiagnostics = async () => {
    if (exportingDiagnostics) return;
    setDiagnosticsError(null);
    setDiagnosticsSuccess(null);
    try {
      const outputPath = await save({
        defaultPath: "knowstar-diagnostics.zip",
        filters: [{ name: "ZIP Archive", extensions: ["zip"] }],
      });
      if (typeof outputPath !== "string" || !outputPath.trim()) return;
      setExportingDiagnostics(true);
      const res = await api.diagnosticsExportBundle(outputPath.trim());
      setDiagnosticsSuccess(t("settings.exportDiagnosticsSuccess", { path: res.outputPath }));
    } catch (err) {
      setDiagnosticsError(errorText(err));
    } finally {
      setExportingDiagnostics(false);
    }
  };

  const handleDownloadModels = async () => {
    if (downloadingModels) return;
    setDownloadingModels(true);
    setModelError(null);
    setModelNotice(null);
    setModelProgress({ id: 0, stage: "download_models", done: 0, total: 100 });
    try {
      const res = await api.sidecarDownloadModels({ only: "all", force: false }, (ev) => {
        setModelProgress(ev);
      });
      setModelNotice(t("settings.modelsDownloadSuccess", { path: res.modelsDir }));
      await qc.invalidateQueries({ queryKey: ["sidecarPing"] });
    } catch (err) {
      setModelError(errorText(err));
    } finally {
      setDownloadingModels(false);
      setModelProgress(null);
    }
  };

  const tools = toolsQuery.data;
  const missingExportTools: ExportToolName[] = tools
    ? [
        ...(!tools.pandocAvailable ? (["pandoc"] as const) : []),
        ...(!tools.typstAvailable ? (["typst"] as const) : []),
      ]
    : [];
  const exportToolsPercent = Math.min(
    100,
    Math.max(0, Math.round(exportToolsProgress?.percent ?? 0)),
  );
  const activeExportToolLabel =
    exportToolsProgress?.tool === "typst"
      ? "Typst"
      : exportToolsProgress?.tool === "pandoc"
        ? "Pandoc"
        : missingExportTools[0] === "typst"
          ? "Typst"
          : "Pandoc";

  const handleDownloadExportTools = async () => {
    if (downloadingExportTools || missingExportTools.length === 0) return;
    setDownloadingExportTools(true);
    setExportToolsError(null);
    setExportToolsNotice(null);
    setExportToolsProgress({
      tool: missingExportTools[0],
      stage: "downloading",
      downloadedBytes: 0,
      totalBytes: null,
      percent: 0,
    });
    try {
      const updated = await exportDownloadTools(
        { tools: missingExportTools, force: false },
        (ev) => {
          setExportToolsProgress(ev);
        },
      );
      qc.setQueryData(["exportTools"], updated);
      await qc.invalidateQueries({ queryKey: ["exportTools"] });
      setExportToolsNotice(t("export.toolsStatus.downloadSuccess"));
    } catch (err) {
      if (isAppError(err) && err.code === "cancelled") {
        setExportToolsNotice(t("export.toolsStatus.downloadCancelled"));
      } else {
        setExportToolsError(errorText(err));
      }
    } finally {
      setDownloadingExportTools(false);
      setExportToolsProgress(null);
    }
  };

  const handleCancelExportToolsDownload = async () => {
    try {
      await exportCancelDownload();
    } catch {
      // Rejection handled by exportDownloadTools promise
    }
  };

  const sidecarInfo = sidecarQuery.data;
  const allModelsReady = Boolean(sidecarInfo?.bgeM3Ready && sidecarInfo?.rapidocrReady);
  const hasMissingModels = Boolean(
    sidecarInfo && (sidecarInfo.bgeM3Ready === false || sidecarInfo.rapidocrReady === false),
  );
  const modelDownloadPercent =
    modelProgress && modelProgress.total > 0
      ? Math.min(100, Math.max(0, Math.round((modelProgress.done / modelProgress.total) * 100)))
      : 0;

  return (
    <div className="space-y-4">
      <Card>
        <CardContent className="grid gap-5 pt-5 sm:grid-cols-[200px_1fr] sm:items-center">
          <Label htmlFor="ui-lang">{t("settings.general.uiLang")}</Label>
          <Select
            id="ui-lang"
            value={settings.uiLang}
            onChange={(e) => update({ uiLang: e.target.value as Lang })}
          >
            {SUPPORTED_LANGS.map((l) => (
              <option key={l} value={l}>
                {LANG_LABELS[l]}
              </option>
            ))}
          </Select>

          <Label htmlFor="out-lang">{t("settings.general.outputLang")}</Label>
          <Select
            id="out-lang"
            value={settings.outputLang ?? ""}
            onChange={(e) =>
              update({ outputLang: (e.target.value || null) as Lang | null })
            }
          >
            <option value="">{t("settings.general.outputLangFollowUi")}</option>
            {SUPPORTED_LANGS.map((l) => (
              <option key={l} value={l}>
                {LANG_LABELS[l]}
              </option>
            ))}
          </Select>

          <Label htmlFor="theme">{t("settings.general.theme")}</Label>
          <Select
            id="theme"
            value={settings.theme}
            onChange={(e) => {
              const nextTheme = e.target.value as Theme;
              update({ theme: nextTheme });
              if (
                (nextTheme === "light" || nextTheme === "dark") &&
                isPresetIncompatibleWithTheme(appearance.themePreset, nextTheme)
              ) {
                updateAppearance({ themePreset: "ios26-frost" });
              }
            }}
          >
            {THEMES.map((th) => (
              <option key={th} value={th}>
                {t(`settings.general.themes.${th}`)}
              </option>
            ))}
          </Select>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="text-base">
              {t("settings.general.exportToolsTitle")}
            </CardTitle>
            <CardDescription>
              {t("settings.general.exportToolsDesc")}
            </CardDescription>
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="settings-check-export-tools"
            disabled={toolsQuery.isFetching}
            onClick={() => void toolsQuery.refetch()}
          >
            <RefreshCw
              className={
                toolsQuery.isFetching ? "size-3.5 animate-spin" : "size-3.5"
              }
            />
            {t("export.toolsStatus.recheck")}
          </Button>
        </CardHeader>

        <CardContent className="space-y-4">
          <div className="grid gap-4 sm:grid-cols-[200px_1fr] sm:items-center">
            <Label htmlFor="pandoc-path">
              {t("settings.general.pandocPath")}
            </Label>
            <div className="flex gap-2">
              <Input
                id="pandoc-path"
                data-testid="settings-pandoc-path"
                value={pandocVal}
                placeholder={t("settings.general.autoDetectPlaceholder")}
                onChange={(e) => setPandocDraft(e.target.value)}
                onBlur={() => commitPandoc(pandocVal)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") commitPandoc(pandocVal);
                }}
              />
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="settings-pandoc-browse"
                onClick={() => void browseTool("pandoc")}
              >
                <FolderOpen className="size-3.5" />
                {t("settings.general.browseBinary")}
              </Button>
              {settings.pandocPath && (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  data-testid="settings-pandoc-clear"
                  aria-label={t("settings.general.clearBinary")}
                  onClick={() => {
                    setPandocDraft(null);
                    update({ pandocPath: null });
                  }}
                >
                  <X className="size-3.5" />
                  {t("settings.general.clearBinary")}
                </Button>
              )}
            </div>

            <Label htmlFor="typst-path">{t("settings.general.typstPath")}</Label>
            <div className="flex gap-2">
              <Input
                id="typst-path"
                data-testid="settings-typst-path"
                value={typstVal}
                placeholder={t("settings.general.autoDetectPlaceholder")}
                onChange={(e) => setTypstDraft(e.target.value)}
                onBlur={() => commitTypst(typstVal)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") commitTypst(typstVal);
                }}
              />
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="settings-typst-browse"
                onClick={() => void browseTool("typst")}
              >
                <FolderOpen className="size-3.5" />
                {t("settings.general.browseBinary")}
              </Button>
              {settings.typstPath && (
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  data-testid="settings-typst-clear"
                  aria-label={t("settings.general.clearBinary")}
                  onClick={() => {
                    setTypstDraft(null);
                    update({ typstPath: null });
                  }}
                >
                  <X className="size-3.5" />
                  {t("settings.general.clearBinary")}
                </Button>
              )}
            </div>
          </div>

          {tools && (
            <div
              data-testid="settings-export-tools-status"
              className="space-y-3 rounded-lg border border-border bg-muted/30 px-3 py-2.5 text-xs"
            >
              <div className="flex flex-wrap items-center justify-between gap-3">
                <div className="flex flex-wrap gap-4">
                  <span className="inline-flex items-center gap-1">
                    {tools.pandocAvailable ? (
                      <CheckCircle2 className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                    ) : (
                      <XCircle className="size-3.5 text-destructive" />
                    )}
                    {tools.pandocAvailable
                      ? t("export.toolsStatus.pandocReady")
                      : t("export.toolsStatus.pandocMissing")}
                    {tools.pandocPath && (
                      <code className="ml-1 text-[11px] text-muted-foreground">
                        {tools.pandocPath}
                      </code>
                    )}
                  </span>

                  <span className="inline-flex items-center gap-1">
                    {tools.typstAvailable ? (
                      <CheckCircle2 className="size-3.5 text-emerald-600 dark:text-emerald-400" />
                    ) : (
                      <XCircle className="size-3.5 text-destructive" />
                    )}
                    {tools.typstAvailable
                      ? t("export.toolsStatus.typstReady")
                      : t("export.toolsStatus.typstMissing")}
                    {tools.typstPath && (
                      <code className="ml-1 text-[11px] text-muted-foreground">
                        {tools.typstPath}
                      </code>
                    )}
                  </span>
                </div>

                {missingExportTools.length > 0 && (
                  <Button
                    type="button"
                    size="sm"
                    variant="default"
                    data-testid="settings-download-export-tools"
                    disabled={downloadingExportTools}
                    onClick={() => void handleDownloadExportTools()}
                    className="h-7 px-2.5 text-xs"
                  >
                    {downloadingExportTools ? (
                      <Loader2 className="size-3.5 animate-spin" />
                    ) : (
                      <Download className="size-3.5" />
                    )}
                    {downloadingExportTools
                      ? t("settings.general.exportToolsDownloading", {
                          tool: activeExportToolLabel,
                          percent: exportToolsPercent,
                        })
                      : t("settings.general.exportToolsDownloadBtn")}
                  </Button>
                )}
              </div>

              {downloadingExportTools && (
                <div className="space-y-1.5 pt-1">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-[11px] text-muted-foreground">
                      {exportToolsProgress?.stage === "verifying"
                        ? t("export.toolsStatus.verifying", {
                            tool: activeExportToolLabel,
                          })
                        : exportToolsProgress?.totalBytes != null &&
                            exportToolsProgress.totalBytes > 0
                          ? t("export.toolsStatus.downloadingBytes", {
                              doneMb: (
                                exportToolsProgress.downloadedBytes /
                                (1024 * 1024)
                              ).toFixed(1),
                              totalMb: (
                                exportToolsProgress.totalBytes /
                                (1024 * 1024)
                              ).toFixed(1),
                              percent: exportToolsPercent,
                            })
                          : t("export.toolsStatus.downloading", {
                              tool: activeExportToolLabel,
                              percent: exportToolsPercent,
                            })}
                    </span>
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      data-testid="settings-cancel-export-tools-download"
                      onClick={() => void handleCancelExportToolsDownload()}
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
                      aria-valuenow={exportToolsPercent}
                      data-testid="settings-export-tools-progress"
                      className="h-full rounded-full bg-primary transition-[width] duration-150"
                      style={{ width: `${exportToolsPercent}%` }}
                    />
                  </div>
                </div>
              )}

              {exportToolsNotice && !downloadingExportTools && (
                <div
                  role="status"
                  data-testid="settings-export-tools-success"
                  className="rounded-md border border-emerald-500/30 bg-emerald-500/10 p-2 text-xs text-emerald-700 dark:text-emerald-300"
                >
                  {exportToolsNotice}
                </div>
              )}

              {exportToolsError && !downloadingExportTools && (
                <div
                  role="alert"
                  data-testid="settings-export-tools-error"
                  className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive"
                >
                  <span>{exportToolsError}</span>
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    data-testid="settings-retry-export-tools-download"
                    onClick={() => void handleDownloadExportTools()}
                    className="h-6 px-2 text-[11px]"
                  >
                    <RotateCcw className="size-3" />
                    {t("export.toolsStatus.retryDownload")}
                  </Button>
                </div>
              )}
            </div>
          )}
        </CardContent>
      </Card>

      <Card data-testid="settings-ecosystem-card">
        <CardHeader>
          <CardTitle className="text-base">{t("settings.general.ecosystemTitle")}</CardTitle>
          <CardDescription>{t("settings.general.ecosystemDesc")}</CardDescription>
        </CardHeader>
        <CardContent className="grid gap-4 sm:grid-cols-[200px_1fr] sm:items-center">
          <Label htmlFor="obsidian-vault-path">{t("settings.general.obsidianVaultPath")}</Label>
          <div className="flex gap-2">
            <Input
              id="obsidian-vault-path"
              data-testid="settings-obsidian-vault-path"
              value={obsidianVaultVal}
              placeholder={t("settings.general.obsidianVaultPlaceholder")}
              onChange={(e) => setObsidianVaultDraft(e.target.value)}
              onBlur={() => commitObsidianVault(obsidianVaultVal)}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitObsidianVault(obsidianVaultVal);
              }}
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="settings-obsidian-vault-browse"
              onClick={() => void browseEcosystemDir("obsidian")}
            >
              <FolderOpen className="size-3.5" />
              {t("settings.general.browseBinary")}
            </Button>
            {settings.obsidianVaultPath && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                data-testid="settings-obsidian-vault-clear"
                onClick={() => {
                  setObsidianVaultDraft(null);
                  update({ obsidianVaultPath: null });
                }}
              >
                <X className="size-3.5" />
                {t("settings.general.clearBinary")}
              </Button>
            )}
          </div>

          <Label htmlFor="obsidian-assets-dir">{t("settings.general.obsidianAssetsDir")}</Label>
          <Input
            id="obsidian-assets-dir"
            data-testid="settings-obsidian-assets-dir"
            value={obsidianAssetsVal}
            placeholder={t("settings.general.obsidianAssetsPlaceholder")}
            onChange={(e) => setObsidianAssetsDraft(e.target.value)}
            onBlur={() => commitObsidianAssets(obsidianAssetsVal)}
            onKeyDown={(e) => {
              if (e.key === "Enter") commitObsidianAssets(obsidianAssetsVal);
            }}
          />

          <Label htmlFor="zotero-data-dir">{t("settings.general.zoteroDataDir")}</Label>
          <div className="flex gap-2">
            <Input
              id="zotero-data-dir"
              data-testid="settings-zotero-data-dir"
              value={zoteroDirVal}
              placeholder={t("settings.general.zoteroDataDirPlaceholder")}
              onChange={(e) => setZoteroDirDraft(e.target.value)}
              onBlur={() => commitZoteroDir(zoteroDirVal)}
              onKeyDown={(e) => {
                if (e.key === "Enter") commitZoteroDir(zoteroDirVal);
              }}
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="settings-zotero-dir-browse"
              onClick={() => void browseEcosystemDir("zotero")}
            >
              <FolderOpen className="size-3.5" />
              {t("settings.general.browseBinary")}
            </Button>
            {settings.zoteroDataDir && (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                data-testid="settings-zotero-dir-clear"
                onClick={() => {
                  setZoteroDirDraft(null);
                  update({ zoteroDataDir: null });
                }}
              >
                <X className="size-3.5" />
                {t("settings.general.clearBinary")}
              </Button>
            )}
          </div>
        </CardContent>
      </Card>

      <Card>
        <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="flex items-center gap-2 text-base">
              <Sparkles className="size-4 text-primary" />
              {t("settings.reopenOnboarding")}
            </CardTitle>
            <CardDescription>{t("settings.reopenOnboardingDesc")}</CardDescription>
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="settings-reopen-onboarding"
            onClick={() => dispatchOpenOnboarding()}
          >
            <RotateCcw className="size-3.5" />
            {t("settings.reopenOnboarding")}
          </Button>
        </CardHeader>
      </Card>

      <Card>
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="text-base">{t("settings.diagnosticsTitle")}</CardTitle>
            <CardDescription>{t("settings.diagnosticsDesc")}</CardDescription>
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="settings-export-diagnostics"
            disabled={exportingDiagnostics}
            onClick={() => void handleExportDiagnostics()}
          >
            {exportingDiagnostics ? (
              <Loader2 className="size-3.5 animate-spin" />
            ) : (
              <Download className="size-3.5" />
            )}
            {exportingDiagnostics
              ? t("settings.exportingDiagnostics")
              : t("settings.exportDiagnostics")}
          </Button>
        </CardHeader>
        {(diagnosticsSuccess || diagnosticsError) && (
          <CardContent>
            {diagnosticsSuccess && (
              <div
                role="status"
                data-testid="settings-diagnostics-success"
                className="rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
              >
                {diagnosticsSuccess}
              </div>
            )}
            {diagnosticsError && (
              <div
                role="alert"
                data-testid="settings-diagnostics-error"
                className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
              >
                {diagnosticsError}
              </div>
            )}
          </CardContent>
        )}
      </Card>

      <Card data-testid="settings-models-card">
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="text-base">{t("settings.modelsTitle")}</CardTitle>
            <CardDescription>{t("settings.modelsDesc")}</CardDescription>
          </div>
          <Button
            type="button"
            variant={allModelsReady ? "outline" : "default"}
            size="sm"
            data-testid="settings-download-models"
            disabled={downloadingModels}
            onClick={() => void handleDownloadModels()}
          >
            {downloadingModels ? (
              <Loader2 className="size-3.5 animate-spin" />
            ) : (
              <Download className="size-3.5" />
            )}
            {downloadingModels
              ? t("onboarding.models.downloading", { percent: modelDownloadPercent })
              : allModelsReady
                ? t("settings.redownloadModels")
                : hasMissingModels
                  ? t("onboarding.models.downloadCta")
                  : t("settings.downloadModels")}
          </Button>
        </CardHeader>
        <CardContent className="space-y-3">
          {hasMissingModels && !downloadingModels && !modelNotice && (
            <div
              data-testid="settings-models-lite-banner"
              className="rounded-lg border border-primary/30 bg-primary/5 p-3 text-xs"
            >
              <div className="font-semibold text-foreground">
                {t("onboarding.models.liteBannerTitle")}
              </div>
              <p className="mt-0.5 text-muted-foreground">
                {t("onboarding.models.liteBannerDesc")}
              </p>
            </div>
          )}
          <div className="grid gap-2 sm:grid-cols-2">
            <div className="flex items-center justify-between rounded-lg border border-border bg-muted/20 px-3 py-2 text-xs">
              <span className="font-medium">{t("settings.modelBgeM3")}</span>
              <span
                className={
                  sidecarInfo?.bgeM3Ready
                    ? "inline-flex items-center gap-1 text-emerald-600 dark:text-emerald-400"
                    : "inline-flex items-center gap-1 text-amber-600 dark:text-amber-400"
                }
              >
                {sidecarInfo?.bgeM3Ready ? (
                  <CheckCircle2 className="size-3.5" />
                ) : (
                  <XCircle className="size-3.5" />
                )}
                {sidecarInfo?.bgeM3Ready ? t("settings.modelReady") : t("settings.modelMissing")}
              </span>
            </div>
            <div className="flex items-center justify-between rounded-lg border border-border bg-muted/20 px-3 py-2 text-xs">
              <span className="font-medium">{t("settings.modelRapidOcr")}</span>
              <span
                className={
                  sidecarInfo?.rapidocrReady
                    ? "inline-flex items-center gap-1 text-emerald-600 dark:text-emerald-400"
                    : "inline-flex items-center gap-1 text-amber-600 dark:text-amber-400"
                }
              >
                {sidecarInfo?.rapidocrReady ? (
                  <CheckCircle2 className="size-3.5" />
                ) : (
                  <XCircle className="size-3.5" />
                )}
                {sidecarInfo?.rapidocrReady ? t("settings.modelReady") : t("settings.modelMissing")}
              </span>
            </div>
          </div>
          {downloadingModels && (
            <div className="space-y-1.5">
              <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
                <div
                  role="progressbar"
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={modelDownloadPercent}
                  data-testid="settings-models-progress-bar"
                  className="h-full rounded-full bg-primary transition-[width] duration-200"
                  style={{ width: `${modelDownloadPercent}%` }}
                />
              </div>
              <p className="text-[11px] text-muted-foreground">
                {t("onboarding.models.progressDetail", {
                  done: modelProgress?.done ?? 0,
                  total: modelProgress?.total ?? 100,
                  percent: modelDownloadPercent,
                })}
              </p>
            </div>
          )}
          {modelNotice && (
            <div
              role="status"
              data-testid="settings-models-success"
              className="rounded-lg border border-emerald-500/30 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
            >
              {modelNotice}
            </div>
          )}
          {modelError && (
            <div
              role="alert"
              data-testid="settings-models-error"
              className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              <span>{modelError}</span>
              <Button
                type="button"
                size="sm"
                variant="outline"
                data-testid="settings-models-retry-btn"
                disabled={downloadingModels}
                onClick={() => void handleDownloadModels()}
                className="h-7 px-2.5 text-xs"
              >
                <RotateCcw className="size-3" />
                {t("onboarding.models.retry")}
              </Button>
            </div>
          )}
        </CardContent>
      </Card>

      <AppUpdateCard />
    </div>
  );
}
