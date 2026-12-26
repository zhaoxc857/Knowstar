import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AppShell } from "@/app/AppShell";
import i18n from "@/i18n";
import { api, type UpdateCheckResult, type UpdateProgressEvent } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { AppUpdateCard } from "./AppUpdateSection";

const FIXED_RELEASES_URL = "https://github.com/zhaoxc857/Knowstar/releases";

const GITHUB_AVAILABLE: UpdateCheckResult = {
  status: "available",
  currentVersion: "0.3.0",
  latestVersion: "0.3.4",
  notes: "## Highlights\n- Signed updater hardening\n- Standalone Review Studio",
  message: "Update available from GitHub Releases",
  releaseUrl: "https://github.com/untrusted-fork/Knowstar/releases/tag/v0.3.4",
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

  it("displays GitHub release metadata and manual release link without in-app install button or auto-open", async () => {
    const openedUrls: string[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "plugin:opener|open_url") {
        openedUrls.push(String((args as { url: string }).url));
        return null;
      }
      return undefined;
    });

    vi.spyOn(api, "appCheckUpdate").mockResolvedValue(GITHUB_AVAILABLE);
    const installSpy = vi.spyOn(api, "appInstallUpdate");

    renderWithProviders(<AppUpdateCard />);

    fireEvent.click(screen.getByTestId("settings-check-updates"));

    const status = await screen.findByTestId("settings-update-status");
    expect(status).toHaveTextContent("v0.3.4");
    expect(status).toHaveTextContent("手动下载");
    expect(status).toHaveTextContent("KnowStar_0.3.4_x64-setup.exe");
    expect(status).toHaveTextContent("608.0 MB");
    expect(status).toHaveTextContent(
      "当前构建未启用应用内签名安装，请前往 GitHub 发布页手动下载安装包。",
    );
    expect(screen.getByTestId("settings-update-notes")).toHaveTextContent("Standalone Review Studio");

    // Unsigned / github_release mode must NEVER render an in-app download/install button or auto-open browser
    expect(screen.queryByTestId("settings-install-update")).not.toBeInTheDocument();
    expect(installSpy).not.toHaveBeenCalled();
    expect(openedUrls).toEqual([]);

    // Clicking manual release button always opens the fixed KnowStar Releases URL
    fireEvent.click(screen.getByTestId("settings-open-release"));
    await waitFor(() => expect(openedUrls).toEqual([FIXED_RELEASES_URL]));
  });

  it("restores the restart action for a completed signed installation", () => {
    const client = new QueryClient();
    client.setQueryData(["appUpdateCheck"], {
      ...GITHUB_AVAILABLE,
      status: "installed",
      updateMode: "tauri_updater",
    });
    render(<QueryClientProvider client={client}><AppUpdateCard /></QueryClientProvider>);
    expect(screen.getByTestId("settings-restart-update")).toBeInTheDocument();
    expect(screen.queryByTestId("settings-install-update")).not.toBeInTheDocument();
  });

  it("ignores legacy installed results from the manual channel", () => {
    renderWithProviders(<AppUpdateCard initialResult={{ ...GITHUB_AVAILABLE, status: "installed" }} />);
    expect(screen.queryByTestId("settings-restart-update")).not.toBeInTheDocument();
    expect(screen.queryByTestId("settings-update-status")).not.toBeInTheDocument();
  });

  it("surfaces distinguishable signed-updater verification error without false installed success", async () => {
    vi.spyOn(api, "appCheckUpdate").mockResolvedValue({
      status: "available",
      currentVersion: "0.3.0",
      latestVersion: "0.3.4",
      notes: "Signed release notes",
      message: null,
      releaseUrl: FIXED_RELEASES_URL,
      updateMode: "tauri_updater",
    });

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
    await screen.findByTestId("settings-install-update");

    fireEvent.click(screen.getByTestId("settings-install-update"));
    await waitFor(() => expect(emitProgress).toBeDefined());

    // Even if a progress event fires at download completion, UI must show verification (never premature installed)
    act(() => {
      emitProgress?.({
        stage: "installed",
        downloadedBytes: 608 * 1024 * 1024,
        totalBytes: 608 * 1024 * 1024,
        percent: 100,
      });
    });

    const progressBox = await screen.findByTestId("settings-update-progress");
    expect(progressBox).toHaveTextContent("正在校验安装包完整性…");
    expect(progressBox).not.toHaveTextContent("更新已安装完成");
    expect(screen.queryByTestId("settings-restart-update")).not.toBeInTheDocument();

    await act(async () => {
      resolveInstall({
        status: "error",
        currentVersion: "0.3.0",
        latestVersion: "0.3.4",
        notes: "Signed release notes",
        message: "signature verification failed: invalid minisign signature",
        releaseUrl: FIXED_RELEASES_URL,
        updateMode: "tauri_updater",
      });
    });

    await waitFor(() =>
      expect(screen.queryByTestId("settings-update-progress")).not.toBeInTheDocument(),
    );
    const alert = screen.getByTestId("settings-update-status");
    expect(alert).toHaveAttribute("role", "alert");
    expect(alert).toHaveTextContent("signature verification failed");
    expect(screen.queryByTestId("settings-restart-update")).not.toBeInTheDocument();
    expect(screen.queryByTestId("settings-install-update")).not.toBeInTheDocument();
    expect(screen.getByTestId("settings-open-release")).toBeInTheDocument();
  });

  it("exposes restart button only after signed tauri_updater install succeeds and hides install when up to date", async () => {
    const checkSpy = vi
      .spyOn(api, "appCheckUpdate")
      .mockResolvedValueOnce({
        status: "available",
        currentVersion: "0.3.0",
        latestVersion: "0.3.4",
        notes: "Signed release notes",
        message: null,
        releaseUrl: FIXED_RELEASES_URL,
        updateMode: "tauri_updater",
      })
      .mockResolvedValueOnce({
        status: "up_to_date",
        currentVersion: "0.3.4",
        latestVersion: "0.3.4",
        notes: null,
        message: "Application is up to date",
        releaseUrl: FIXED_RELEASES_URL,
        updateMode: "tauri_updater",
      });
    const installSpy = vi.spyOn(api, "appInstallUpdate").mockResolvedValue({
      status: "installed",
      currentVersion: "0.3.0",
      latestVersion: "0.3.4",
      notes: "Signed release notes",
      message: null,
      releaseUrl: FIXED_RELEASES_URL,
      updateMode: "tauri_updater",
    });
    const restartSpy = vi.spyOn(api, "appRestart").mockResolvedValue(undefined);

    renderWithProviders(<AppUpdateCard />);

    fireEvent.click(screen.getByTestId("settings-check-updates"));
    await screen.findByTestId("settings-install-update");

    fireEvent.click(screen.getByTestId("settings-install-update"));
    const restartBtn = await screen.findByTestId("settings-restart-update");
    expect(installSpy).toHaveBeenCalledTimes(1);
    fireEvent.click(restartBtn);

    await waitFor(() => expect(restartSpy).toHaveBeenCalledTimes(1));

    // Re-checking when up to date shows no install or restart action
    fireEvent.click(screen.getByTestId("settings-check-updates"));
    await waitFor(() => expect(checkSpy).toHaveBeenCalledTimes(2));
    expect(await screen.findByTestId("settings-update-status")).toHaveTextContent(
      "当前已是最新版本（v0.3.4）",
    );
    expect(screen.queryByTestId("settings-install-update")).not.toBeInTheDocument();
    expect(screen.queryByTestId("settings-restart-update")).not.toBeInTheDocument();
  });

  it("sanitizes stale cache, omits modal install button for unsigned updates, and clears AppShell pill on failed recheck", async () => {
    const staleQc = new QueryClient({
      defaultOptions: { queries: { retry: false } },
    });
    staleQc.setQueryData(["appUpdateCheck"], {
      status: "installer_launched",
      currentVersion: "0.3.0",
      latestVersion: "0.3.4",
      notes: null,
      message: null,
      installerPath: "C:\\KnowStar\\updates\\stale-setup.exe",
      updateMode: "github_release",
    });

    const firstRender = render(
      <QueryClientProvider client={staleQc}>
        <AppUpdateCard />
      </QueryClientProvider>,
    );
    expect(screen.queryByTestId("settings-update-status")).not.toBeInTheDocument();
    await waitFor(() => expect(staleQc.getQueryData(["appUpdateCheck"])).toBeNull());
    firstRender.unmount();

    let checkCalls = 0;
    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return {
          uiLang: "zh-CN",
          outputLang: null,
          theme: "light",
          roles: {},
          onboardingCompleted: true,
        };
      }
      if (cmd === "task_list") return [];
      if (cmd === "providers_list") return [];
      if (cmd === "app_check_update") {
        checkCalls += 1;
        if (checkCalls === 1) return GITHUB_AVAILABLE;
        throw { code: "unknown", message: "Updater endpoint unreachable" };
      }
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
    expect(screen.getByTestId("modal-open-release")).toBeInTheDocument();
    expect(screen.queryByTestId("modal-install-update")).not.toBeInTheDocument();

    // Failing re-check inside modal clears stale available cache and removes sidebar update pill
    fireEvent.click(screen.getByTestId("modal-check-updates"));
    const modalAlert = await screen.findByTestId("modal-update-status");
    expect(modalAlert).toHaveAttribute("role", "alert");
    expect(modalAlert).toHaveTextContent("Updater endpoint unreachable");
    await waitFor(() =>
      expect(screen.queryByTestId("sidebar-update-pill")).not.toBeInTheDocument(),
    );

    fireEvent.click(screen.getByTestId("app-update-modal-close"));
    await waitFor(() =>
      expect(screen.queryByTestId("app-update-modal")).not.toBeInTheDocument(),
    );
  });
});
