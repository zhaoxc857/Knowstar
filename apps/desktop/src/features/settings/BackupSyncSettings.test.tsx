import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { open, save } from "@tauri-apps/plugin-dialog";
import { QueryClient, QueryClientProvider, QueryObserver } from "@tanstack/react-query";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { api, type Material } from "@/lib/ipc";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type {
  BackupExportResult,
  BackupManifest,
  BackupRestoreResult,
  RemoteSyncConfigInput,
  RemoteSyncConfigView,
  RemoteSyncTestResult,
  RemoteSyncTransferResult,
} from "@/lib/backupSyncIpc";
import { renderWithProviders } from "@/test/testUtils";
import { BackupSyncSettings } from "./BackupSyncSettings";

const SAMPLE_MANIFEST: BackupManifest = {
  formatVersion: 1,
  appVersion: "0.3.0",
  schemaVersion: 13,
  createdAt: "2026-12-13T05:00:00Z",
  deviceId: "ks-remote-device-99",
  includeWallpapers: true,
  totalBytes: 204800,
  files: [
    { relPath: "knowstar.db", sha256: "a".repeat(64), bytes: 102400 },
    { relPath: "materials/lecture.pdf", sha256: "b".repeat(64), bytes: 102400 },
  ],
};

function makeInitialSyncConfig(
  overrides: Partial<RemoteSyncConfigView> = {},
): RemoteSyncConfigView {
  return {
    provider: "disabled",
    endpointUrl: "",
    remotePath: "knowstar-workspace.ksbackup",
    username: "",
    authMode: "basic",
    bucket: "",
    region: "auto",
    accessKeyId: "",
    hasSecret: false,
    deviceId: "ks-local-device-01",
    lastPushedAt: null,
    lastPulledAt: null,
    lastRemoteDeviceId: null,
    lastRemoteCreatedAt: null,
    ...overrides,
  };
}

describe("BackupSyncSettings", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    vi.clearAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("validates passphrase confirmation and exports an encrypted .ksbackup snapshot", async () => {
    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    const exportCalls: Array<{
      outputPath: string;
      password: string;
      includeWallpapers: boolean;
    }> = [];

    vi.mocked(save).mockResolvedValue("C:\\Backups\\my-workspace.ksbackup");

    mockIPC((cmd, args) => {
      if (cmd === "sync_config_get") return makeInitialSyncConfig();
      if (cmd === "backup_export_snapshot") {
        const a = args as {
          outputPath: string;
          password: string;
          includeWallpapers: boolean;
        };
        exportCalls.push(a);
        const res: BackupExportResult = {
          outputPath: a.outputPath,
          bytesWritten: 65536,
          fileCount: 2,
          manifest: SAMPLE_MANIFEST,
        };
        return res;
      }
      return undefined;
    });

    renderWithProviders(<BackupSyncSettings />);

    // Mismatched passphrases show inline validation error without opening dialog
    fireEvent.change(screen.getByTestId("backup-export-passphrase"), {
      target: { value: "pass-one" },
    });
    fireEvent.change(screen.getByTestId("backup-export-confirm"), {
      target: { value: "pass-two" },
    });
    fireEvent.click(screen.getByTestId("backup-export-btn"));
    expect(await screen.findByTestId("backup-export-error")).toHaveTextContent(
      "Passphrases do not match",
    );
    expect(exportCalls).toHaveLength(0);

    // Matching passphrase + include wallpapers exports cleanly
    fireEvent.change(screen.getByTestId("backup-export-confirm"), {
      target: { value: "pass-one" },
    });
    fireEvent.click(screen.getByTestId("backup-export-include-wallpapers"));
    fireEvent.click(screen.getByTestId("backup-export-btn"));

    await waitFor(() => expect(exportCalls).toHaveLength(1));
    // Keep the v1 default filename available for rollback on the same day.
    expect(save).toHaveBeenCalledWith(
      expect.objectContaining({ defaultPath: expect.stringMatching(/^knowstar-backup-v2-\d{8}\.ksbackup$/) }),
    );
    expect(screen.getByText(/v2.*0\.7\.0/)).toBeVisible();
    expect(exportCalls[0]).toEqual({
      outputPath: "C:\\Backups\\my-workspace.ksbackup",
      password: "pass-one",
      includeWallpapers: true,
    });
    expect(await screen.findByTestId("backup-export-success")).toHaveTextContent(
      "C:\\Backups\\my-workspace.ksbackup",
    );
  });

  it("inspects a .ksbackup manifest and requires double-confirm modal before restoring", async () => {
    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    let restoreCalled = 0;
    vi.mocked(open).mockResolvedValue("C:\\Backups\\snap.ksbackup");

    mockIPC((cmd, args) => {
      if (cmd === "sync_config_get") return makeInitialSyncConfig();
      if (cmd === "backup_inspect_snapshot") {
        const a = args as { inputPath: string; password: string };
        if (a.password === "bad") {
          throw { code: "backup_auth_failed", message: "wrong passphrase" };
        }
        return SAMPLE_MANIFEST;
      }
      if (cmd === "backup_restore_snapshot") {
        restoreCalled += 1;
        const res: BackupRestoreResult = {
          restoredFiles: 2,
          safetyBackupPath: "C:\\knowstar\\.restore-safety\\pre-restore-1",
          restoredAt: "2026-12-13T05:30:00Z",
          manifest: SAMPLE_MANIFEST,
        };
        return res;
      }
      return undefined;
    });

    renderWithProviders(<BackupSyncSettings />);

    fireEvent.click(screen.getByTestId("backup-inspect-browse"));
    await waitFor(() =>
      expect(screen.getByTestId("backup-inspect-path")).toHaveValue(
        "C:\\Backups\\snap.ksbackup",
      ),
    );

    // Wrong passphrase surfaces localized backup_auth_failed error
    fireEvent.change(screen.getByTestId("backup-inspect-passphrase"), {
      target: { value: "bad" },
    });
    fireEvent.click(screen.getByTestId("backup-inspect-btn"));
    expect(await screen.findByTestId("backup-restore-error")).toHaveTextContent(
      "Decryption failed",
    );

    // Correct passphrase previews manifest without mutating workspace
    fireEvent.change(screen.getByTestId("backup-inspect-passphrase"), {
      target: { value: "good-pass" },
    });
    fireEvent.click(screen.getByTestId("backup-inspect-btn"));

    const preview = await screen.findByTestId("backup-manifest-preview");
    expect(preview).toHaveTextContent("v13");
    expect(preview).toHaveTextContent("ks-remote-device-99");
    expect(restoreCalled).toBe(0);

    // Open double-confirm modal; confirm button stays disabled until BOTH checkbox + RESTORE keyword match
    fireEvent.click(screen.getByTestId("backup-open-restore-modal"));
    expect(screen.getByTestId("backup-restore-modal")).toBeInTheDocument();
    const confirmBtn = screen.getByTestId("backup-restore-confirm-btn");
    expect(confirmBtn).toBeDisabled();

    fireEvent.click(screen.getByTestId("backup-restore-ack-checkbox"));
    expect(confirmBtn).toBeDisabled();

    fireEvent.change(screen.getByTestId("backup-restore-keyword-input"), {
      target: { value: "RESTORE" },
    });
    expect(confirmBtn).not.toBeDisabled();

    fireEvent.click(confirmBtn);
    await waitFor(() => expect(restoreCalled).toBe(1));
    expect(await screen.findByTestId("backup-restore-success")).toHaveTextContent(
      "pre-restore-1",
    );
  });

  it("configures S3 remote sync, tests connection, pushes, inspects conflict, and pulls safely", async () => {
    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    let config = makeInitialSyncConfig();
    let savedInput: RemoteSyncConfigInput | null = null;
    const pullCalls: boolean[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "sync_config_get") return config;
      if (cmd === "sync_config_set") {
        const { input } = args as { input: RemoteSyncConfigInput };
        savedInput = input;
        config = {
          ...config,
          provider: input.provider,
          endpointUrl: input.endpointUrl ?? "",
          remotePath: input.remotePath ?? "knowstar-workspace.ksbackup",
          bucket: input.bucket ?? "",
          region: input.region ?? "auto",
          accessKeyId: input.accessKeyId ?? "",
          hasSecret: input.clearSecret ? false : Boolean(input.secret || config.hasSecret),
        };
        return config;
      }
      if (cmd === "sync_test_connection") {
        const res: RemoteSyncTestResult = {
          ok: true,
          provider: "s3",
          statusCode: 200,
          latencyMs: 42,
          message: "S3 bucket reachable",
        };
        return res;
      }
      if (cmd === "sync_push_snapshot") {
        const res: RemoteSyncTransferResult = {
          direction: "push",
          dryRun: false,
          applied: true,
          bytesTransferred: 98304,
          remoteLocation: "https://r2.example.com/my-bucket/knowstar-workspace.ksbackup",
          localDeviceId: "ks-local-device-01",
          remoteDeviceId: "ks-local-device-01",
          conflictDetected: false,
          conflictReason: null,
          safetyBackupPath: null,
          manifest: SAMPLE_MANIFEST,
        };
        return res;
      }
      if (cmd === "sync_pull_snapshot") {
        const { dryRun } = args as { passphrase: string; dryRun: boolean };
        pullCalls.push(dryRun);
        const res: RemoteSyncTransferResult = {
          direction: "pull",
          dryRun,
          applied: !dryRun,
          bytesTransferred: 98304,
          remoteLocation: "https://r2.example.com/my-bucket/knowstar-workspace.ksbackup",
          localDeviceId: "ks-local-device-01",
          remoteDeviceId: "ks-remote-device-99",
          conflictDetected: true,
          conflictReason: "Remote snapshot originates from another device (ks-remote-device-99)",
          safetyBackupPath: dryRun
            ? null
            : "C:\\knowstar\\.restore-safety\\pre-restore-remote",
          manifest: SAMPLE_MANIFEST,
        };
        return res;
      }
      return undefined;
    });

    renderWithProviders(<BackupSyncSettings />);

    // Select S3-compatible provider and fill config
    const providerSelect = await screen.findByTestId("sync-provider-select");
    fireEvent.change(providerSelect, { target: { value: "s3" } });

    fireEvent.change(screen.getByTestId("sync-endpoint-url"), {
      target: { value: "https://r2.example.com" },
    });
    fireEvent.change(screen.getByTestId("sync-bucket"), {
      target: { value: "my-bucket" },
    });
    fireEvent.change(screen.getByTestId("sync-region"), {
      target: { value: "auto" },
    });
    fireEvent.change(screen.getByTestId("sync-access-key-id"), {
      target: { value: "AKIA_TEST" },
    });
    fireEvent.change(screen.getByTestId("sync-secret-input"), {
      target: { value: "s3-secret-top" },
    });

    fireEvent.click(screen.getByTestId("sync-save-config-btn"));
    expect(await screen.findByTestId("sync-config-status")).toHaveTextContent(
      "Remote sync configuration saved",
    );
    expect(savedInput).not.toBeNull();
    expect(savedInput!.secret).toBe("s3-secret-top");

    // Secret input clears immediately after save & shows keychain placeholder
    expect(screen.getByTestId("sync-secret-input")).toHaveValue("");

    // Test connection
    fireEvent.click(screen.getByTestId("sync-test-btn"));
    expect(await screen.findByTestId("sync-test-result")).toHaveTextContent("HTTP 200");

    // Push encrypted snapshot
    fireEvent.change(screen.getByTestId("sync-passphrase-input"), {
      target: { value: "zero-knowledge-pass" },
    });
    fireEvent.click(screen.getByTestId("sync-push-btn"));
    expect(await screen.findByTestId("sync-transfer-success")).toHaveTextContent(
      "https://r2.example.com/my-bucket/knowstar-workspace.ksbackup",
    );

    // Dry-run remote pull surfaces cross-device conflict warning & preview
    fireEvent.click(screen.getByTestId("sync-pull-inspect-btn"));
    expect(await screen.findByTestId("sync-conflict-banner")).toHaveTextContent(
      "ks-remote-device-99",
    );
    expect(screen.getByTestId("sync-remote-preview")).toBeInTheDocument();
    expect(pullCalls).toEqual([true]);

    // Confirm remote pull restore via double-confirm modal
    fireEvent.click(screen.getByTestId("sync-pull-restore-btn"));
    fireEvent.click(screen.getByTestId("backup-restore-ack-checkbox"));
    fireEvent.change(screen.getByTestId("backup-restore-keyword-input"), {
      target: { value: "RESTORE" },
    });
    fireEvent.click(screen.getByTestId("backup-restore-confirm-btn"));

    await waitFor(() => expect(pullCalls).toEqual([true, false]));
    expect(await screen.findByTestId("sync-transfer-success")).toHaveTextContent(
      "pre-restore-remote",
    );
  });

  it("blocks restore while preparing or running imports, then discards stale batches and unfinished reads", async () => {
    await i18n.changeLanguage("en-US");
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const queue = materialImportQueue(client);
    let finishScan!: (paths: string[]) => void;
    let failImport!: (error: Error) => void;
    let finishRestore!: () => void;
    const scan = vi.spyOn(api, "materialScanPaths").mockImplementation(
      () => new Promise<string[]>((resolve) => { finishScan = resolve; }),
    );
    const materialImport = vi.spyOn(api, "materialImport").mockImplementation(
      () => new Promise<Material>((_, reject) => { failImport = reject; }),
    );
    const restore = vi.fn(() => new Promise<BackupRestoreResult>((resolve) => {
      finishRestore = () => resolve({
        restoredFiles: 2, safetyBackupPath: "safety", restoredAt: SAMPLE_MANIFEST.createdAt,
        manifest: SAMPLE_MANIFEST,
      });
    }));
    mockIPC((cmd) => {
      if (cmd === "sync_config_get") return makeInitialSyncConfig();
      if (cmd === "backup_inspect_snapshot") return SAMPLE_MANIFEST;
      if (cmd === "backup_restore_snapshot") return restore();
    });
    render(
      <QueryClientProvider client={client}>
        <MemoryRouter>
          <BackupSyncSettings />
          <MaterialImportPanel courseId="old-course" />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    fireEvent.change(screen.getByTestId("backup-inspect-path"), { target: { value: "snap.ksbackup" } });
    fireEvent.change(screen.getByTestId("backup-inspect-passphrase"), { target: { value: "good-pass" } });
    fireEvent.click(screen.getByTestId("backup-inspect-btn"));
    await screen.findByTestId("backup-manifest-preview");
    function confirmRestore() {
      fireEvent.click(screen.getByTestId("backup-open-restore-modal"));
      fireEvent.click(screen.getByTestId("backup-restore-ack-checkbox"));
      fireEvent.change(screen.getByTestId("backup-restore-keyword-input"), { target: { value: "RESTORE" } });
      fireEvent.click(screen.getByTestId("backup-restore-confirm-btn"));
    }

    const form = screen.getByTestId("import-browse-files-btn").closest("form")!;
    fireEvent.change(form.querySelector("input")!, { target: { value: "old.pdf" } });
    fireEvent.submit(form);
    expect(scan).toHaveBeenCalledTimes(1);
    confirmRestore();
    expect(screen.getByTestId("backup-restore-error")).toHaveTextContent(/active tasks/i);
    await act(async () => finishScan(["old.pdf"]));
    expect(materialImport).toHaveBeenCalledTimes(1);
    confirmRestore();
    expect(restore).not.toHaveBeenCalled();
    await act(async () => failImport(new Error("old import failed")));
    expect(queue.batches.getState()[0].failures).toHaveLength(1);

    client.setQueryData(["inactive"], "old");
    let finishRead!: (value: string) => void;
    const read = vi.fn().mockImplementationOnce(() => new Promise<string>((resolve) => {
      finishRead = resolve;
    })).mockResolvedValue("restored");
    const observer = new QueryObserver(client, { queryKey: ["unfinished"], queryFn: read });
    const unsubscribe = observer.subscribe(() => {});
    confirmRestore();
    await waitFor(() => expect(restore).toHaveBeenCalledTimes(1));
    expect(screen.getByTestId("import-browse-files-btn")).toBeDisabled();
    queue.retry(queue.batches.getState()[0].id);
    expect(materialImport).toHaveBeenCalledTimes(1);
    expect(queue.batches.getState()[0].failures).toHaveLength(1);
    await act(async () => finishRestore());
    await act(async () => finishRead("old"));
    expect(client.getQueryData(["unfinished"])).toBe("restored");
    expect(client.getQueryData(["inactive"])).toBeUndefined();
    expect(queue.batches.getState()).toEqual([]);
    expect(screen.queryByTestId("import-error")).toBeNull();
    expect(screen.getByTestId("import-browse-files-btn")).toBeEnabled();
    unsubscribe();
  });

  it("resets query cache only on applied restores and localizes backup_busy and backup_rollback_incomplete errors", async () => {
    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    vi.mocked(open).mockResolvedValue("C:\\Backups\\snap.ksbackup");
    let restoreAttempt = 0;

    mockIPC((cmd, args) => {
      if (cmd === "sync_config_get") {
        return makeInitialSyncConfig({
          provider: "s3",
          endpointUrl: "https://r2.example.com",
          bucket: "my-bucket",
          accessKeyId: "AKIA_TEST",
          hasSecret: true,
        });
      }
      if (cmd === "backup_inspect_snapshot") return SAMPLE_MANIFEST;
      if (cmd === "backup_restore_snapshot") {
        restoreAttempt += 1;
        if (restoreAttempt === 1) {
          throw {
            code: "backup_busy",
            message: "Timed out waiting for active workspace operations to finish",
          };
        }
        if (restoreAttempt === 2) {
          throw {
            code: "backup_rollback_incomplete",
            message: "Preserve C:\\knowstar\\.restore-safety\\pre-restore-9 before manual recovery",
          };
        }
        const res: BackupRestoreResult = {
          restoredFiles: 2,
          safetyBackupPath: "C:\\knowstar\\.restore-safety\\pre-restore-ok",
          restoredAt: "2026-12-25T10:00:00Z",
          manifest: SAMPLE_MANIFEST,
        };
        return res;
      }
      if (cmd === "sync_pull_snapshot") {
        const { dryRun } = args as { passphrase: string; dryRun: boolean };
        const res: RemoteSyncTransferResult = {
          direction: "pull",
          dryRun,
          applied: !dryRun,
          bytesTransferred: 1024,
          remoteLocation: "https://r2.example.com/my-bucket/knowstar-workspace.ksbackup",
          localDeviceId: "ks-local-device-01",
          remoteDeviceId: "ks-remote-device-99",
          conflictDetected: false,
          conflictReason: null,
          safetyBackupPath: dryRun ? null : "C:\\knowstar\\.restore-safety\\pre-restore-pull",
          manifest: SAMPLE_MANIFEST,
        };
        return res;
      }
      return undefined;
    });

    const resetSpy = vi.spyOn(QueryClient.prototype, "resetQueries");
    renderWithProviders(<BackupSyncSettings />);

    // Inspect local snapshot
    fireEvent.click(screen.getByTestId("backup-inspect-browse"));
    await waitFor(() =>
      expect(screen.getByTestId("backup-inspect-path")).toHaveValue("C:\\Backups\\snap.ksbackup"),
    );
    fireEvent.change(screen.getByTestId("backup-inspect-passphrase"), {
      target: { value: "good-pass" },
    });
    fireEvent.click(screen.getByTestId("backup-inspect-btn"));
    await screen.findByTestId("backup-manifest-preview");
    expect(resetSpy).not.toHaveBeenCalled();

    const submitLocalRestore = () => {
      fireEvent.click(screen.getByTestId("backup-open-restore-modal"));
      fireEvent.click(screen.getByTestId("backup-restore-ack-checkbox"));
      fireEvent.change(screen.getByTestId("backup-restore-keyword-input"), {
        target: { value: "RESTORE" },
      });
      fireEvent.click(screen.getByTestId("backup-restore-confirm-btn"));
    };

    // Busy and incomplete rollbacks retain the cache and give localized guidance.
    submitLocalRestore();
    const busyAlert = await screen.findByTestId("backup-restore-error");
    expect(busyAlert.textContent).not.toContain("Unknown error");
    expect(busyAlert).toHaveTextContent(/backup or restore operation is already in progress/i);
    expect(resetSpy).not.toHaveBeenCalled();

    submitLocalRestore();
    await waitFor(() => expect(restoreAttempt).toBe(2));
    const rollbackAlert = await screen.findByTestId("backup-restore-error");
    expect(rollbackAlert.textContent).not.toContain("Unknown error");
    expect(rollbackAlert).toHaveTextContent(/rollback could not complete/i);
    expect(rollbackAlert).toHaveTextContent(".restore-safety");
    expect(resetSpy).not.toHaveBeenCalled();

    // Successful local restores and applied remote pulls reset all queries.
    submitLocalRestore();
    await screen.findByTestId("backup-restore-success");
    expect(resetSpy).toHaveBeenCalledTimes(1);

    resetSpy.mockClear();
    await screen.findByTestId("sync-passphrase-input");
    fireEvent.change(screen.getByTestId("sync-passphrase-input"), {
      target: { value: "sync-pass" },
    });
    fireEvent.click(screen.getByTestId("sync-pull-inspect-btn"));
    await screen.findByTestId("sync-remote-preview");
    expect(resetSpy).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId("sync-pull-restore-btn"));
    fireEvent.click(screen.getByTestId("backup-restore-ack-checkbox"));
    fireEvent.change(screen.getByTestId("backup-restore-keyword-input"), {
      target: { value: "RESTORE" },
    });
    fireEvent.click(screen.getByTestId("backup-restore-confirm-btn"));
    await screen.findByTestId("sync-transfer-success");
    expect(resetSpy).toHaveBeenCalledTimes(1);
  });
});
