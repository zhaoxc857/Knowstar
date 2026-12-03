import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { open } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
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
});
