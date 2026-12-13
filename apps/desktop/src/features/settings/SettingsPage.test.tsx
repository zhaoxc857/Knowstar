import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import i18n from "@/i18n";
import { renderWithProviders } from "@/test/testUtils";
import { SettingsPage } from "./SettingsPage";

describe("SettingsPage", () => {
  afterEach(async () => {
    clearMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("renders the Backup & Sync settings tab and switches to it", async () => {
    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return {
          uiLang: "zh-CN",
          outputLang: null,
          theme: "system",
          roles: {},
        };
      }
      if (cmd === "appearance_get") {
        return {
          themePreset: "ios26-frost",
          wallpaperKind: "builtin",
          wallpaperId: "aurora-indigo",
          wallpaperFit: "cover",
          glassOpacity: 72,
          glassBlurPx: 18,
          glassSaturatePct: 140,
          wallpaperDim: 16,
          wallpaperBlurPx: 0,
          accentColor: null,
          highContrastText: false,
          reducedTransparency: false,
        };
      }
      if (cmd === "export_check_tools") {
        return {
          pandocAvailable: false,
          pandocPath: null,
          pandocVersion: null,
          typstAvailable: false,
          typstPath: null,
          typstVersion: null,
          fontsAvailable: true,
          cjkFonts: [],
        };
      }
      if (cmd === "sync_config_get") {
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
          deviceId: "ks-dev-1",
          lastPushedAt: null,
          lastPulledAt: null,
          lastRemoteDeviceId: null,
          lastRemoteCreatedAt: null,
        };
      }
      return undefined;
    });

    renderWithProviders(<SettingsPage />, { route: "/settings", path: "/settings" });

    const tabBtn = await screen.findByRole("button", { name: "备份与同步" });
    fireEvent.click(tabBtn);

    expect(await screen.findByTestId("backup-export-card")).toBeInTheDocument();
    expect(screen.getByTestId("backup-restore-card")).toBeInTheDocument();
    expect(screen.getByTestId("remote-sync-card")).toBeInTheDocument();

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(screen.getByRole("button", { name: "Backup & Sync" })).toBeInTheDocument();
  });
});
