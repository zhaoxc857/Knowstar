import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  CheckCircle2,
  Cloud,
  CloudDownload,
  CloudUpload,
  Eye,
  EyeOff,
  FileCheck2,
  FolderOpen,
  HardDriveDownload,
  KeyRound,
  Loader2,
  Lock,
  PlugZap,
  RotateCcw,
  Save,
  ShieldAlert,
  ShieldCheck,
  Trash2,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { pauseAppearanceForRestore } from "@/app/useAppearance";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input, Label, Select } from "@/components/ui/form";
import {
  backupSyncApi,
  type BackupManifest,
  type RemoteSyncProvider,
  type RemoteSyncTestResult,
  type RemoteSyncTransferResult,
  type WebDavAuthMode,
} from "@/lib/backupSyncIpc";
import { useErrorText } from "@/lib/errors";
import { isAppError } from "@/lib/ipc";

interface SyncDraft {
  provider?: RemoteSyncProvider;
  endpointUrl?: string;
  remotePath?: string;
  username?: string;
  authMode?: WebDavAuthMode;
  bucket?: string;
  region?: string;
  accessKeyId?: string;
}

type RestoreModalMode = "local" | "remote";

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes < 0) return "0 B";
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function defaultSnapshotFilename(): string {
  const d = new Date();
  const y = d.getFullYear();
  const m = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `knowstar-backup-v2-${y}${m}${day}.ksbackup`;
}

function ManifestSummaryBox({
  manifest,
  title,
  testId,
}: {
  manifest: BackupManifest;
  title: string;
  testId: string;
}) {
  const { t } = useTranslation();
  return (
    <div
      data-testid={testId}
      className="space-y-3 rounded-xl border border-emerald-500/30 bg-emerald-500/5 p-3.5 text-xs"
    >
      <div className="flex items-center gap-1.5 font-semibold text-emerald-700 dark:text-emerald-300">
        <FileCheck2 className="size-4" />
        <span>{title}</span>
      </div>
      <div className="grid gap-x-6 gap-y-1.5 @min-[640px]/workspace:grid-cols-2">
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t("settings.backupSync.manifestAppVersion")}</span>
          <span className="font-medium">{manifest.appVersion}</span>
        </div>
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t("settings.backupSync.manifestSchemaVersion")}</span>
          <span className="font-medium">v{manifest.schemaVersion}</span>
        </div>
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t("settings.backupSync.manifestFilesCount")}</span>
          <span className="font-medium">{manifest.files.length}</span>
        </div>
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t("settings.backupSync.manifestTotalSize")}</span>
          <span className="font-medium">{formatBytes(manifest.totalBytes)}</span>
        </div>
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t("settings.backupSync.manifestWallpapers")}</span>
          <span className="font-medium">
            {manifest.includeWallpapers
              ? t("settings.backupSync.manifestYes")
              : t("settings.backupSync.manifestNo")}
          </span>
        </div>
        <div className="flex items-center justify-between gap-2">
          <span className="text-muted-foreground">{t("settings.backupSync.manifestCreatedAt")}</span>
          <span className="truncate font-mono text-[11px]">{manifest.createdAt}</span>
        </div>
        <div className="flex items-center justify-between gap-2 @min-[640px]/workspace:col-span-2">
          <span className="text-muted-foreground">{t("settings.backupSync.manifestDeviceId")}</span>
          <code className="truncate rounded bg-muted px-1.5 py-0.5 text-[11px]">
            {manifest.deviceId}
          </code>
        </div>
      </div>
    </div>
  );
}

export function BackupSyncSettings() {
  const { t, i18n } = useTranslation();
  const qc = useQueryClient();
  const baseErrorText = useErrorText();

  const formatBackupError = (err: unknown): string => {
    if (isAppError(err)) {
      const codeMap: Record<string, string> = {
        backup_auth_failed: "settings.backupSync.errors.backupAuthFailed",
        backup_corrupt: "settings.backupSync.errors.backupCorrupt",
        backup_schema_incompatible: "settings.backupSync.errors.backupSchemaIncompatible",
        sync_not_configured: "settings.backupSync.errors.syncNotConfigured",
      };
      const localizedKey = codeMap[err.code];
      if (localizedKey) {
        const base = t(localizedKey);
        const sep = (i18n.language ?? "").startsWith("zh") ? "：" : ": ";
        return err.message ? `${base}${sep}${err.message}` : base;
      }
    }
    return baseErrorText(err);
  };

  // --- Section 1A: Local Export State ---
  const [exportPassphrase, setExportPassphrase] = useState("");
  const [exportConfirm, setExportConfirm] = useState("");
  const [showExportPw, setShowExportPw] = useState(false);
  const [exportIncludeWallpapers, setExportIncludeWallpapers] = useState(false);
  const [exporting, setExporting] = useState(false);
  const [exportSuccess, setExportSuccess] = useState<string | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);

  // --- Section 1B: Local Inspect & Restore State ---
  const [inspectPath, setInspectPath] = useState("");
  const [inspectPassphrase, setInspectPassphrase] = useState("");
  const [inspecting, setInspecting] = useState(false);
  const [inspectedManifest, setInspectedManifest] = useState<BackupManifest | null>(null);
  const [restoreSuccess, setRestoreSuccess] = useState<string | null>(null);
  const [restoreError, setRestoreError] = useState<string | null>(null);

  // --- Double-confirm Restore Modal State (shared by local & remote pull) ---
  const [restoreModalMode, setRestoreModalMode] = useState<RestoreModalMode | null>(null);
  const [restoreAckChecked, setRestoreAckChecked] = useState(false);
  const [restoreKeyword, setRestoreKeyword] = useState("");
  const [restoring, setRestoring] = useState(false);

  // --- Section 2: Remote Sync Config & Transfer State ---
  const syncConfigQuery = useQuery({
    queryKey: ["remoteSyncConfig"],
    queryFn: backupSyncApi.syncConfigGet,
    staleTime: 30_000,
  });

  const [syncDraft, setSyncDraft] = useState<SyncDraft | null>(null);
  const [secretInput, setSecretInput] = useState("");
  const [savingSync, setSavingSync] = useState(false);
  const [syncConfigNotice, setSyncConfigNotice] = useState<string | null>(null);
  const [syncConfigError, setSyncConfigError] = useState<string | null>(null);

  const [testingConn, setTestingConn] = useState(false);
  const [testResult, setTestResult] = useState<RemoteSyncTestResult | null>(null);
  const [testError, setTestError] = useState<string | null>(null);

  const [syncPassphrase, setSyncPassphrase] = useState("");
  const [syncIncludeWallpapers, setSyncIncludeWallpapers] = useState(false);
  const [pushing, setPushing] = useState(false);
  const [pullInspecting, setPullInspecting] = useState(false);
  const [remotePreview, setRemotePreview] = useState<RemoteSyncTransferResult | null>(null);
  const [transferSuccess, setTransferSuccess] = useState<string | null>(null);
  const [transferError, setTransferError] = useState<string | null>(null);

  const cfg = syncConfigQuery.data;
  const provider: RemoteSyncProvider = syncDraft?.provider ?? cfg?.provider ?? "disabled";
  const endpointUrl = syncDraft?.endpointUrl ?? cfg?.endpointUrl ?? "";
  const remotePath = syncDraft?.remotePath ?? cfg?.remotePath ?? "knowstar-workspace.ksbackup";
  const username = syncDraft?.username ?? cfg?.username ?? "";
  const authMode: WebDavAuthMode = syncDraft?.authMode ?? cfg?.authMode ?? "basic";
  const bucket = syncDraft?.bucket ?? cfg?.bucket ?? "";
  const region = syncDraft?.region ?? cfg?.region ?? "auto";
  const accessKeyId = syncDraft?.accessKeyId ?? cfg?.accessKeyId ?? "";
  const hasSecret = Boolean(cfg?.hasSecret);

  const patchSyncDraft = (patch: Partial<SyncDraft>) => {
    setSyncDraft((prev) => ({ ...(prev ?? {}), ...patch }));
  };

  // --- Handlers: Section 1 ---
  const handleExportSnapshot = async () => {
    if (exporting) return;
    setExportError(null);
    setExportSuccess(null);

    if (!exportPassphrase) {
      setExportError(t("settings.backupSync.passphraseRequired"));
      return;
    }
    if (exportPassphrase !== exportConfirm) {
      setExportError(t("settings.backupSync.passphraseMismatch"));
      return;
    }

    try {
      const outputPath = await save({
        defaultPath: defaultSnapshotFilename(),
        filters: [{ name: t("settings.backupSync.filterName"), extensions: ["ksbackup"] }],
      });
      if (typeof outputPath !== "string" || !outputPath.trim()) return;

      setExporting(true);
      const res = await backupSyncApi.exportSnapshot(
        outputPath.trim(),
        exportPassphrase,
        exportIncludeWallpapers,
      );
      setExportSuccess(
        t("settings.backupSync.exportSuccess", {
          path: res.outputPath,
          files: res.fileCount,
          size: formatBytes(res.bytesWritten),
        }),
      );
    } catch (err) {
      setExportError(formatBackupError(err));
    } finally {
      setExporting(false);
    }
  };

  const handleBrowseInspectFile = async () => {
    setRestoreError(null);
    try {
      const selected = await open({
        multiple: false,
        directory: false,
        filters: [{ name: t("settings.backupSync.filterName"), extensions: ["ksbackup"] }],
      });
      const picked = Array.isArray(selected) ? selected[0] : selected;
      if (typeof picked === "string" && picked.trim()) {
        setInspectPath(picked.trim());
        setInspectedManifest(null);
      }
    } catch (err) {
      setRestoreError(formatBackupError(err));
    }
  };

  const handleInspectSnapshot = async () => {
    if (inspecting) return;
    setRestoreError(null);
    setRestoreSuccess(null);
    setInspectedManifest(null);

    if (!inspectPath.trim()) {
      setRestoreError(t("settings.backupSync.snapshotFilePlaceholder"));
      return;
    }
    if (!inspectPassphrase) {
      setRestoreError(t("settings.backupSync.passphraseRequired"));
      return;
    }

    setInspecting(true);
    try {
      const manifest = await backupSyncApi.inspectSnapshot(
        inspectPath.trim(),
        inspectPassphrase,
      );
      setInspectedManifest(manifest);
    } catch (err) {
      setRestoreError(formatBackupError(err));
    } finally {
      setInspecting(false);
    }
  };

  const openRestoreConfirmModal = (mode: RestoreModalMode) => {
    setRestoreAckChecked(false);
    setRestoreKeyword("");
    setRestoreModalMode(mode);
  };

  const closeRestoreConfirmModal = () => {
    if (restoring) return;
    setRestoreModalMode(null);
    setRestoreAckChecked(false);
    setRestoreKeyword("");
  };

  const handleConfirmedRestore = async () => {
    if (!restoreModalMode || restoring) return;
    const expectedKeyword = t("settings.backupSync.restoreConfirmKeyword");
    if (!restoreAckChecked || restoreKeyword.trim() !== expectedKeyword) return;

    setRestoring(true);
    if (restoreModalMode === "local") {
      setRestoreError(null);
      setRestoreSuccess(null);
    } else {
      setTransferError(null);
      setTransferSuccess(null);
    }

    const releaseImports = materialImportQueue(qc).beginRestore();
    if (!releaseImports) {
      const message = t("errors.backup_busy");
      if (restoreModalMode === "local") setRestoreError(message);
      else setTransferError(message);
      setRestoreModalMode(null);
      setRestoring(false);
      return;
    }
    const releaseAppearance = pauseAppearanceForRestore(qc);
    let didApply = false;
    try {
      if (restoreModalMode === "local") {
        const res = await backupSyncApi.restoreSnapshot(
          inspectPath.trim(),
          inspectPassphrase,
        );
        didApply = true;
        setRestoreSuccess(
          t("settings.backupSync.restoreSuccess", {
            files: res.restoredFiles,
            safetyPath: res.safetyBackupPath,
          }),
        );
      } else {
        const res = await backupSyncApi.syncPullSnapshot(syncPassphrase, false);
        didApply = res.applied;
        setRemotePreview(res);
        if (res.applied) {
          setTransferSuccess(
            t("settings.backupSync.pullRestoreSuccess", {
              files: res.manifest.files.length,
              safetyPath: res.safetyBackupPath ?? ".restore-safety",
            }),
          );
        }
      }
      setRestoreModalMode(null);
      setRestoreAckChecked(false);
      setRestoreKeyword("");
      if (didApply) {
        window.dispatchEvent(new Event("knowstar-study-settings"));
        setSyncDraft(null);
        setSecretInput("");
        // Invalidation alone reuses unfinished initial reads and retains inactive data.
        await qc.resetQueries();
      }
    } catch (err) {
      if (restoreModalMode === "local") {
        setRestoreError(formatBackupError(err));
      } else {
        setTransferError(formatBackupError(err));
      }
      setRestoreModalMode(null);
    } finally {
      releaseAppearance(didApply);
      releaseImports(didApply);
      setRestoring(false);
    }
  };

  // --- Handlers: Section 2 ---
  const handleSaveSyncConfig = async (clearSecret = false) => {
    if (savingSync) return;
    setSavingSync(true);
    setSyncConfigNotice(null);
    setSyncConfigError(null);
    setTestResult(null);
    setTestError(null);
    try {
      await backupSyncApi.syncConfigSet({
        provider,
        endpointUrl: endpointUrl.trim(),
        remotePath: remotePath.trim() || "knowstar-workspace.ksbackup",
        username: username.trim(),
        authMode,
        bucket: bucket.trim(),
        region: region.trim() || "auto",
        accessKeyId: accessKeyId.trim(),
        secret: clearSecret ? null : secretInput || null,
        clearSecret: clearSecret ? true : null,
      });
      setSyncDraft(null);
      setSecretInput("");
      setSyncConfigNotice(t("settings.backupSync.configSaved"));
      await qc.invalidateQueries({ queryKey: ["remoteSyncConfig"] });
    } catch (err) {
      setSyncConfigError(formatBackupError(err));
    } finally {
      setSavingSync(false);
    }
  };

  const handleTestConnection = async () => {
    if (testingConn) return;
    setTestingConn(true);
    setTestResult(null);
    setTestError(null);
    try {
      const res = await backupSyncApi.syncTestConnection();
      setTestResult(res);
    } catch (err) {
      setTestError(formatBackupError(err));
    } finally {
      setTestingConn(false);
    }
  };

  const handlePushSnapshot = async () => {
    if (pushing) return;
    setTransferError(null);
    setTransferSuccess(null);
    if (!syncPassphrase) {
      setTransferError(t("settings.backupSync.passphraseRequired"));
      return;
    }
    setPushing(true);
    try {
      const res = await backupSyncApi.syncPushSnapshot(syncPassphrase, syncIncludeWallpapers);
      setTransferSuccess(
        t("settings.backupSync.pushSuccess", {
          size: formatBytes(res.bytesTransferred),
          location: res.remoteLocation,
        }),
      );
      await qc.invalidateQueries({ queryKey: ["remoteSyncConfig"] });
    } catch (err) {
      setTransferError(formatBackupError(err));
    } finally {
      setPushing(false);
    }
  };

  const handleInspectRemoteSnapshot = async () => {
    if (pullInspecting) return;
    setTransferError(null);
    setTransferSuccess(null);
    setRemotePreview(null);
    if (!syncPassphrase) {
      setTransferError(t("settings.backupSync.passphraseRequired"));
      return;
    }
    setPullInspecting(true);
    try {
      const res = await backupSyncApi.syncPullSnapshot(syncPassphrase, true);
      setRemotePreview(res);
    } catch (err) {
      setTransferError(formatBackupError(err));
    } finally {
      setPullInspecting(false);
    }
  };

  const confirmKeywordExpected = t("settings.backupSync.restoreConfirmKeyword");
  const canSubmitRestore =
    restoreAckChecked && restoreKeyword.trim() === confirmKeywordExpected && !restoring;

  return (
    <div className="space-y-4">
      {/* Section 1A: Encrypted .ksbackup Export */}
      <Card data-testid="backup-export-card">
        <CardHeader>
          <CardTitle className="flex items-center gap-2 text-base">
            <Lock className="size-4 text-primary" />
            {t("settings.backupSync.exportTitle")}
          </CardTitle>
          <CardDescription>{t("settings.backupSync.exportDesc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="grid gap-4 @min-[640px]/workspace:grid-cols-[200px_minmax(0,1fr)] @min-[640px]/workspace:items-center">
            <Label htmlFor="backup-export-passphrase">{t("settings.backupSync.passphrase")}</Label>
            <div className="flex gap-2">
              <Input
                id="backup-export-passphrase"
                data-testid="backup-export-passphrase"
                type={showExportPw ? "text" : "password"}
                autoComplete="new-password"
                value={exportPassphrase}
                placeholder={t("settings.backupSync.passphrasePlaceholder")}
                onChange={(e) => setExportPassphrase(e.target.value)}
              />
              <Button
                type="button"
                variant="outline"
                size="sm"
                aria-label={
                  showExportPw
                    ? t("settings.backupSync.hidePassphrase")
                    : t("settings.backupSync.showPassphrase")
                }
                onClick={() => setShowExportPw((v) => !v)}
              >
                {showExportPw ? <EyeOff className="size-3.5" /> : <Eye className="size-3.5" />}
              </Button>
            </div>

            <Label htmlFor="backup-export-confirm">
              {t("settings.backupSync.confirmPassphrase")}
            </Label>
            <Input
              id="backup-export-confirm"
              data-testid="backup-export-confirm"
              type={showExportPw ? "text" : "password"}
              autoComplete="new-password"
              value={exportConfirm}
              placeholder={t("settings.backupSync.confirmPassphrasePlaceholder")}
              onChange={(e) => setExportConfirm(e.target.value)}
            />
          </div>

          <label className="flex cursor-pointer items-start gap-2.5 rounded-lg border border-border bg-muted/20 p-3 text-xs">
            <input
              type="checkbox"
              data-testid="backup-export-include-wallpapers"
              checked={exportIncludeWallpapers}
              onChange={(e) => setExportIncludeWallpapers(e.target.checked)}
              className="mt-0.5 size-4 rounded border-border accent-primary"
            />
            <span>
              <span className="block font-medium text-foreground">
                {t("settings.backupSync.includeWallpapers")}
              </span>
              <span className="text-muted-foreground">
                {t("settings.backupSync.includeWallpapersHint")}
              </span>
            </span>
          </label>

          <div className="flex flex-wrap items-center gap-3">
            <Button
              type="button"
              data-testid="backup-export-btn"
              disabled={exporting}
              onClick={() => void handleExportSnapshot()}
            >
              {exporting ? (
                <Loader2 className="size-4 animate-spin" />
              ) : (
                <HardDriveDownload className="size-4" />
              )}
              {exporting
                ? t("settings.backupSync.exporting")
                : t("settings.backupSync.exportBtn")}
            </Button>
          </div>

          {exportSuccess && (
            <div
              role="status"
              data-testid="backup-export-success"
              className="flex items-start gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
            >
              <CheckCircle2 className="mt-0.5 size-4 shrink-0" />
              <span className="break-all">{exportSuccess}</span>
            </div>
          )}
          {exportError && (
            <div
              role="alert"
              data-testid="backup-export-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {exportError}
            </div>
          )}
        </CardContent>
      </Card>

      {/* Section 1B: Inspect & Restore .ksbackup */}
      <Card data-testid="backup-restore-card">
        <CardHeader>
          <CardTitle className="flex items-center gap-2 text-base">
            <RotateCcw className="size-4 text-primary" />
            {t("settings.backupSync.inspectRestoreTitle")}
          </CardTitle>
          <CardDescription>{t("settings.backupSync.inspectRestoreDesc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="grid gap-4 @min-[640px]/workspace:grid-cols-[200px_minmax(0,1fr)] @min-[640px]/workspace:items-center">
            <Label htmlFor="backup-inspect-path">{t("settings.backupSync.snapshotFile")}</Label>
            <div className="flex gap-2">
              <Input
                id="backup-inspect-path"
                data-testid="backup-inspect-path"
                value={inspectPath}
                placeholder={t("settings.backupSync.snapshotFilePlaceholder")}
                onChange={(e) => {
                  setInspectPath(e.target.value);
                  setInspectedManifest(null);
                }}
              />
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="backup-inspect-browse"
                onClick={() => void handleBrowseInspectFile()}
              >
                <FolderOpen className="size-3.5" />
                {t("settings.backupSync.browseFile")}
              </Button>
            </div>

            <Label htmlFor="backup-inspect-passphrase">
              {t("settings.backupSync.inspectPassphrase")}
            </Label>
            <Input
              id="backup-inspect-passphrase"
              data-testid="backup-inspect-passphrase"
              type="password"
              autoComplete="current-password"
              value={inspectPassphrase}
              placeholder={t("settings.backupSync.inspectPassphrasePlaceholder")}
              onChange={(e) => setInspectPassphrase(e.target.value)}
            />
          </div>

          <div className="flex flex-wrap items-center gap-2.5">
            <Button
              type="button"
              variant="outline"
              data-testid="backup-inspect-btn"
              disabled={inspecting}
              onClick={() => void handleInspectSnapshot()}
            >
              {inspecting ? (
                <Loader2 className="size-4 animate-spin" />
              ) : (
                <ShieldCheck className="size-4" />
              )}
              {inspecting
                ? t("settings.backupSync.inspecting")
                : t("settings.backupSync.inspectBtn")}
            </Button>

            {inspectedManifest && (
              <Button
                type="button"
                variant="destructive"
                data-testid="backup-open-restore-modal"
                disabled={restoring}
                onClick={() => openRestoreConfirmModal("local")}
              >
                <RotateCcw className="size-4" />
                {t("settings.backupSync.restoreOpenBtn")}
              </Button>
            )}
          </div>

          {inspectedManifest && (
            <ManifestSummaryBox
              manifest={inspectedManifest}
              title={t("settings.backupSync.manifestTitle")}
              testId="backup-manifest-preview"
            />
          )}

          {restoreSuccess && (
            <div
              role="status"
              data-testid="backup-restore-success"
              className="flex items-start gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
            >
              <CheckCircle2 className="mt-0.5 size-4 shrink-0" />
              <span className="break-all">{restoreSuccess}</span>
            </div>
          )}
          {restoreError && (
            <div
              role="alert"
              data-testid="backup-restore-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {restoreError}
            </div>
          )}
        </CardContent>
      </Card>

      {/* Section 2: Personal Remote Sync (WebDAV & S3-Compatible) */}
      <Card data-testid="remote-sync-card">
        <CardHeader>
          <CardTitle className="flex items-center gap-2 text-base">
            <Cloud className="size-4 text-primary" />
            {t("settings.backupSync.syncTitle")}
          </CardTitle>
          <CardDescription>{t("settings.backupSync.syncDesc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-5">
          <div className="flex items-center gap-2 rounded-lg border border-primary/25 bg-primary/5 px-3 py-2 text-xs text-muted-foreground">
            <KeyRound className="size-4 shrink-0 text-primary" />
            <span>{t("settings.backupSync.keychainNotice")}</span>
          </div>

          <div className="grid gap-4 @min-[640px]/workspace:grid-cols-[200px_minmax(0,1fr)] @min-[640px]/workspace:items-center">
            <Label htmlFor="sync-provider-select">{t("settings.backupSync.provider")}</Label>
            <Select
              id="sync-provider-select"
              data-testid="sync-provider-select"
              value={provider}
              onChange={(e) =>
                patchSyncDraft({ provider: e.target.value as RemoteSyncProvider })
              }
            >
              <option value="disabled">{t("settings.backupSync.providers.disabled")}</option>
              <option value="webdav">{t("settings.backupSync.providers.webdav")}</option>
              <option value="s3">{t("settings.backupSync.providers.s3")}</option>
            </Select>

            {provider !== "disabled" && (
              <>
                <Label htmlFor="sync-endpoint-url">{t("settings.backupSync.endpointUrl")}</Label>
                <Input
                  id="sync-endpoint-url"
                  data-testid="sync-endpoint-url"
                  value={endpointUrl}
                  placeholder={
                    provider === "webdav"
                      ? t("settings.backupSync.endpointPlaceholderWebdav")
                      : t("settings.backupSync.endpointPlaceholderS3")
                  }
                  onChange={(e) => patchSyncDraft({ endpointUrl: e.target.value })}
                />

                {provider === "s3" && (
                  <>
                    <Label htmlFor="sync-bucket">{t("settings.backupSync.bucket")}</Label>
                    <Input
                      id="sync-bucket"
                      data-testid="sync-bucket"
                      value={bucket}
                      placeholder={t("settings.backupSync.bucketPlaceholder")}
                      onChange={(e) => patchSyncDraft({ bucket: e.target.value })}
                    />

                    <Label htmlFor="sync-region">{t("settings.backupSync.region")}</Label>
                    <Input
                      id="sync-region"
                      data-testid="sync-region"
                      value={region}
                      placeholder={t("settings.backupSync.regionPlaceholder")}
                      onChange={(e) => patchSyncDraft({ region: e.target.value })}
                    />
                  </>
                )}

                <Label htmlFor="sync-remote-path">{t("settings.backupSync.remotePath")}</Label>
                <Input
                  id="sync-remote-path"
                  data-testid="sync-remote-path"
                  value={remotePath}
                  placeholder={t("settings.backupSync.remotePathPlaceholder")}
                  onChange={(e) => patchSyncDraft({ remotePath: e.target.value })}
                />

                {provider === "webdav" && (
                  <>
                    <Label htmlFor="sync-auth-mode">{t("settings.backupSync.authMode")}</Label>
                    <Select
                      id="sync-auth-mode"
                      data-testid="sync-auth-mode"
                      value={authMode}
                      onChange={(e) =>
                        patchSyncDraft({ authMode: e.target.value as WebDavAuthMode })
                      }
                    >
                      <option value="basic">{t("settings.backupSync.authModes.basic")}</option>
                      <option value="bearer">{t("settings.backupSync.authModes.bearer")}</option>
                    </Select>

                    {authMode === "basic" && (
                      <>
                        <Label htmlFor="sync-username">{t("settings.backupSync.username")}</Label>
                        <Input
                          id="sync-username"
                          data-testid="sync-username"
                          value={username}
                          placeholder={t("settings.backupSync.usernamePlaceholder")}
                          onChange={(e) => patchSyncDraft({ username: e.target.value })}
                        />
                      </>
                    )}
                  </>
                )}

                {provider === "s3" && (
                  <>
                    <Label htmlFor="sync-access-key-id">
                      {t("settings.backupSync.accessKeyId")}
                    </Label>
                    <Input
                      id="sync-access-key-id"
                      data-testid="sync-access-key-id"
                      value={accessKeyId}
                      placeholder={t("settings.backupSync.accessKeyIdPlaceholder")}
                      onChange={(e) => patchSyncDraft({ accessKeyId: e.target.value })}
                    />
                  </>
                )}

                <Label htmlFor="sync-secret-input">
                  {provider === "webdav"
                    ? t("settings.backupSync.secretLabelWebdav")
                    : t("settings.backupSync.secretLabelS3")}
                </Label>
                <div className="flex gap-2">
                  <Input
                    id="sync-secret-input"
                    data-testid="sync-secret-input"
                    type="password"
                    autoComplete="new-password"
                    value={secretInput}
                    placeholder={
                      hasSecret
                        ? t("settings.backupSync.secretSavedPlaceholder")
                        : t("settings.backupSync.secretEmptyPlaceholder")
                    }
                    onChange={(e) => setSecretInput(e.target.value)}
                  />
                  {hasSecret && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      data-testid="sync-clear-secret-btn"
                      disabled={savingSync}
                      onClick={() => void handleSaveSyncConfig(true)}
                    >
                      <Trash2 className="size-3.5" />
                      {t("settings.backupSync.clearSecret")}
                    </Button>
                  )}
                </div>
              </>
            )}
          </div>

          <div className="flex flex-wrap items-center gap-2.5">
            <Button
              type="button"
              data-testid="sync-save-config-btn"
              disabled={savingSync}
              onClick={() => void handleSaveSyncConfig(false)}
            >
              {savingSync ? (
                <Loader2 className="size-4 animate-spin" />
              ) : (
                <Save className="size-4" />
              )}
              {savingSync
                ? t("settings.backupSync.savingConfig")
                : t("settings.backupSync.saveConfigBtn")}
            </Button>

            {provider !== "disabled" && (
              <Button
                type="button"
                variant="outline"
                data-testid="sync-test-btn"
                disabled={testingConn}
                onClick={() => void handleTestConnection()}
              >
                {testingConn ? (
                  <Loader2 className="size-4 animate-spin" />
                ) : (
                  <PlugZap className="size-4" />
                )}
                {testingConn
                  ? t("settings.backupSync.testingConnection")
                  : t("settings.backupSync.testConnectionBtn")}
              </Button>
            )}
          </div>

          {syncConfigNotice && (
            <div
              role="status"
              data-testid="sync-config-status"
              className="rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
            >
              {syncConfigNotice}
            </div>
          )}
          {syncConfigError && (
            <div
              role="alert"
              data-testid="sync-config-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {syncConfigError}
            </div>
          )}
          {testResult && (
            <div
              role="status"
              data-testid="sync-test-result"
              className="flex items-center gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
            >
              <CheckCircle2 className="size-4 shrink-0" />
              <span>
                {t("settings.backupSync.testConnectionOk", {
                  status: testResult.statusCode,
                  latency: testResult.latencyMs,
                  message: testResult.message,
                })}
              </span>
            </div>
          )}
          {testError && (
            <div
              role="alert"
              data-testid="sync-test-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {testError}
            </div>
          )}

          {/* Encrypted Push & Pull Sub-Panel */}
          {provider !== "disabled" && (
            <div className="space-y-4 border-t border-border pt-4">
              <div>
                <h4 className="text-sm font-semibold">{t("settings.backupSync.transferTitle")}</h4>
                <p className="mt-0.5 text-xs text-muted-foreground">
                  {t("settings.backupSync.transferDesc")}
                </p>
              </div>

              <div className="grid gap-4 @min-[640px]/workspace:grid-cols-[200px_minmax(0,1fr)] @min-[640px]/workspace:items-center">
                <Label htmlFor="sync-passphrase-input">
                  {t("settings.backupSync.syncPassphrase")}
                </Label>
                <Input
                  id="sync-passphrase-input"
                  data-testid="sync-passphrase-input"
                  type="password"
                  autoComplete="current-password"
                  value={syncPassphrase}
                  placeholder={t("settings.backupSync.syncPassphrasePlaceholder")}
                  onChange={(e) => setSyncPassphrase(e.target.value)}
                />
              </div>

              <label className="flex cursor-pointer items-center gap-2 text-xs">
                <input
                  type="checkbox"
                  data-testid="sync-include-wallpapers"
                  checked={syncIncludeWallpapers}
                  onChange={(e) => setSyncIncludeWallpapers(e.target.checked)}
                  className="size-4 rounded border-border accent-primary"
                />
                <span>{t("settings.backupSync.includeWallpapers")}</span>
              </label>

              <div className="flex flex-wrap items-center gap-2.5">
                <Button
                  type="button"
                  data-testid="sync-push-btn"
                  disabled={pushing || pullInspecting || restoring}
                  onClick={() => void handlePushSnapshot()}
                >
                  {pushing ? (
                    <Loader2 className="size-4 animate-spin" />
                  ) : (
                    <CloudUpload className="size-4" />
                  )}
                  {pushing
                    ? t("settings.backupSync.pushing")
                    : t("settings.backupSync.pushBtn")}
                </Button>

                <Button
                  type="button"
                  variant="outline"
                  data-testid="sync-pull-inspect-btn"
                  disabled={pushing || pullInspecting || restoring}
                  onClick={() => void handleInspectRemoteSnapshot()}
                >
                  {pullInspecting ? (
                    <Loader2 className="size-4 animate-spin" />
                  ) : (
                    <CloudDownload className="size-4" />
                  )}
                  {pullInspecting
                    ? t("settings.backupSync.pullingInspect")
                    : t("settings.backupSync.pullInspectBtn")}
                </Button>

                {remotePreview && (
                  <Button
                    type="button"
                    variant="destructive"
                    data-testid="sync-pull-restore-btn"
                    disabled={restoring}
                    onClick={() => openRestoreConfirmModal("remote")}
                  >
                    <RotateCcw className="size-4" />
                    {t("settings.backupSync.pullRestoreBtn")}
                  </Button>
                )}
              </div>

              {remotePreview?.conflictDetected && (
                <div
                  role="alert"
                  data-testid="sync-conflict-banner"
                  className="flex items-start gap-2 rounded-lg border border-amber-500/50 bg-amber-500/10 p-3 text-xs text-amber-800 dark:text-amber-300"
                >
                  <AlertTriangle className="mt-0.5 size-4 shrink-0" />
                  <div>
                    <div className="font-semibold">
                      {t("settings.backupSync.conflictBannerTitle")}
                    </div>
                    {remotePreview.conflictReason && (
                      <p className="mt-0.5">{remotePreview.conflictReason}</p>
                    )}
                  </div>
                </div>
              )}

              {remotePreview && (
                <ManifestSummaryBox
                  manifest={remotePreview.manifest}
                  title={t("settings.backupSync.remotePreviewTitle")}
                  testId="sync-remote-preview"
                />
              )}

              {transferSuccess && (
                <div
                  role="status"
                  data-testid="sync-transfer-success"
                  className="flex items-start gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
                >
                  <CheckCircle2 className="mt-0.5 size-4 shrink-0" />
                  <span className="break-all">{transferSuccess}</span>
                </div>
              )}
              {transferError && (
                <div
                  role="alert"
                  data-testid="sync-transfer-error"
                  className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
                >
                  {transferError}
                </div>
              )}
            </div>
          )}

          {/* Device & Sync Timestamps Footer */}
          {cfg && (
            <div className="grid gap-2 rounded-lg border border-border bg-muted/20 p-3 text-xs @min-[640px]/workspace:grid-cols-3">
              <div>
                <span className="block text-muted-foreground">
                  {t("settings.backupSync.deviceIdLabel")}
                </span>
                <code className="break-all text-[11px]">{cfg.deviceId}</code>
              </div>
              <div>
                <span className="block text-muted-foreground">
                  {t("settings.backupSync.lastPushedLabel")}
                </span>
                <span className="font-mono text-[11px]">
                  {cfg.lastPushedAt ?? t("settings.backupSync.neverSynced")}
                </span>
              </div>
              <div>
                <span className="block text-muted-foreground">
                  {t("settings.backupSync.lastPulledLabel")}
                </span>
                <span className="font-mono text-[11px]">
                  {cfg.lastPulledAt ?? t("settings.backupSync.neverSynced")}
                </span>
              </div>
            </div>
          )}
        </CardContent>
      </Card>

      {/* Double-Confirm Workspace Restore Modal */}
      {restoreModalMode && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/55 p-4 backdrop-blur-sm"
          role="dialog"
          aria-modal="true"
          aria-labelledby="restore-confirm-title"
          data-testid="backup-restore-modal"
        >
          <div className="w-full max-w-md space-y-4 rounded-2xl border border-border bg-background p-5 shadow-2xl">
            <div className="flex items-start gap-2.5">
              <ShieldAlert className="mt-0.5 size-5 shrink-0 text-destructive" />
              <div className="space-y-1">
                <h3 id="restore-confirm-title" className="text-base font-semibold">
                  {t("settings.backupSync.restoreConfirmTitle")}
                </h3>
                <p className="text-xs leading-relaxed text-muted-foreground">
                  {t("settings.backupSync.restoreConfirmWarn")}
                </p>
              </div>
            </div>

            <label className="flex cursor-pointer items-start gap-2 rounded-lg border border-border bg-muted/30 p-3 text-xs">
              <input
                type="checkbox"
                data-testid="backup-restore-ack-checkbox"
                checked={restoreAckChecked}
                onChange={(e) => setRestoreAckChecked(e.target.checked)}
                className="mt-0.5 size-4 rounded border-border accent-destructive"
              />
              <span>{t("settings.backupSync.restoreConfirmCheck")}</span>
            </label>

            <div className="space-y-1.5">
              <Label htmlFor="backup-restore-keyword">
                {t("settings.backupSync.restoreConfirmTypeLabel")}
              </Label>
              <Input
                id="backup-restore-keyword"
                data-testid="backup-restore-keyword-input"
                value={restoreKeyword}
                placeholder={confirmKeywordExpected}
                onChange={(e) => setRestoreKeyword(e.target.value)}
              />
            </div>

            <div className="flex justify-end gap-2 pt-1">
              <Button
                type="button"
                variant="outline"
                data-testid="backup-restore-cancel-btn"
                disabled={restoring}
                onClick={closeRestoreConfirmModal}
              >
                {t("settings.backupSync.restoreCancel")}
              </Button>
              <Button
                type="button"
                variant="destructive"
                data-testid="backup-restore-confirm-btn"
                disabled={!canSubmitRestore}
                onClick={() => void handleConfirmedRestore()}
              >
                {restoring ? (
                  <Loader2 className="size-4 animate-spin" />
                ) : (
                  <RotateCcw className="size-4" />
                )}
                {restoring
                  ? t("settings.backupSync.restoring")
                  : t("settings.backupSync.restoreConfirmBtn")}
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
