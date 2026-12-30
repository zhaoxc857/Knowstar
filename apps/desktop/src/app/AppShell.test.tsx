import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as routerMod from "@/app/router";
import { DEFAULT_APPEARANCE } from "@/app/useAppearance";
import type {
  AppearanceSettings,
  AppSettings,
  TaskView,
  WallpaperEngineScanResult,
  WallpaperRecord,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import {
  DEFAULT_TUTOR_PANEL_WIDTH,
  TUTOR_PANEL_WIDTH_STORAGE_KEY,
  useTutorDrawerStore,
} from "@/stores/tutorDrawerStore";
import {
  setChromeLayout,
  startPausePomodoro,
  POMODORO_STORAGE_KEY,
  UI_STYLE_STORAGE_KEY,
} from "@/stores/uiStyleStore";
import { renderWithProviders } from "@/test/testUtils";
import { AppShell } from "./AppShell";

function makeTask(id: string, status: TaskView["status"]): TaskView {
  return {
    id,
    kind: "skill",
    skillId: "ks.learn.lecture-notes",
    scopeKind: "course",
    scopeId: "c1",
    title: `Task ${id}`,
    status,
    totalSteps: 2,
    completedSteps: status === "completed" ? 2 : 1,
    progressPct: status === "completed" ? 100 : 50,
    actualPromptTokens: 100,
    actualCompletionTokens: 50,
    actualCostCny: 0.001,
    errorCode: null,
    errorMessage: null,
    artifactId: null,
    createdAt: 1000,
    updatedAt: 1000,
  };
}

function renderSidebar(route = "/") {
  mockIPC((cmd) => {
    if (cmd === "settings_get") {
      return { uiLang: "zh-CN", outputLang: null, theme: "light", roles: {}, onboardingCompleted: true };
    }
    if (cmd === "appearance_get") return DEFAULT_APPEARANCE;
    if (cmd === "wallpaper_list" || cmd === "task_list" || cmd === "providers_list") return [];
    if (cmd === "tutor_session_list") return [];
    return undefined;
  });
  renderWithProviders(<AppShell />, { route, path: route });
  return screen.getByTestId("app-sidebar");
}

function advanceTime(ms: number) {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
}

function focusWith(element: HTMLElement, input: "keyboard" | "mouse") {
  // jsdom doesn't infer the input modality from the previous event.
  const matches = element.matches.bind(element);
  const spy = vi.spyOn(element, "matches").mockImplementation((selector) =>
    selector === ":focus-visible" ? input === "keyboard" : matches(selector),
  );
  act(() => element.focus());
  spy.mockRestore();
}

describe("AppShell sidebar, topbar HUD, and dynamic wallpaper provider", () => {
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    clearMocks();
    vi.restoreAllMocks();
    window.localStorage?.removeItem("knowstar.sidebarCollapsed");
    window.localStorage?.removeItem("knowstar.learningSubnavOpen");
    window.localStorage?.removeItem(UI_STYLE_STORAGE_KEY);
    window.localStorage?.removeItem(POMODORO_STORAGE_KEY);
    window.localStorage?.removeItem(TUTOR_PANEL_WIDTH_STORAGE_KEY);
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    useTutorDrawerStore.setState({ isOpen: false, panelWidth: DEFAULT_TUTOR_PANEL_WIDTH });
    delete document.documentElement.dataset.wallpaperPaused;
    delete document.documentElement.dataset.widgetStyle;
    delete document.documentElement.dataset.chromeLayout;
    delete document.documentElement.dataset.zenPeek;
    Object.defineProperty(document, "hidden", {
      configurable: true,
      value: false,
    });
  });

  it("starts with an icon rail and temporarily expands after 140 ms of mouse hover", () => {
    vi.useFakeTimers();
    const sidebar = renderSidebar();
    expect(sidebar).toHaveAttribute("data-collapsed", "true");
    expect(sidebar).toHaveClass("w-16");
    expect(screen.queryByTestId("nav-learning-sublinks")).not.toBeInTheDocument();

    fireEvent.pointerEnter(sidebar, { pointerType: "mouse" });
    advanceTime(139);
    expect(sidebar).toHaveAttribute("data-collapsed", "true");
    advanceTime(1);
    expect(sidebar).toHaveAttribute("data-collapsed", "false");
    expect(sidebar).toHaveClass("w-56");
    expect(sidebar.parentElement).toHaveClass("w-16");
    expect(screen.getByTestId("nav-learning-sublinks")).toBeInTheDocument();
    expect(window.localStorage.getItem("knowstar.sidebarCollapsed")).toBeNull();

    fireEvent.pointerLeave(sidebar, { pointerType: "mouse" });
    expect(sidebar).toHaveAttribute("data-collapsed", "true");
    expect(sidebar).toHaveClass("w-16");
    expect(screen.queryByTestId("nav-learning-sublinks")).not.toBeInTheDocument();
    expect(window.localStorage.getItem("knowstar.sidebarCollapsed")).toBeNull();
  });

  it("cancels a brief mouse pass and ignores touch hover", () => {
    vi.useFakeTimers();
    const sidebar = renderSidebar();
    fireEvent.pointerEnter(sidebar, { pointerType: "mouse" });
    advanceTime(70);
    fireEvent.pointerLeave(sidebar, { pointerType: "mouse" });
    advanceTime(140);
    expect(sidebar).toHaveAttribute("data-collapsed", "true");

    fireEvent.pointerEnter(sidebar, { pointerType: "touch" });
    advanceTime(140);
    expect(sidebar).toHaveAttribute("data-collapsed", "true");
    expect(window.localStorage.getItem("knowstar.sidebarCollapsed")).toBeNull();
  });

  it("previews only for visible keyboard focus and closes on focus exit or Escape", () => {
    const sidebar = renderSidebar();
    const toggle = screen.getByTestId("sidebar-collapse-toggle");

    focusWith(toggle, "mouse");
    expect(sidebar).toHaveClass("w-16");
    act(() => toggle.blur());

    focusWith(toggle, "keyboard");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(toggle).toHaveAttribute("aria-pressed", "false");
    act(() => screen.getByTestId("topbar-tutor-toggle").focus());
    expect(sidebar).toHaveClass("w-16");

    focusWith(toggle, "keyboard");
    const subnav = screen.getByTestId("nav-learning-subnav-toggle");
    focusWith(subnav, "keyboard");
    expect(sidebar).toHaveClass("w-56");
    fireEvent.keyDown(subnav, { key: "Escape" });
    expect(toggle).toHaveFocus();
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(sidebar).toHaveClass("w-16");
    expect(window.localStorage.getItem("knowstar.sidebarCollapsed")).toBeNull();
  });

  it("keeps the keyboard preview open for an immediate mouse click inside it", () => {
    vi.useFakeTimers();
    const sidebar = renderSidebar();
    focusWith(screen.getByTestId("sidebar-collapse-toggle"), "keyboard");
    const subnav = screen.getByTestId("nav-learning-subnav-toggle");

    fireEvent.pointerEnter(sidebar, { pointerType: "mouse" });
    fireEvent.pointerDown(subnav, { pointerType: "mouse" });
    focusWith(subnav, "mouse");
    expect(subnav).toHaveFocus();
    fireEvent.click(subnav);
    expect(subnav).toHaveAttribute("aria-expanded", "false");
    expect(sidebar).toHaveClass("w-56");

    fireEvent.pointerLeave(sidebar, { pointerType: "mouse" });
    advanceTime(140);
    expect(sidebar).toHaveClass("w-16");
    expect(window.localStorage.getItem("knowstar.sidebarCollapsed")).toBeNull();
  });

  it("displays active task count on sidebar-tasks-badge, renders topbar quick HUD, and opens TaskDrawer", async () => {
    const tasks: TaskView[] = [
      makeTask("t_run", "running"),
      makeTask("t_pause", "paused"),
      makeTask("t_queue", "queued"),
      makeTask("t_done", "completed"),
      makeTask("t_fail", "failed"),
    ];

    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "light", roles: {} };
      }
      if (cmd === "task_list") return tasks;
      if (cmd === "task_get") return { task: tasks[0], steps: [] };
      if (cmd === "providers_list") return [];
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

    expect(screen.getByTestId("app-topbar")).toBeInTheDocument();
    expect(screen.getByTestId("quick-appearance-trigger")).toBeInTheDocument();

    // Ensure singleton title attributes for E2E T1-M0-03 compatibility
    expect(screen.getByTitle("切换语言")).toBeInTheDocument();
    expect(screen.getByTitle("切换主题")).toBeInTheDocument();

    const badge = await screen.findByTestId("sidebar-tasks-badge");
    expect(badge).toHaveTextContent("3");

    expect(screen.queryByTestId("task-drawer")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("sidebar-tasks-trigger"));

    expect(await screen.findByTestId("task-drawer")).toBeInTheDocument();
    expect(await screen.findByRole("heading", { name: "Task t_run" })).toBeInTheDocument();
    expect(useTaskDrawerStore.getState().isOpen).toBe(true);
  });

  it("keeps a keyboard-accessible profile link in both footer states", () => {
    const sidebar = renderSidebar("/profile");
    const profile = screen.getByRole("link", { name: "个人主页" });
    expect(screen.getByTestId("sidebar-footer")).toContainElement(profile);
    expect(profile).toHaveAttribute("href", "/profile");
    expect(profile).toHaveAttribute("aria-current", "page");
    expect(profile).toHaveAttribute("title", "个人主页");
    expect(screen.getByTestId("app-topbar")).toHaveTextContent("个人主页");
    fireEvent.click(screen.getByTestId("sidebar-collapse-toggle"));
    expect(sidebar).toHaveClass("w-56");
    expect(profile).toHaveTextContent("我的");
    expect(screen.getByRole("link", { name: "设置" })).toBeInTheDocument();
  });

  it("pins the hovered sidebar, restores the compact footer, syncs preset polarity, and revokes wallpaper blob URLs", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "dark",
      roles: {},
      onboardingCompleted: true,
    };
    let appearance: AppearanceSettings = {
      ...DEFAULT_APPEARANCE,
      themePreset: "midnight-aurora",
      wallpaperKind: "local",
      wallpaperId: "wp-1",
    };
    const wallpapers: WallpaperRecord[] = [
      {
        id: "wp-1",
        name: "nebula",
        filePath: "C:\\data\\wallpapers\\wp-1.png",
        mime: "image/png",
        width: 1920,
        height: 1080,
        bytesSize: 16,
        createdAt: 1000,
      },
    ];

    const createSpy = vi
      .spyOn(URL, "createObjectURL")
      .mockImplementation(() => "blob:knowstar/wp-1");
    const revokeSpy = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        settings = (args as { settings: AppSettings }).settings;
        return undefined;
      }
      if (cmd === "appearance_get") return appearance;
      if (cmd === "appearance_set") {
        appearance = (args as { appearance: AppearanceSettings }).appearance;
        return appearance;
      }
      if (cmd === "wallpaper_list") return wallpapers;
      if (cmd === "wallpaper_read_bytes") return new Uint8Array([137, 80, 78, 71]);
      if (cmd === "task_list") return [];
      if (cmd === "providers_list") return [];
      if (cmd === "usage_summary") {
        return {
          todayPromptTokens: 0,
          todayCompletionTokens: 0,
          todayCostCny: 0.12,
          totalPromptTokens: 0,
          totalCompletionTokens: 0,
          totalCostCny: 0.12,
          totalRequests: 1,
        };
      }
      return undefined;
    });

    const { unmount } = renderWithProviders(<AppShell />, { route: "/", path: "/" });

    // Local wallpaper blob URL created
    await waitFor(() => expect(createSpy).toHaveBeenCalledTimes(1));
    expect(await screen.findByTestId("wallpaper-local-image")).toHaveAttribute(
      "src",
      "blob:knowstar/wp-1",
    );

    const sidebar = screen.getByTestId("app-sidebar");
    fireEvent.pointerEnter(sidebar, { pointerType: "mouse" });
    await screen.findByTestId("nav-learning-sublinks");
    const sidebarToggle = screen.getByTestId("sidebar-collapse-toggle");
    fireEvent.click(sidebarToggle);
    fireEvent.pointerLeave(sidebar, { pointerType: "mouse" });
    expect(sidebar).toHaveClass("w-56");
    expect(sidebar).toHaveAttribute("data-collapsed", "false");
    expect(sidebarToggle).toHaveAttribute("aria-pressed", "true");
    expect(sidebar.parentElement).toHaveClass("w-56");
    expect(window.localStorage.getItem("knowstar.sidebarCollapsed")).toBe("false");

    // Collapse sidebar -> w-16 + vertical footer + compact ModelQuotaCard
    fireEvent.click(sidebarToggle);
    expect(sidebar).toHaveClass("w-16");
    expect(sidebar).toHaveAttribute("data-collapsed", "true");
    expect(sidebarToggle).toHaveAttribute("aria-pressed", "false");
    expect(window.localStorage.getItem("knowstar.sidebarCollapsed")).toBe("true");
    expect(screen.getByTestId("sidebar-footer").className).toContain("flex-col");
    expect(screen.getByTestId("model-quota-card")).toBeInTheDocument();
    expect(screen.getByTestId("quota-today-cost")).toHaveTextContent("¥0.12");

    // Toggling dark -> light while on fixed-dark midnight-aurora switches preset to ios26-frost
    fireEvent.click(screen.getByTitle("切换主题"));
    await waitFor(() => expect(settings.theme).toBe("light"));
    await waitFor(() => expect(appearance.themePreset).toBe("ios26-frost"));

    // Unmount revokes the blob URL
    unmount();
    expect(revokeSpy).toHaveBeenCalledWith("blob:knowstar/wp-1");
  });

  it("streams video wallpapers via ks-media, auto-pauses on visibilitychange/window blur, and renders workshop ambient fallback", async () => {
    let appearance: AppearanceSettings = {
      ...DEFAULT_APPEARANCE,
      themePreset: "custom",
      wallpaperKind: "local",
      wallpaperId: "wp-vid-1",
    };
    const wallpapers: WallpaperRecord[] = [
      {
        id: "wp-vid-1",
        name: "starlight-loop.mp4",
        filePath: "C:\\data\\wallpapers\\wp-vid-1.mp4",
        mime: "video/mp4",
        mediaKind: "video",
        width: 1920,
        height: 1080,
        bytesSize: 24_000_000,
        createdAt: 2000,
      },
    ];
    const scanResult: WallpaperEngineScanResult = {
      detectedDirs: ["C:\\Steam\\steamapps\\workshop\\content\\431960"],
      items: [
        {
          id: "we-scene-99",
          title: "Cyberpunk Rain Scene",
          itemType: "scene",
          playbackMode: "preview_ambient_fallback",
          hasPreview: true,
        },
      ],
    };

    const pauseSpy = vi
      .spyOn(HTMLMediaElement.prototype, "pause")
      .mockImplementation(() => {});
    const playSpy = vi
      .spyOn(HTMLMediaElement.prototype, "play")
      .mockImplementation(() => Promise.resolve());
    let readBytesCalled = false;

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "dark", roles: {}, onboardingCompleted: true };
      }
      if (cmd === "appearance_get") return appearance;
      if (cmd === "appearance_set") {
        appearance = (args as { appearance: AppearanceSettings }).appearance;
        return appearance;
      }
      if (cmd === "wallpaper_list") return wallpapers;
      if (cmd === "wallpaper_read_bytes") {
        readBytesCalled = true;
        return new Uint8Array([]);
      }
      if (cmd === "wallpaper_engine_scan") return scanResult;
      if (cmd === "task_list") return [];
      if (cmd === "providers_list") return [];
      return undefined;
    });

    const { unmount } = renderWithProviders(<AppShell />, { route: "/", path: "/" });

    const video = await screen.findByTestId("wallpaper-video-player");
    expect(video.getAttribute("src")).toContain("ks-media");
    expect(video.getAttribute("src")).toContain("/local/wp-vid-1");
    expect(readBytesCalled).toBe(false);
    expect(document.documentElement.dataset.wallpaperPaused).toBe("false");

    // Window blur triggers power-save auto-pause
    pauseSpy.mockClear();
    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    await waitFor(() => expect(document.documentElement.dataset.wallpaperPaused).toBe("true"));
    expect(pauseSpy).toHaveBeenCalled();

    // Window focus resumes playback
    playSpy.mockClear();
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    await waitFor(() => expect(document.documentElement.dataset.wallpaperPaused).toBe("false"));
    expect(playSpy).toHaveBeenCalled();

    // Document visibility hidden triggers power-save auto-pause
    pauseSpy.mockClear();
    Object.defineProperty(document, "hidden", {
      configurable: true,
      value: true,
    });
    act(() => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await waitFor(() => expect(document.documentElement.dataset.wallpaperPaused).toBe("true"));
    expect(pauseSpy).toHaveBeenCalled();

    unmount();

    // Workshop scene item renders ambient fallback container
    Object.defineProperty(document, "hidden", {
      configurable: true,
      value: false,
    });
    appearance = {
      ...DEFAULT_APPEARANCE,
      themePreset: "custom",
      wallpaperKind: "workshop",
      wallpaperId: "we-scene-99",
    };

    renderWithProviders(<AppShell />, { route: "/", path: "/" });
    expect(await screen.findByTestId("wallpaper-workshop-ambient")).toBeInTheDocument();
    expect(screen.getByTestId("wallpaper-workshop-preview").getAttribute("src")).toContain(
      "/workshop/we-scene-99/preview",
    );
  });

  it("preloads route chunks on sidebar NavLink hover/focus, recovers createLazyRoute after failure, and reconciles dark-only preset on system light theme", async () => {
    let attempts = 0;
    const transientRoute = routerMod.createLazyRoute(async () => {
      attempts += 1;
      if (attempts === 1) {
        throw new Error("Chunk network failure");
      }
      return { DemoPage: () => null };
    }, "DemoPage");

    await expect(transientRoute.preload()).rejects.toThrow("Chunk network failure");
    const recovered = await transientRoute.preload();
    expect(typeof recovered.default).toBe("function");
    expect(attempts).toBe(2);

    const preloadSpy = vi.spyOn(routerMod, "preloadRouteForPathname").mockResolvedValue();

    let appearance: AppearanceSettings = {
      ...DEFAULT_APPEARANCE,
      themePreset: "nebula-amethyst",
      wallpaperKind: "builtin",
      wallpaperId: "nebula-violet",
    };

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") {
        // system mode on light OS (matchMedia prefers-color-scheme: dark is false in jsdom)
        return {
          uiLang: "zh-CN",
          outputLang: null,
          theme: "system",
          roles: {},
          onboardingCompleted: true,
        };
      }
      if (cmd === "appearance_get") return appearance;
      if (cmd === "appearance_set") {
        appearance = (args as { appearance: AppearanceSettings }).appearance;
        return appearance;
      }
      if (cmd === "wallpaper_list") return [];
      if (cmd === "task_list") return [];
      if (cmd === "providers_list") return [];
      return undefined;
    });

    renderWithProviders(<AppShell />, { route: "/", path: "/" });

    // Dark-only nebula-amethyst auto-reconciles to ios26-frost + aurora-indigo under light system polarity
    await waitFor(() => expect(appearance.themePreset).toBe("ios26-frost"));
    expect(appearance.wallpaperId).toBe("aurora-indigo");

    fireEvent.pointerEnter(screen.getByTestId("app-sidebar"), { pointerType: "mouse" });
    const coursesLink = await screen.findByRole("link", { name: "课程" });
    fireEvent.mouseEnter(coursesLink);
    expect(preloadSpy).toHaveBeenCalledWith("/courses");

    const settingsLink = screen.getByRole("link", { name: /设置/ });
    fireEvent.focus(settingsLink);
    expect(preloadSpy).toHaveBeenCalledWith("/settings");
  });

  it("stabilizes main scroll gutter (R1), renders atmospheric scrim & Floating Island chrome keeping w-56/w-16 (R2), handles Zen Peek Esc guard, shows running Pomodoro pill (R4), and opens Spotlight (R6)", async () => {
    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return {
          uiLang: "zh-CN",
          outputLang: null,
          theme: "dark",
          roles: {},
          onboardingCompleted: true,
        };
      }
      if (cmd === "appearance_get") return DEFAULT_APPEARANCE;
      if (cmd === "wallpaper_list") return [];
      if (cmd === "task_list") return [];
      if (cmd === "providers_list") return [];
      if (cmd === "course_list") return [];
      if (cmd === "material_list") return [];
      return undefined;
    });

    renderWithProviders(<AppShell />, { route: "/", path: "/" });

    // R1: app-main reserves symmetric scrollbar gutters via ks-scroll-stable + ks-scroll-stable-both + min-w-0
    const main = screen.getByTestId("app-main");
    expect(main.className).toContain("ks-scroll-stable");
    expect(main.className).toContain("ks-scroll-stable-both");
    expect(main.className).toContain("min-w-0");
    expect(main.firstElementChild?.className).toContain("px-4");

    // R2: Atmospheric radial/vignette contrast scrim renders over active wallpaper
    expect(await screen.findByTestId("appearance-atmospheric-scrim")).toBeInTheDocument();

    // R2: Floating Island chrome keeps w-56 when expanded and w-16 when collapsed
    act(() => {
      setChromeLayout("floating");
    });
    const sidebar = screen.getByTestId("app-sidebar");
    expect(sidebar).toHaveAttribute("data-chrome-layout", "floating");
    expect(sidebar.className).toContain("rounded-2xl");
    expect(sidebar).toHaveClass("w-16");
    fireEvent.click(screen.getByTestId("sidebar-collapse-toggle"));
    expect(sidebar).toHaveClass("w-56");
    fireEvent.click(screen.getByTestId("sidebar-collapse-toggle"));
    expect(sidebar).toHaveClass("w-16");

    // R2 + R6: Zen Peek fades main content; pressing Escape while Spotlight is open closes Spotlight first without exiting Zen Peek
    fireEvent.click(screen.getByTestId("topbar-zen-peek-btn"));
    expect(main.className).toContain("opacity-0");
    expect(screen.getByTestId("zen-peek-exit-pill")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("topbar-spotlight-trigger"));
    const spotlightDialog = await screen.findByTestId("spotlight-dialog");
    fireEvent.keyDown(spotlightDialog, { key: "Escape" });
    expect(screen.queryByTestId("spotlight-dialog")).not.toBeInTheDocument();
    // Zen Peek remains active after closing Spotlight
    expect(screen.getByTestId("zen-peek-exit-pill")).toBeInTheDocument();

    // Pressing Escape now (with no dialog/drawer open) exits Zen Peek
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByTestId("zen-peek-exit-pill")).not.toBeInTheDocument();
    expect(main.className).not.toContain("opacity-0");

    // R4: Running Pomodoro renders live countdown pill in topbar
    expect(screen.queryByTestId("topbar-pomodoro-pill")).not.toBeInTheDocument();
    act(() => {
      startPausePomodoro();
    });
    const pomoPill = await screen.findByTestId("topbar-pomodoro-pill");
    expect(pomoPill).toHaveTextContent(/\d{2}:\d{2}/);

    // Singleton title invariant check
    expect(screen.getByTitle("切换语言")).toBeInTheDocument();
    expect(screen.getByTitle("切换主题")).toBeInTheDocument();
  });

  it("starts the assistant workspace with one chat and allows reopening the tutor", async () => {
    useTutorDrawerStore.setState({ isOpen: true });
    renderSidebar("/playground");
    const toggle = screen.getByTestId("topbar-tutor-toggle");
    expect(toggle).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-pressed", "true");
    await act(() => vi.dynamicImportSettled());
    expect(await screen.findByTestId("tutor-drawer")).toBeInTheDocument();
  });

  it("consolidates sidebar into 4 primary spaces with collapsible Learning Hub sub-links and active route tracking", () => {
    renderSidebar("/plans");

    expect(screen.getByTestId("nav-space-home")).toHaveTextContent("首页");
    expect(screen.getByTestId("nav-space-learning")).toHaveTextContent("学习中心");
    expect(screen.getAllByTestId(/^nav-space-/)).toHaveLength(4);
    expect(screen.getByTestId("nav-space-assistant")).toHaveTextContent("AI 助手");
    expect(screen.getByTestId("nav-space-extensions")).toHaveTextContent("扩展");

    // Learning Hub stays highlighted across /plans and topbar shows breadcrumb
    expect(screen.getByTestId("nav-space-learning")).toHaveAttribute("data-active", "true");
    expect(screen.getByTestId("app-topbar")).toHaveTextContent("学习中心");
    expect(screen.getByTestId("app-topbar")).toHaveTextContent("学习计划");

    // The Learning Hub remembers its own expansion separately from the sidebar.
    expect(screen.queryByTestId("nav-learning-sublinks")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("sidebar-collapse-toggle"));
    expect(screen.getByTestId("nav-learning-sublinks")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "课程" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "单文件资料" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "复习文档" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "学习计划" })).toBeInTheDocument();

    expect(screen.getByRole("link", { name: "AI 助手" })).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "技能" })).toBeInTheDocument();

    // Collapse Learning Hub sub-links -> persists false in localStorage
    const toggle = screen.getByTestId("nav-learning-subnav-toggle");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByTestId("nav-learning-sublinks")).not.toBeInTheDocument();
    expect(window.localStorage.getItem("knowstar.learningSubnavOpen")).toBe("false");

    // Re-expand sub-links, then collapse entire sidebar to icon rail (hides sub-links cleanly)
    fireEvent.click(toggle);
    expect(screen.getByTestId("nav-learning-sublinks")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("sidebar-collapse-toggle"));
    expect(screen.queryByTestId("nav-learning-sublinks")).not.toBeInTheDocument();
  });

  it("docks the AI Tutor sidebar to the right of main content via the topbar toggle without an overlay backdrop", async () => {
    vi.stubGlobal("innerWidth", 1100);
    window.localStorage.setItem("knowstar.sidebarCollapsed", "false");
    const sidebar = renderSidebar();
    expect(sidebar).toHaveClass("w-56");

    const toggleBtn = screen.getByTestId("topbar-tutor-toggle");
    expect(toggleBtn).toHaveAttribute("aria-pressed", "false");
    expect(screen.queryByTestId("tutor-drawer")).not.toBeInTheDocument();

    // Open docked right panel from topbar
    fireEvent.click(toggleBtn);
    await act(() => vi.dynamicImportSettled());
    const panel = await screen.findByTestId("tutor-drawer");
    expect(sidebar).toHaveClass("w-16");
    expect(window.localStorage.getItem("knowstar.sidebarCollapsed")).toBe("false");
    expect(toggleBtn).toHaveAttribute("aria-pressed", "true");
    expect(panel).toHaveAttribute("data-docked", "right");
    expect(screen.queryByTestId("tutor-drawer-backdrop")).not.toBeInTheDocument();
    // Docked panel is a sibling of the main column inside the top-level flex layout
    const mainColumn = screen.getByTestId("app-main").parentElement;
    expect(panel.parentElement).toBe(mainColumn?.parentElement);
    expect(panel.className).toContain("ks-glass-sidebar-right");

    // Matches Floating Island chrome when switched to floating layout
    act(() => {
      setChromeLayout("floating");
    });
    expect(panel).toHaveAttribute("data-chrome-layout", "floating");
    expect(panel.className).toContain("rounded-2xl");

    // Toggle off collapses right panel cleanly
    fireEvent.click(toggleBtn);
    expect(screen.queryByTestId("tutor-drawer")).not.toBeInTheDocument();
    expect(toggleBtn).toHaveAttribute("aria-pressed", "false");
    expect(sidebar).toHaveClass("w-56");
  });
});
