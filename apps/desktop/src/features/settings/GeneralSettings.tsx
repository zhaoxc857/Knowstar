import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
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
import { api, type Theme, type UpdateCheckResult } from "@/lib/ipc";

const THEMES: Theme[] = ["system", "light", "dark"];

export function GeneralSettings() {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const { settings, error, update } = useSettings();
  const { appearance, updateAppearance } = useAppearance();
  const [pandocDraft, setPandocDraft] = useState<string | null>(null);
  const [typstDraft, setTypstDraft] = useState<string | null>(null);
  const [exportingDiagnostics, setExportingDiagnostics] = useState(false);
  const [diagnosticsSuccess, setDiagnosticsSuccess] = useState<string | null>(null);
  const [diagnosticsError, setDiagnosticsError] = useState<string | null>(null);
  const [checkingUpdates, setCheckingUpdates] = useState(false);
  const [updateResult, setUpdateResult] = useState<UpdateCheckResult | null>(null);
  const [updateErrorMsg, setUpdateErrorMsg] = useState<string | null>(null);

  const toolsQuery = useQuery({
    queryKey: ["exportTools"],
    queryFn: api.exportCheckTools,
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

  const browseTool = async (which: "pandoc" | "typst") => {
    const picked = await open({ multiple: false, directory: false });
    if (typeof picked === "string" && picked.trim()) {
      if (which === "pandoc") {
        setPandocDraft(null);
        update({ pandocPath: picked.trim() });
      } else {
        setTypstDraft(null);
        update({ typstPath: picked.trim() });
      }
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

  const handleCheckUpdates = async () => {
    if (checkingUpdates) return;
    setCheckingUpdates(true);
    setUpdateResult(null);
    setUpdateErrorMsg(null);
    try {
      const res = await api.appCheckUpdate();
      setUpdateResult(res);
    } catch (err) {
      setUpdateErrorMsg(t("settings.updateError", { message: errorText(err) }));
    } finally {
      setCheckingUpdates(false);
    }
  };

  const tools = toolsQuery.data;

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
              className="flex flex-wrap gap-4 rounded-lg border border-border bg-muted/30 px-3 py-2 text-xs"
            >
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
          )}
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

      <Card>
        <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
          <div className="space-y-1">
            <CardTitle className="text-base">{t("settings.updaterTitle")}</CardTitle>
            <CardDescription>{t("settings.updaterDesc")}</CardDescription>
          </div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="settings-check-updates"
            disabled={checkingUpdates}
            onClick={() => void handleCheckUpdates()}
          >
            {checkingUpdates ? (
              <Loader2 className="size-3.5 animate-spin" />
            ) : (
              <RefreshCw className="size-3.5" />
            )}
            {checkingUpdates ? t("settings.checkingUpdates") : t("settings.checkUpdates")}
          </Button>
        </CardHeader>
        {(updateResult || updateErrorMsg) && (
          <CardContent>
            <div
              role={updateResult?.status === "error" || updateErrorMsg ? "alert" : "status"}
              data-testid="settings-update-status"
              className="rounded-lg border border-border bg-muted/30 p-3 text-xs text-foreground"
            >
              {updateErrorMsg
                ? updateErrorMsg
                : updateResult?.status === "unconfigured"
                  ? t("settings.updateUnconfigured")
                  : updateResult?.status === "up_to_date"
                    ? t("settings.updateUpToDate", { version: updateResult.currentVersion })
                    : updateResult?.status === "available"
                      ? t("settings.updateAvailable", {
                          version: updateResult.latestVersion ?? updateResult.currentVersion,
                        })
                      : t("settings.updateError", {
                          message: updateResult?.message ?? t("errors.unknown"),
                        })}
            </div>
          </CardContent>
        )}
      </Card>
    </div>
  );
}
