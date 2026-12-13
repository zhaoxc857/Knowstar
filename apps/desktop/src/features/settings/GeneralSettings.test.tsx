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

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(screen.getByTestId("settings-update-status")).toHaveTextContent(
      "Online updates are not enabled in this build",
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
});
