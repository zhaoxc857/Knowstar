import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AppShell } from "@/app/AppShell";
import i18n from "@/i18n";
import { api, type UpdateCheckResult, type UpdateProgressEvent } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { AppUpdateCard } from "./AppUpdateSection";

const GITHUB_AVAILABLE: UpdateCheckResult = {
  status: "available",
  currentVersion: "0.3.0",
  latestVersion: "0.3.4",
  notes: "## Highlights\n- In-app updater\n- Standalone Review Studio",
  message: "Update available from GitHub Releases",
  releaseUrl: "https://github.com/zhaoxc857/Knowstar/releases/tag/v0.3.4",
  assetName: "KnowStar_0.3.4_x64-setup.exe",
  assetSize: 608 * 1024 * 1024,
  installerPath: null,
  updateMode: "github_release",
};

describe("AppUpdateCard & AppShell startup update notifications", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("checks for updates, streams download progress, and launches verified GitHub installer", async () => {
    vi.spyOn(api, "appCheckUpdate").mockResolvedValue(GITHUB_AVAILABLE);

    let emitProgress: ((ev: UpdateProgressEvent) => void) | undefined;
    let resolveInstall!: (res: UpdateCheckResult) => void;
    vi.spyOn(api, "appInstallUpdate").mockImplementation((onProgress) => {
      emitProgress = onProgress;
      return new Promise<UpdateCheckResult>((resolve) => {
        resolveInstall = resolve;
      });
    });

    renderWithProviders(<AppUpdateCard />);

    fireEvent.click(screen.getByTestId("settings-check-updates"));

    const status = await screen.findByTestId("settings-update-status");
    expect(status).toHaveTextContent("v0.3.4");
    expect(status).toHaveTextContent("KnowStar_0.3.4_x64-setup.exe");
    expect(status).toHaveTextContent("608.0 MB");
    expect(screen.getByTestId("settings-update-notes")).toHaveTextContent("Standalone Review Studio");
    expect(screen.getByTestId("settings-open-release")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("settings-install-update"));
    await waitFor(() => expect(emitProgress).toBeDefined());

    act(() => {
      emitProgress?.({
        stage: "downloading",
        downloadedBytes: 304 * 1024 * 1024,
        totalBytes: 608 * 1024 * 1024,
        percent: 50,
      });
    });

    const progressBox = await screen.findByTestId("settings-update-progress");
    expect(progressBox).toHaveTextContent("50%");
    expect(progressBox).toHaveTextContent("304.0 MB / 608.0 MB");

    await act(async () => {
      resolveInstall({
        ...GITHUB_AVAILABLE,
        status: "installer_launched",
        installerPath: "C:\\KnowStar\\updates\\KnowStar_0.3.4_x64-setup.exe",
      });
    });

    await waitFor(() =>
      expect(screen.queryByTestId("settings-update-progress")).not.toBeInTheDocument(),
    );
    expect(screen.getByTestId("settings-update-status")).toHaveTextContent(
      "KnowStar_0.3.4_x64-setup.exe",
    );
    expect(screen.getByTestId("settings-update-status")).toHaveTextContent("已为您启动安装向导");
  });

  it("exposes restart button after signed tauri_updater install and calls appRestart", async () => {
    vi.spyOn(api, "appCheckUpdate").mockResolvedValue({
      status: "available",
      currentVersion: "0.3.0",
      latestVersion: "0.3.4",
      notes: "Signed release notes",
      message: null,
      updateMode: "tauri_updater",
    });
    vi.spyOn(api, "appInstallUpdate").mockResolvedValue({
      status: "installed",
      currentVersion: "0.3.0",
      latestVersion: "0.3.4",
      notes: "Signed release notes",
      message: null,
      updateMode: "tauri_updater",
    });
    const restartSpy = vi.spyOn(api, "appRestart").mockResolvedValue(undefined);

    renderWithProviders(<AppUpdateCard />);

    fireEvent.click(screen.getByTestId("settings-check-updates"));
    await screen.findByTestId("settings-install-update");

    fireEvent.click(screen.getByTestId("settings-install-update"));
    const restartBtn = await screen.findByTestId("settings-restart-update");
    fireEvent.click(restartBtn);

    await waitFor(() => expect(restartSpy).toHaveBeenCalledTimes(1));
  });

  it("shows clickable update pill in AppShell on startup check and opens update modal", async () => {
    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "light", roles: {}, onboardingCompleted: true };
      }
      if (cmd === "task_list") return [];
      if (cmd === "providers_list") return [];
      if (cmd === "app_check_update") return GITHUB_AVAILABLE;
      if (cmd === "usage_summary") {
        return {
          todayPromptTokens: 0,
          todayCompletionTokens: 0,
          todayCostCny: 0,
          totalPromptTokens: 0,
          totalCompletionTokens: 0,
          totalCostCny: 0,
          totalRequests: 0,
        };
      }
      return undefined;
    });

    renderWithProviders(<AppShell />, { route: "/", path: "/" });

    const pill = await screen.findByTestId("sidebar-update-pill");
    expect(pill).toHaveTextContent("v0.3.4");

    fireEvent.click(pill);
    expect(await screen.findByTestId("app-update-modal")).toBeInTheDocument();
    expect(screen.getByTestId("modal-install-update")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("app-update-modal-close"));
    await waitFor(() =>
      expect(screen.queryByTestId("app-update-modal")).not.toBeInTheDocument(),
    );

    fireEvent.click(screen.getByTestId("sidebar-update-dismiss"));
    await waitFor(() =>
      expect(screen.queryByTestId("sidebar-update-pill")).not.toBeInTheDocument(),
    );
  });
});
