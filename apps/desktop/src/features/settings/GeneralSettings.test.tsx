import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { open, save } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { OPEN_ONBOARDING_EVENT } from "@/features/onboarding/OnboardingModal";
import i18n from "@/i18n";
import type { AppSettings, ExportToolsStatus } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { AboutSettings } from "./AboutSettings";
import { GeneralSettings } from "./GeneralSettings";

describe("GeneralSettings", () => {
  afterEach(async () => {
    clearMocks();
    vi.clearAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("persists pandocPath and typstPath overrides and re-checks export tools", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "system",
      roles: {},
      pandocPath: null,
      typstPath: null,
    };
    let checkCount = 0;

    vi.mocked(open).mockResolvedValue("C:\\tools\\typst.exe");

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        const { settings: next } = args as { settings: AppSettings };
        settings = next;
        return undefined;
      }
      if (cmd === "export_check_tools") {
        checkCount += 1;
        const status: ExportToolsStatus = {
          pandocAvailable: Boolean(settings.pandocPath),
          pandocPath: settings.pandocPath ?? null,
          pandocVersion: settings.pandocPath ? "pandoc 3.10.1" : null,
          typstAvailable: Boolean(settings.typstPath),
          typstPath: settings.typstPath ?? null,
          typstVersion: settings.typstPath ? "typst 0.15.1" : null,
          fontsAvailable: true,
          cjkFonts: ["Noto Sans SC"],
        };
        return status;
      }
      return undefined;
    });

    renderWithProviders(<GeneralSettings />);

    const pandocInput = await screen.findByTestId("settings-pandoc-path");
    fireEvent.change(pandocInput, {
      target: { value: "C:\\Pandoc\\pandoc.exe" },
    });
    fireEvent.blur(pandocInput);

    await waitFor(() =>
      expect(settings.pandocPath).toBe("C:\\Pandoc\\pandoc.exe"),
    );

    fireEvent.click(screen.getByTestId("settings-typst-browse"));
    await waitFor(() =>
      expect(settings.typstPath).toBe("C:\\tools\\typst.exe"),
    );

    await waitFor(() =>
      expect(screen.getByTestId("settings-export-tools-status")).toHaveTextContent(
        "Pandoc 就绪",
      ),
    );
    expect(screen.getByTestId("settings-export-tools-status")).toHaveTextContent(
      "Typst 就绪",
    );

    const beforeRecheck = checkCount;
    fireEvent.click(screen.getByTestId("settings-check-export-tools"));
    await waitFor(() => expect(checkCount).toBeGreaterThan(beforeRecheck));

    fireEvent.click(screen.getByTestId("settings-pandoc-clear"));
    await waitFor(() => expect(settings.pandocPath).toBeNull());
  });

  it("localizes AboutSettings license and copyright strings in zh-CN and en-US", async () => {
    mockIPC((cmd) => {
      if (cmd === "app_info") return { version: "0.1.0", dataDir: "C:\\knowstar-data" };
      return undefined;
    });

    renderWithProviders(<AboutSettings />);
    expect(await screen.findByText("开源许可：AGPL-3.0")).toBeInTheDocument();
    expect(screen.getByText("© KnowStar 贡献者")).toBeInTheDocument();

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(screen.getByText("License: AGPL-3.0")).toBeInTheDocument();
    expect(screen.getByText("© KnowStar contributors")).toBeInTheDocument();
  });

  it("exports diagnostics bundle, checks updates with unconfigured fallback, and dispatches reopen onboarding event", async () => {
    const settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
      onboardingCompleted: true,
    };
    const diagCalls: string[] = [];
    vi.mocked(save).mockResolvedValue("C:\\exports\\knowstar-diagnostics.zip");

    const openedUrls: string[] = [];
    let installCalled = false;
    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "export_check_tools") {
        return {
          pandocAvailable: true,
          pandocPath: "pandoc",
          pandocVersion: "3.1",
          typstAvailable: true,
          typstPath: "typst",
          typstVersion: "0.11",
          fontsAvailable: true,
          cjkFonts: ["Noto Sans SC"],
        };
      }
      if (cmd === "diagnostics_export_bundle") {
        const out = String((args as { outputPath: string }).outputPath);
        diagCalls.push(out);
        return {
          outputPath: out,
          bytesWritten: 4096,
          logFileCount: 2,
          crashLogCount: 1,
        };
      }
      if (cmd === "app_check_update") {
        return {
          status: "unconfigured",
          currentVersion: "0.1.0",
          latestVersion: null,
          notes: null,
          message: "Online updates are not enabled in this build",
        };
      }
      if (cmd === "app_install_update") {
        installCalled = true;
        throw new Error("app_install_update must never be called when unconfigured");
      }
      if (cmd === "plugin:opener|open_url") {
        openedUrls.push(String((args as { url: string }).url));
        return null;
      }
      return undefined;
    });

    const reopenListener = vi.fn();
    window.addEventListener(OPEN_ONBOARDING_EVENT, reopenListener);

    renderWithProviders(<GeneralSettings />);

    fireEvent.click(await screen.findByTestId("settings-reopen-onboarding"));
    expect(reopenListener).toHaveBeenCalledTimes(1);
    window.removeEventListener(OPEN_ONBOARDING_EVENT, reopenListener);

    fireEvent.click(screen.getByTestId("settings-export-diagnostics"));
    await waitFor(() => expect(diagCalls).toEqual(["C:\\exports\\knowstar-diagnostics.zip"]));
    expect(await screen.findByTestId("settings-diagnostics-success")).toHaveTextContent(
      "C:\\exports\\knowstar-diagnostics.zip",
    );

    fireEvent.click(screen.getByTestId("settings-check-updates"));
    expect(await screen.findByTestId("settings-update-status")).toHaveTextContent(
      "当前构建未启用在线更新",
    );
    expect(screen.queryByTestId("settings-install-update")).not.toBeInTheDocument();
    expect(screen.getByTestId("settings-open-release")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("settings-open-release"));
    await waitFor(() =>
      expect(openedUrls).toEqual(["https://github.com/zhaoxc857/Knowstar/releases"]),
    );
    expect(installCalled).toBe(false);

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(screen.getByTestId("settings-update-status")).toHaveTextContent(
      "Online updates are not enabled in this build",
    );
  });

  it("renders manual GitHub release notice without in-app install button in GeneralSettings (zh-CN & en-US)", async () => {
    const settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
      onboardingCompleted: true,
    };
    const openedUrls: string[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "export_check_tools") {
        return {
          pandocAvailable: true,
          pandocPath: "pandoc",
          pandocVersion: "3.1",
          typstAvailable: true,
          typstPath: "typst",
          typstVersion: "0.11",
          fontsAvailable: true,
          cjkFonts: ["Noto Sans SC"],
        };
      }
      if (cmd === "app_check_update") {
        return {
          status: "available",
          currentVersion: "0.6.0",
          latestVersion: "0.6.1",
          notes: "Manual release notes",
          message: null,
          releaseUrl: "https://github.com/other/repo/releases/tag/v0.6.1",
          assetName: "KnowStar_0.6.1_x64-setup.exe",
          assetSize: 100 * 1024 * 1024,
          updateMode: "github_release",
        };
      }
      if (cmd === "plugin:opener|open_url") {
        openedUrls.push(String((args as { url: string }).url));
        return null;
      }
      return undefined;
    });

    renderWithProviders(<GeneralSettings />);

    fireEvent.click(await screen.findByTestId("settings-check-updates"));
    const status = await screen.findByTestId("settings-update-status");
    expect(status).toHaveTextContent("手动下载");
    expect(status).toHaveTextContent(
      "当前构建未启用应用内签名安装，请前往 GitHub 发布页手动下载安装包。",
    );
    expect(screen.queryByTestId("settings-install-update")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("settings-open-release"));
    await waitFor(() =>
      expect(openedUrls).toEqual(["https://github.com/zhaoxc857/Knowstar/releases"]),
    );

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(screen.getByTestId("settings-update-status")).toHaveTextContent("Manual Download");
    expect(screen.getByTestId("settings-update-status")).toHaveTextContent(
      "In-app installation is disabled without a verified signature channel. Open GitHub Releases to download manually.",
    );
  });

  it("persists Obsidian Vault, assets folder, and Zotero data directory overrides", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "system",
      roles: {},
      pandocPath: null,
      typstPath: null,
      obsidianVaultPath: null,
      obsidianAssetsDir: null,
      zoteroDataDir: null,
    };

    vi.mocked(open).mockResolvedValue("C:\\Users\\alice\\Zotero");

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        settings = (args as { settings: AppSettings }).settings;
        return undefined;
      }
      if (cmd === "export_check_tools") {
        return {
          pandocAvailable: true,
          pandocPath: "pandoc",
          pandocVersion: "3.1",
          typstAvailable: true,
          typstPath: "typst",
          typstVersion: "0.11",
          fontsAvailable: true,
          cjkFonts: ["Noto Sans SC"],
        };
      }
      return undefined;
    });

    renderWithProviders(<GeneralSettings />);

    const vaultInput = await screen.findByTestId("settings-obsidian-vault-path");
    fireEvent.change(vaultInput, { target: { value: "D:\\Vaults\\Study" } });
    fireEvent.blur(vaultInput);
    await waitFor(() => expect(settings.obsidianVaultPath).toBe("D:\\Vaults\\Study"));

    const assetsInput = screen.getByTestId("settings-obsidian-assets-dir");
    fireEvent.change(assetsInput, { target: { value: "attachments/knowstar" } });
    fireEvent.blur(assetsInput);
    await waitFor(() => expect(settings.obsidianAssetsDir).toBe("attachments/knowstar"));

    fireEvent.click(screen.getByTestId("settings-zotero-dir-browse"));
    await waitFor(() => expect(settings.zoteroDataDir).toBe("C:\\Users\\alice\\Zotero"));

    fireEvent.click(await screen.findByTestId("settings-obsidian-vault-clear"));
    await waitFor(() => expect(settings.obsidianVaultPath).toBeNull());
  });

  it("surfaces Lite-build missing offline models banner with live progress bar and error retry", async () => {
    const settings: AppSettings = {
      uiLang: "en-US",
      outputLang: null,
      theme: "system",
      roles: {},
      pandocPath: null,
      typstPath: null,
    };
    let modelsReady = false;
    let attempts = 0;
    let emitProgress: ((ev: { id: number; stage: string; done: number; total: number }) => void) | null = null;
    let finishDownload: (() => void) | null = null;

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "export_check_tools") {
        return {
          pandocAvailable: true,
          pandocPath: "pandoc",
          pandocVersion: "3.1",
          typstAvailable: true,
          typstPath: "typst",
          typstVersion: "0.11",
          fontsAvailable: true,
          cjkFonts: ["Noto Sans SC"],
        };
      }
      if (cmd === "sidecar_ping") {
        return {
          version: "0.1.0",
          python: "3.12.14",
          modelsDir: "C:\\knowstar\\models",
          bgeM3Ready: modelsReady,
          rapidocrReady: modelsReady,
        };
      }
      if (cmd === "sidecar_download_models") {
        attempts += 1;
        const onEvent = (args as { onEvent?: { onmessage?: (ev: { id: number; stage: string; done: number; total: number }) => void } }).onEvent;
        if (attempts === 1) {
          throw { code: "network", message: "Upstream timed out" };
        }
        return new Promise((resolve) => {
          emitProgress = (ev) => onEvent?.onmessage?.(ev);
          finishDownload = () => {
            modelsReady = true;
            resolve({
              modelsDir: "C:\\knowstar\\models",
              only: "all",
              bgeM3Ready: true,
              rapidocrReady: true,
              files: ["bge-m3/model_int8.onnx", "rapidocr/ch_PP-OCRv4_det_mobile.onnx"],
            });
          };
        });
      }
      return undefined;
    });

    renderWithProviders(<GeneralSettings />);

    // Lite banner & 1-click ~580 MB download CTA appear when sidecar reports missing models
    expect(await screen.findByTestId("settings-models-lite-banner")).toHaveTextContent(
      "Lite build detected",
    );
    expect(screen.getByTestId("settings-download-models")).toHaveTextContent(
      "Download Offline AI Models (~580 MB)",
    );

    // First attempt fails -> shows error + retry button
    fireEvent.click(screen.getByTestId("settings-download-models"));
    expect(await screen.findByTestId("settings-models-error")).toHaveTextContent(
      "Upstream timed out",
    );

    // Retry -> renders live progress bar and finishes cleanly
    fireEvent.click(screen.getByTestId("settings-models-retry-btn"));
    const progressBar = await screen.findByTestId("settings-models-progress-bar");
    expect(progressBar).toHaveAttribute("aria-valuenow", "0");

    await waitFor(() => expect(emitProgress).not.toBeNull());
    act(() => {
      emitProgress?.({ id: 1, stage: "download_models", done: 72, total: 100 });
    });
    expect(screen.getByTestId("settings-models-progress-bar")).toHaveAttribute(
      "aria-valuenow",
      "72",
    );

    await act(async () => {
      finishDownload?.();
    });
    expect(await screen.findByTestId("settings-models-success")).toHaveTextContent(
      "C:\\knowstar\\models",
    );
    await waitFor(() => {
      expect(screen.queryByTestId("settings-models-lite-banner")).not.toBeInTheDocument();
    });
    expect(attempts).toBe(2);
  });

  it("explains a busy export tool in Chinese and clears the error after a healthy recheck", async () => {
    let status: ExportToolsStatus = {
      pandocAvailable: true,
      pandocPath: "C:\\tools\\pandoc.exe",
      pandocVersion: "pandoc 3.10.1",
      typstAvailable: false,
      typstPath: null,
      typstVersion: null,
      fontsAvailable: true,
      cjkFonts: [],
    };
    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "system", roles: {} };
      }
      if (cmd === "export_check_tools") return status;
      if (cmd === "export_download_tools") {
        throw { code: "export_tool_busy", message: "typst (os error 32)" };
      }
      return undefined;
    });

    renderWithProviders(<GeneralSettings />);
    fireEvent.click(await screen.findByTestId("settings-download-export-tools"));
    const alert = await screen.findByTestId("settings-export-tools-error");
    expect.soft(alert).toHaveTextContent("关闭正在使用导出组件的程序");
    expect.soft(alert).toHaveTextContent("写入权限");
    expect.soft(alert).not.toHaveTextContent("os error");
    expect(screen.getByTestId("settings-retry-export-tools-download")).toBeEnabled();

    status = {
      ...status,
      typstAvailable: true,
      typstPath: "C:\\tools\\typst.exe",
      typstVersion: "typst 0.15.1",
    };
    fireEvent.click(screen.getByTestId("settings-check-export-tools"));
    await screen.findByText("Typst 就绪");
    expect(screen.queryByTestId("settings-export-tools-error")).not.toBeInTheDocument();
    expect(screen.queryByTestId("settings-retry-export-tools-download")).not.toBeInTheDocument();
  });

  it("downloads missing export toolchain from GeneralSettings with progress, cancel, retry, and status refresh", async () => {
    const settings: AppSettings = {
      uiLang: "en-US",
      outputLang: null,
      theme: "system",
      roles: {},
      pandocPath: null,
      typstPath: null,
    };
    let toolsStatus: ExportToolsStatus = {
      pandocAvailable: true,
      pandocPath: "C:\\AppData\\KnowStar\\binaries\\pandoc.exe",
      pandocVersion: "pandoc 3.10.1",
      typstAvailable: false,
      typstPath: null,
      typstVersion: null,
      fontsAvailable: true,
      cjkFonts: ["Noto Sans SC"],
    };

    let attempts = 0;
    let cancelCalls = 0;
    const requestedTools: Array<string[] | null> = [];
    let emitProgress:
      | ((ev: {
          tool: string;
          stage: string;
          downloadedBytes: number;
          totalBytes: number | null;
          percent: number;
        }) => void)
      | null = null;
    let finishDownload: (() => void) | null = null;
    let rejectDownload: ((err: unknown) => void) | null = null;

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "export_check_tools") return toolsStatus;
      if (cmd === "export_cancel_download") {
        cancelCalls += 1;
        rejectDownload?.({ code: "cancelled", message: "Download cancelled" });
        return true;
      }
      if (cmd === "export_download_tools") {
        attempts += 1;
        const payload = args as {
          tools?: string[] | null;
          onEvent?: {
            onmessage?: (ev: {
              tool: string;
              stage: string;
              downloadedBytes: number;
              totalBytes: number | null;
              percent: number;
            }) => void;
          };
        };
        requestedTools.push(payload.tools ?? null);
        if (attempts === 1) {
          throw { code: "invalid_input", message: "SHA-256 mismatch for typst" };
        }
        return new Promise((resolve, reject) => {
          emitProgress = (ev) => payload.onEvent?.onmessage?.(ev);
          rejectDownload = reject;
          finishDownload = () => {
            toolsStatus = {
              ...toolsStatus,
              typstAvailable: true,
              typstPath: "C:\\AppData\\KnowStar\\binaries\\typst.exe",
              typstVersion: "typst 0.15.1",
            };
            resolve(toolsStatus);
          };
        });
      }
      return undefined;
    });

    renderWithProviders(<GeneralSettings />);

    const downloadBtn = await screen.findByTestId("settings-download-export-tools");
    expect(downloadBtn).toHaveTextContent("Download Missing Export Tools");

    // Attempt 1 fails with SHA-256 error -> shows error + Retry button
    fireEvent.click(downloadBtn);
    expect(await screen.findByTestId("settings-export-tools-error")).toHaveTextContent(
      "SHA-256 mismatch for typst",
    );
    expect(requestedTools[0]).toEqual(["typst"]);

    // Attempt 2 via Retry -> progress bar updates -> user cancels
    fireEvent.click(screen.getByTestId("settings-retry-export-tools-download"));
    const bar = await screen.findByTestId("settings-export-tools-progress");
    expect(bar).toHaveAttribute("aria-valuenow", "0");

    await waitFor(() => expect(emitProgress).not.toBeNull());
    act(() => {
      emitProgress?.({
        tool: "typst",
        stage: "downloading",
        downloadedBytes: 11 * 1024 * 1024,
        totalBytes: 22 * 1024 * 1024,
        percent: 50,
      });
    });
    expect(screen.getByTestId("settings-export-tools-progress")).toHaveAttribute(
      "aria-valuenow",
      "50",
    );

    fireEvent.click(screen.getByTestId("settings-cancel-export-tools-download"));
    await waitFor(() => expect(cancelCalls).toBe(1));
    await waitFor(() =>
      expect(
        screen.queryByTestId("settings-export-tools-progress"),
      ).not.toBeInTheDocument(),
    );

    // Attempt 3 -> completes cleanly and removes missing-tools CTA
    fireEvent.click(screen.getByTestId("settings-download-export-tools"));
    await screen.findByTestId("settings-export-tools-progress");
    await act(async () => {
      finishDownload?.();
    });

    expect(await screen.findByTestId("settings-export-tools-success")).toHaveTextContent(
      "Export tools installed and ready.",
    );
    await waitFor(() => {
      expect(
        screen.queryByTestId("settings-download-export-tools"),
      ).not.toBeInTheDocument();
    });
    expect(screen.getByTestId("settings-export-tools-status")).toHaveTextContent(
      "Typst ready",
    );
  });
});
