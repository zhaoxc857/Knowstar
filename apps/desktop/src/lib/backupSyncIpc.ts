/**
 * Typed Tauri IPC wrappers for KnowStar P1-4 Encrypted Workspace Backup (.ksbackup)
 * and Personal WebDAV / S3-Compatible Remote Sync.
 * Keep in sync with `src-tauri/src/backup/`.
 */
import { invokeCommand as invoke } from "@/lib/ipc";

export interface BackupFileEntry {
  relPath: string;
  sha256: string;
  bytes: number;
}

export interface BackupManifest {
  formatVersion: number;
  appVersion: string;
  schemaVersion: number;
  createdAt: string;
  deviceId: string;
  includeWallpapers: boolean;
  totalBytes: number;
  files: BackupFileEntry[];
}

export interface BackupExportResult {
  outputPath: string;
  bytesWritten: number;
  fileCount: number;
  manifest: BackupManifest;
}

export interface BackupRestoreResult {
  restoredFiles: number;
  safetyBackupPath: string;
  restoredAt: string;
  manifest: BackupManifest;
}

export type RemoteSyncProvider = "disabled" | "webdav" | "s3";

export type WebDavAuthMode = "basic" | "bearer";

export interface RemoteSyncConfigView {
  provider: RemoteSyncProvider;
  endpointUrl: string;
  remotePath: string;
  username: string;
  authMode: WebDavAuthMode;
  bucket: string;
  region: string;
  accessKeyId: string;
  hasSecret: boolean;
  deviceId: string;
  lastPushedAt: string | null;
  lastPulledAt: string | null;
  lastRemoteDeviceId: string | null;
  lastRemoteCreatedAt: string | null;
}

export interface RemoteSyncConfigInput {
  provider: RemoteSyncProvider;
  endpointUrl?: string;
  remotePath?: string;
  username?: string;
  authMode?: WebDavAuthMode;
  bucket?: string;
  region?: string;
  accessKeyId?: string;
  /** Omit or leave empty to keep existing OS Keychain secret */
  secret?: string | null;
  clearSecret?: boolean | null;
}

export interface RemoteSyncTestResult {
  ok: boolean;
  provider: RemoteSyncProvider;
  statusCode: number;
  latencyMs: number;
  message: string;
}

export interface RemoteSyncTransferResult {
  direction: "push" | "pull" | string;
  dryRun: boolean;
  applied: boolean;
  bytesTransferred: number;
  remoteLocation: string;
  localDeviceId: string;
  remoteDeviceId: string;
  conflictDetected: boolean;
  conflictReason: string | null;
  safetyBackupPath: string | null;
  manifest: BackupManifest;
}

export const backupSyncApi = {
  exportSnapshot: (outputPath: string, password: string, includeWallpapers: boolean) =>
    invoke<BackupExportResult>("backup_export_snapshot", {
      outputPath,
      password,
      includeWallpapers,
    }),

  inspectSnapshot: (inputPath: string, password: string) =>
    invoke<BackupManifest>("backup_inspect_snapshot", {
      inputPath,
      password,
    }),

  restoreSnapshot: (inputPath: string, password: string) =>
    invoke<BackupRestoreResult>("backup_restore_snapshot", {
      inputPath,
      password,
    }),

  syncConfigGet: () => invoke<RemoteSyncConfigView>("sync_config_get"),

  syncConfigSet: (input: RemoteSyncConfigInput) =>
    invoke<RemoteSyncConfigView>("sync_config_set", { input }),

  syncTestConnection: () => invoke<RemoteSyncTestResult>("sync_test_connection"),

  syncPushSnapshot: (passphrase: string, includeWallpapers: boolean) =>
    invoke<RemoteSyncTransferResult>("sync_push_snapshot", {
      passphrase,
      includeWallpapers,
    }),

  syncPullSnapshot: (passphrase: string, dryRun: boolean) =>
    invoke<RemoteSyncTransferResult>("sync_pull_snapshot", {
      passphrase,
      dryRun,
    }),
};
