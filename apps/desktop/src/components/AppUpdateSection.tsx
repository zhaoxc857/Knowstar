import { useEffect, useState } from "react";
import { createPortal } from "react-dom";
import { useIsMutating, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ArrowUpCircle,
  CheckCircle2,
  Download,
  ExternalLink,
  Loader2,
  RefreshCw,
  RotateCcw,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Badge,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { openExternalGitHubUrl } from "@/lib/external";
import { api, type UpdateCheckResult, type UpdateProgressEvent } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { UpdateRecovery, updateSnapshotKey } from "./UpdateRecovery";

export const KNOWSTAR_RELEASES_URL = "https://github.com/zhaoxc857/Knowstar/releases";

const VALID_UPDATE_STATUSES = new Set([
  "unconfigured",
  "up_to_date",
  "available",
  "installed",
  "error",
]);

const installKey = ["update", "installing"] as const;

export function sanitizeCachedUpdateResult(
  raw: UpdateCheckResult | null | undefined,
): UpdateCheckResult | null {
  if (
    !raw ||
    !VALID_UPDATE_STATUSES.has(raw.status) ||
    (raw.status === "installed" && raw.updateMode !== "tauri_updater")
  ) {
    return null;
  }
  return {
    ...raw,
    releaseUrl: KNOWSTAR_RELEASES_URL,
    installerPath: null,
  };
}

function formatUpdateBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  const kb = bytes / 1024;
  if (kb < 1024) return `${kb.toFixed(1)} KB`;
  const mb = kb / 1024;
  if (mb < 1024) return `${mb.toFixed(1)} MB`;
  return `${(mb / 1024).toFixed(2)} GB`;
}

export interface AppUpdateCardProps {
  testIdPrefix?: string;
  variant?: "card" | "inline";
  initialResult?: UpdateCheckResult | null;
  onResultChange?: (result: UpdateCheckResult | null) => void;
}

export function AppUpdateCard({
  testIdPrefix = "settings",
  variant = "card",
  initialResult,
  onResultChange,
}: AppUpdateCardProps) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();

  const rawCachedUpdate = qc.getQueryData<UpdateCheckResult | null>(["appUpdateCheck"]);
  const cachedUpdate = sanitizeCachedUpdateResult(rawCachedUpdate);
  const [checkingUpdates, setCheckingUpdates] = useState(false);
  // A user may switch between the sidebar modal and Settings mid-download.
  const { data: installingUpdate } = useQuery({
    queryKey: installKey, enabled: false, queryFn: () => false, initialData: false, gcTime: Infinity,
  });
  const [restarting, setRestarting] = useState(false);
  const [snapshotOpen, setPreparing] = useState(false);
  const backingUp = useIsMutating({ mutationKey: updateSnapshotKey }) > 0;
  const preparing = backingUp || snapshotOpen;
  const [updateResult, setUpdateResult] = useState<UpdateCheckResult | null>(() => {
    if (initialResult !== undefined) return sanitizeCachedUpdateResult(initialResult);
    if (cachedUpdate?.status === "available" || cachedUpdate?.status === "installed") return cachedUpdate;
    return null;
  });
  const [progress, setProgress] = useState<UpdateProgressEvent | null>(null);
  const [updateErrorMsg, setUpdateErrorMsg] = useState<string | null>(null);

  useEffect(() => {
    if (rawCachedUpdate !== undefined && rawCachedUpdate !== null && !cachedUpdate) {
      qc.setQueryData(["appUpdateCheck"], null);
    }
  }, [cachedUpdate, qc, rawCachedUpdate]);

  useEffect(() => {
    if (initialResult !== undefined) {
      setUpdateResult(sanitizeCachedUpdateResult(initialResult));
      if (initialResult?.status !== "available") setPreparing(false);
    }
  }, [initialResult]);

  const syncResult = (next: UpdateCheckResult | null) => {
    const sanitized = sanitizeCachedUpdateResult(next);
    setUpdateResult(sanitized);
    qc.setQueryData(["appUpdateCheck"], sanitized);
    onResultChange?.(sanitized);
  };

  const handleCheckUpdates = async () => {
    if (preparing || checkingUpdates || installingUpdate) return;
    setCheckingUpdates(true);
    setUpdateResult(null);
    setUpdateErrorMsg(null);
    setProgress(null);
    try {
      const res = await api.appCheckUpdate();
      syncResult(res);
    } catch (err) {
      syncResult(null);
      setUpdateErrorMsg(t("settings.updateError", { message: errorText(err) }));
    } finally {
      setCheckingUpdates(false);
    }
  };

  const canInstallInApp =
    updateResult?.status === "available" && updateResult?.updateMode === "tauri_updater";
  const isManualUpdateAvailable =
    updateResult?.status === "available" && updateResult?.updateMode !== "tauri_updater";

  const handleInstallUpdate = async () => {
    if (preparing || qc.getQueryData(installKey) || qc.isMutating({ mutationKey: updateSnapshotKey }) || !canInstallInApp) return;
    qc.setQueryData(installKey, true);
    setUpdateErrorMsg(null);
    setProgress({
      stage: "checking",
      downloadedBytes: 0,
      totalBytes: updateResult?.assetSize ?? null,
      percent: 0,
    });
    try {
      const res = await api.appInstallUpdate((ev) => {
        setProgress(ev.stage === "installed" ? { ...ev, stage: "verifying" } : ev);
      });
      syncResult(res);
    } catch (err) {
      syncResult(null);
      setUpdateErrorMsg(t("settings.updateError", { message: errorText(err) }));
    } finally {
      qc.setQueryData(installKey, false);
    }
  };

  const handleRestart = async () => {
    if (restarting || backingUp) return;
    setRestarting(true);
    setUpdateErrorMsg(null);
    try {
      await api.appRestart();
    } catch (err) {
      setUpdateErrorMsg(t("settings.updateError", { message: errorText(err) }));
      setRestarting(false);
    }
  };

  const handleOpenRelease = () => {
    void openExternalGitHubUrl(KNOWSTAR_RELEASES_URL);
  };

  const statusText = (() => {
    if (updateErrorMsg) return updateErrorMsg;
    if (!updateResult) return null;
    if (updateResult.status === "unconfigured") return t("settings.updateUnconfigured");
    if (updateResult.status === "up_to_date") {
      return t("settings.updateUpToDate", { version: updateResult.currentVersion });
    }
    if (updateResult.status === "installed") {
      return t("settings.updateInstalled", {
        version: updateResult.latestVersion ?? updateResult.currentVersion,
      });
    }
    if (updateResult.status === "available") {
      return t("settings.updateAvailable", {
        version: updateResult.latestVersion ?? updateResult.currentVersion,
      });
    }
    return t("settings.updateError", {
      message: updateResult.message ?? t("errors.unknown"),
    });
  })();

  const isError = Boolean(updateErrorMsg || updateResult?.status === "error");
  const isSuccess =
    updateResult?.status === "up_to_date" || updateResult?.status === "installed";
  const hasReleaseLink = Boolean(updateResult || updateErrorMsg);
  const progressPct =
    progress?.percent !== null && progress?.percent !== undefined
      ? Math.max(0, Math.min(100, Math.round(progress.percent)))
      : progress?.totalBytes && progress.totalBytes > 0
        ? Math.max(
            0,
            Math.min(100, Math.round((progress.downloadedBytes / progress.totalBytes) * 100)),
          )
        : null;

  const actions = (
    <div className="flex flex-wrap items-center gap-2">
      {canInstallInApp && (
        <Button
          type="button"
          size="sm"
          data-testid={`${testIdPrefix}-install-update`}
          disabled={preparing || installingUpdate || checkingUpdates}
          onClick={() => void handleInstallUpdate()}
        >
          {installingUpdate ? (
            <Loader2 className="size-3.5 animate-spin" />
          ) : (
            <Download className="size-3.5" />
          )}
          {installingUpdate ? t("settings.installingUpdate") : t("settings.installUpdate")}
        </Button>
      )}
      {updateResult?.status === "installed" && (
        <Button
          type="button"
          size="sm"
          data-testid={`${testIdPrefix}-restart-update`}
          disabled={restarting || backingUp}
          onClick={() => void handleRestart()}
        >
          {restarting ? (
            <Loader2 className="size-3.5 animate-spin" />
          ) : (
            <RotateCcw className="size-3.5" />
          )}
          {t("settings.restartToApply")}
        </Button>
      )}
      {hasReleaseLink && (
        <Button
          type="button"
          variant="outline"
          size="sm"
          data-testid={`${testIdPrefix}-open-release`}
          disabled={preparing}
          onClick={handleOpenRelease}
        >
          <ExternalLink className="size-3.5" />
          {t("settings.openReleasePage")}
        </Button>
      )}
      <Button
        type="button"
        variant="outline"
        size="sm"
        data-testid={`${testIdPrefix}-check-updates`}
        disabled={preparing || checkingUpdates || installingUpdate}
        onClick={() => void handleCheckUpdates()}
      >
        {checkingUpdates ? (
          <Loader2 className="size-3.5 animate-spin" />
        ) : (
          <RefreshCw className="size-3.5" />
        )}
        {checkingUpdates ? t("settings.checkingUpdates") : t("settings.checkUpdates")}
      </Button>
    </div>
  );

  const detailsBody = (
    <div className="space-y-3">
      {installingUpdate && progress && (
        <div
          data-testid={`${testIdPrefix}-update-progress`}
          className="space-y-1.5 rounded-lg border border-primary/30 bg-primary/5 p-3 text-xs"
        >
          <div className="flex flex-wrap items-center justify-between gap-2 text-foreground">
            <span className="inline-flex items-center gap-1.5 font-medium">
              <Loader2 className="size-3.5 animate-spin text-primary" />
              {t(`settings.updateStages.${progress.stage}`, {
                defaultValue: t("settings.installingUpdate"),
              })}
            </span>
            <span className="font-mono text-[11px] text-muted-foreground">
              {progress.totalBytes && progress.totalBytes > 0
                ? `${formatUpdateBytes(progress.downloadedBytes)} / ${formatUpdateBytes(progress.totalBytes)}`
                : progress.downloadedBytes > 0
                  ? formatUpdateBytes(progress.downloadedBytes)
                  : ""}
              {progressPct !== null ? ` (${progressPct}%)` : ""}
            </span>
          </div>
          <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
            <div
              className={cn(
                "h-full bg-primary transition-all duration-200",
                progressPct === null && "w-1/3 animate-pulse",
              )}
              style={progressPct !== null ? { width: `${progressPct}%` } : undefined}
            />
          </div>
        </div>
      )}

      {statusText && (
        <div
          role={isError ? "alert" : "status"}
          data-testid={`${testIdPrefix}-update-status`}
          className={cn(
            "space-y-2 rounded-lg border p-3 text-xs",
            isError
              ? "border-destructive/40 bg-destructive/10 text-destructive"
              : updateResult?.status === "available"
                ? "border-primary/35 bg-primary/8 text-foreground"
                : isSuccess
                  ? "border-emerald-500/35 bg-emerald-500/10 text-emerald-800 dark:text-emerald-200"
                  : "border-border bg-muted/30 text-foreground",
          )}
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="inline-flex items-center gap-1.5 font-medium">
              {updateResult?.status === "available" && (
                <ArrowUpCircle className="size-4 shrink-0 text-primary" />
              )}
              {isSuccess && <CheckCircle2 className="size-4 shrink-0" />}
              <span>{statusText}</span>
            </span>
            {updateResult?.latestVersion &&
              (updateResult.status === "available" || updateResult.status === "installed") && (
                <div className="flex flex-wrap items-center gap-1.5">
                  <Badge className="ks-glass-surface text-[10px] font-mono">
                    v{updateResult.currentVersion} → v{updateResult.latestVersion}
                  </Badge>
                  {updateResult.updateMode === "tauri_updater" && (
                    <Badge className="border-emerald-500/35 bg-emerald-500/10 text-[10px] text-emerald-700 dark:text-emerald-300">
                      {t("settings.updateModeSigned")}
                    </Badge>
                  )}
                  {updateResult.updateMode === "github_release" && (
                    <Badge className="border-sky-500/35 bg-sky-500/10 text-[10px] text-sky-700 dark:text-sky-300">
                      {t("settings.updateModeGithub")}
                    </Badge>
                  )}
                </div>
              )}
          </div>

          {updateResult?.assetName && (
            <div className="flex flex-wrap items-center gap-2 text-[11px] text-muted-foreground">
              <span>{t("settings.updateAssetLabel")}:</span>
              <code className="rounded bg-background/70 px-1.5 py-0.5 font-mono text-foreground">
                {updateResult.assetName}
              </code>
              {typeof updateResult.assetSize === "number" && updateResult.assetSize > 0 && (
                <span>({formatUpdateBytes(updateResult.assetSize)})</span>
              )}
            </div>
          )}

          {updateResult?.status === "available" && (
            <UpdateRecovery version={updateResult.currentVersion} disabled={checkingUpdates || installingUpdate || backingUp}
              onLock={setPreparing} />
          )}

          {isManualUpdateAvailable && (
            <p
              data-testid={`${testIdPrefix}-update-manual-hint`}
              className="text-[11px] text-muted-foreground"
            >
              {t("settings.updateManualHint")}
            </p>
          )}

          {updateResult?.notes && updateResult.notes.trim() && (
            <div
              data-testid={`${testIdPrefix}-update-notes`}
              className="mt-2 space-y-1 rounded-md border border-border/70 bg-background/60 p-2.5"
            >
              <div className="text-[11px] font-medium text-muted-foreground">
                {t("settings.updateReleaseNotes")}
              </div>
              <div className="max-h-40 overflow-y-auto whitespace-pre-wrap text-[11px] leading-relaxed text-foreground">
                {updateResult.notes.trim()}
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );

  if (variant === "inline") {
    return (
      <div className="space-y-3">
        {actions}
        {(installingUpdate || statusText) && detailsBody}
      </div>
    );
  }

  return (
    <Card data-testid={`${testIdPrefix}-updater-card`}>
      <CardHeader className="flex flex-row flex-wrap items-start justify-between gap-3">
        <div className="space-y-1">
          <CardTitle className="text-base">{t("settings.updaterTitle")}</CardTitle>
          <CardDescription>{t("settings.updaterDesc")}</CardDescription>
        </div>
        {actions}
      </CardHeader>
      {(installingUpdate || statusText) && <CardContent>{detailsBody}</CardContent>}
    </Card>
  );
}

export interface AppUpdateModalProps {
  isOpen: boolean;
  onClose: () => void;
  updateResult: UpdateCheckResult | null;
  onResultChange?: (result: UpdateCheckResult | null) => void;
}

export function AppUpdateModal({
  isOpen,
  onClose,
  updateResult,
  onResultChange,
}: AppUpdateModalProps) {
  const { t } = useTranslation();

  useEffect(() => {
    if (!isOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isOpen, onClose]);

  if (!isOpen) return null;

  const modal = (
    <div
      data-testid="app-update-modal"
      role="dialog"
      aria-modal="true"
      aria-label={t("settings.updaterTitle")}
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-sm"
      onClick={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="ks-glass-dense flex max-h-[85vh] w-full max-w-xl flex-col overflow-hidden rounded-2xl border shadow-2xl">
        <div className="flex items-start justify-between gap-3 border-b px-5 py-4">
          <div className="space-y-1">
            <div className="flex items-center gap-2">
              <ArrowUpCircle className="size-5 text-primary" />
              <h2 className="text-base font-semibold text-foreground">
                {t("settings.updaterTitle")}
              </h2>
            </div>
            <p className="text-xs text-muted-foreground">{t("settings.updaterDesc")}</p>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.close")}
            data-testid="app-update-modal-close"
            onClick={onClose}
          >
            <X className="size-4" />
          </Button>
        </div>
        <div className="overflow-y-auto px-5 py-4">
          <AppUpdateCard
            testIdPrefix="modal"
            variant="inline"
            initialResult={updateResult}
            onResultChange={onResultChange}
          />
        </div>
      </div>
    </div>
  );

  return typeof document !== "undefined" ? createPortal(modal, document.body) : modal;
}
