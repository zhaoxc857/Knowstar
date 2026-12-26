import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useSettings } from "@/app/useSettings";
import i18n, { detectLang, initI18n } from "@/i18n";
import { api, type AppSettings } from "@/lib/ipc";
import {
  completeExpiredPomodoroIfNeeded,
  getUiStyleSnapshot,
  resetPomodoro,
  selectPomodoroPhase,
  startPausePomodoro,
} from "@/stores/uiStyleStore";
import { createTestQueryClient } from "@/test/testUtils";
import { PomodoroMini } from "./PomodoroMini";
import { PomodoroOverlay } from "./PomodoroOverlay";
import {
  hidePomodoroWindow,
  initPomodoroAppearance,
  isPomodoroWindow,
  showPomodoroWindow,
} from "./pomodoroWindow";

const APPEARANCE_KEY = "knowstar.pomodoro.appearance.v1";

function makeSettings(uiLang: "en-US" | "zh-CN"): AppSettings {
  return {
    uiLang,
    outputLang: null,
    theme: "light",
    roles: {},
  };
}

function mockStatefulSettings(initialLang: "en-US" | "zh-CN") {
  let current = makeSettings(initialLang);
  vi.spyOn(api, "settingsGet").mockImplementation(async () => current);
  vi.spyOn(api, "settingsSet").mockImplementation(async (next) => {
    current = next;
  });
}

afterEach(async () => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  clearMocks();
  await act(hidePomodoroWindow);
  resetPomodoro();
  document.documentElement.lang = "zh-CN";
  await act(async () => {
    await initI18n("zh-CN");
  });
  localStorage.clear();
  getUiStyleSnapshot();
});

describe("Pomodoro window", () => {
  it("receives a language change in the mini window without a mounted main settings hook", async () => {
    vi.stubGlobal("isTauri", true);
    mockWindows("pomodoro");
    localStorage.setItem(APPEARANCE_KEY, JSON.stringify({ lang: "zh-CN" }));
    await act(initPomodoroAppearance);
    render(<PomodoroMini />);
    expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("专注");

    const newValue = JSON.stringify({ lang: "en-US" });
    await act(async () => {
      localStorage.setItem(APPEARANCE_KEY, newValue);
      window.dispatchEvent(new StorageEvent("storage", { key: APPEARANCE_KEY, newValue }));
    });
    await waitFor(() => expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("Focus"));
    expect(document.documentElement.lang).toBe("en-US");
  });

  it("uses one dismissible floating timer when running in a browser", async () => {
    render(<PomodoroOverlay />);
    expect(isPomodoroWindow()).toBe(false);
    await act(showPomodoroWindow);
    await act(showPomodoroWindow);
    expect(screen.getAllByTestId("pomodoro-mini")).toHaveLength(1);
    fireEvent.click(screen.getByTestId("pomodoro-mini-hide"));
    expect(screen.queryByTestId("pomodoro-overlay")).not.toBeInTheDocument();
    await act(showPomodoroWindow);
    fireEvent.keyDown(screen.getByTestId("pomodoro-mini-hide"), { key: "Escape" });
    expect(screen.queryByTestId("pomodoro-overlay")).not.toBeInTheDocument();
  });

  it("coalesces simultaneous native requests without creating an overlay", async () => {
    vi.stubGlobal("isTauri", true);
    mockWindows("main");
    const handler = vi.fn(async () => undefined);
    mockIPC(handler);
    render(<PomodoroOverlay />);
    await act(async () => {
      await Promise.all([showPomodoroWindow(), showPomodoroWindow()]);
    });
    expect(handler).toHaveBeenCalledExactlyOnceWith("pomodoro_window_set_visible", { visible: true });
    expect(screen.queryByTestId("pomodoro-mini")).not.toBeInTheDocument();
    await hidePomodoroWindow();
    expect(handler).toHaveBeenLastCalledWith("pomodoro_window_set_visible", { visible: false });
  });

  it("drags the browser fallback from its background without grabbing controls", async () => {
    render(<PomodoroOverlay />);
    await act(showPomodoroWindow);
    const overlay = screen.getByTestId("pomodoro-overlay");
    const capture = vi.fn();
    Object.defineProperty(overlay, "setPointerCapture", { value: capture });
    const point = { pointerId: 7, button: 0, clientX: 10, clientY: 20 };
    fireEvent.pointerDown(screen.getByTestId("pomodoro-mini-hide"), point);
    expect(capture).not.toHaveBeenCalled();
    fireEvent.pointerDown(screen.getByTestId("pomodoro-mini"), point);
    expect(capture).toHaveBeenCalledWith(7);
    fireEvent.pointerMove(overlay, { ...point, clientX: 110, clientY: 70 });
    expect(overlay.style.left).toContain("100px");
    expect(overlay.style.top).toContain("50px");
  });

  it("keeps the timer available when native creation fails", async () => {
    vi.stubGlobal("isTauri", true);
    mockWindows("main");
    const handler = vi.fn(async () => { throw new Error("window unavailable"); });
    mockIPC(handler);
    render(<PomodoroOverlay />);
    await act(showPomodoroWindow);
    expect(screen.getByTestId("pomodoro-mini")).toHaveAttribute("data-tauri-drag-region");
    fireEvent.click(screen.getByTestId("pomodoro-mini-hide"));
    expect(screen.queryByTestId("pomodoro-overlay")).not.toBeInTheDocument();
    expect(handler).toHaveBeenCalledTimes(1);
  });

  it("recognizes the native label, never opens itself, and handles Escape", async () => {
    vi.stubGlobal("isTauri", true);
    mockWindows("pomodoro");
    const handler = vi.fn(async () => undefined);
    mockIPC(handler);
    expect(isPomodoroWindow()).toBe(true);
    await initPomodoroAppearance();
    await showPomodoroWindow();
    expect(handler).not.toHaveBeenCalled();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(handler).toHaveBeenCalledExactlyOnceWith("pomodoro_window_set_visible", { visible: false });
  });

  it("renders English on first open when English OS and English setting start from index.html <html lang='zh-CN'>", async () => {
    // Exact index.html initial DOM attribute + English OS
    document.documentElement.lang = "zh-CN";
    vi.spyOn(window.navigator, "language", "get").mockReturnValue("en-US");
    mockStatefulSettings("en-US");

    // Main window boot path: initI18n(detectLang()) -> useSettings()
    await initI18n(detectLang());
    const qc = createTestQueryClient();
    const { result, unmount } = renderHook(() => useSettings(), {
      wrapper: ({ children }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>,
    });
    await waitFor(() => expect(result.current.settings?.uiLang).toBe("en-US"));
    const mainHtmlLang = document.documentElement.lang;

    // First open of native Pomodoro mini window shares appearance into localStorage
    vi.stubGlobal("isTauri", true);
    mockWindows("main");
    mockIPC(vi.fn(async () => undefined));
    await act(showPomodoroWindow);

    const shared = JSON.parse(localStorage.getItem(APPEARANCE_KEY) ?? "{}");
    unmount();

    // Native Pomodoro window boots from fresh index.html (<html lang="zh-CN">) -> initPomodoroAppearance() -> <PomodoroMini />
    document.documentElement.lang = "zh-CN";
    mockWindows("pomodoro");
    await act(initPomodoroAppearance);
    render(<PomodoroMini />);

    expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("Focus");
    expect(screen.getByTestId("pomodoro-mini-break")).toHaveTextContent("Break");
    expect(mainHtmlLang).toBe("en-US");
    expect(shared.lang).toBe("en-US");
    expect(document.documentElement.lang).toBe("en-US");
  });

  it("prioritizes Chinese setting over English OS on first open and falls back to OS language when no appearance is saved", async () => {
    document.documentElement.lang = "zh-CN";
    vi.spyOn(window.navigator, "language", "get").mockReturnValue("en-US");
    mockStatefulSettings("zh-CN");

    // Fallback check before any appearance is saved: Pomodoro mini falls back to OS language (en-US)
    vi.stubGlobal("isTauri", true);
    mockWindows("pomodoro");
    await act(initPomodoroAppearance);
    expect(i18n.language).toBe("en-US");

    // Even if root.lang is uninitialized ("") before settings load, shareAppearance falls back to i18n/OS language instead of ""
    mockWindows("main");
    mockIPC(vi.fn(async () => undefined));
    document.documentElement.lang = "";
    await act(showPomodoroWindow);
    expect(JSON.parse(localStorage.getItem(APPEARANCE_KEY) ?? "{}").lang).toBe("en-US");
    await act(hidePomodoroWindow);
    localStorage.removeItem(APPEARANCE_KEY);

    // Main window boots on English OS, then applies explicit Chinese setting (setting > OS)
    document.documentElement.lang = "zh-CN";
    await initI18n(detectLang());
    const qc = createTestQueryClient();
    const { result, unmount } = renderHook(() => useSettings(), {
      wrapper: ({ children }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>,
    });
    await waitFor(() => expect(result.current.settings?.uiLang).toBe("zh-CN"));
    await waitFor(() => expect(i18n.language).toBe("zh-CN"));
    expect(document.documentElement.lang).toBe("zh-CN");

    await act(showPomodoroWindow);
    expect(JSON.parse(localStorage.getItem(APPEARANCE_KEY) ?? "{}").lang).toBe("zh-CN");
    unmount();

    // Pomodoro mini window reads saved Chinese preference despite English OS
    mockWindows("pomodoro");
    await act(initPomodoroAppearance);
    render(<PomodoroMini />);

    expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("专注");
    expect(screen.getByTestId("pomodoro-mini-break")).toHaveTextContent("短休");
  });

  it("syncs runtime zh-CN <-> en-US switches and close/reopen across native mini window without resetting countdown or completed sessions", async () => {
    document.documentElement.lang = "zh-CN";
    vi.spyOn(window.navigator, "language", "get").mockReturnValue("zh-CN");
    mockStatefulSettings("zh-CN");

    // Seed 1 completed session today + active running focus countdown
    const t0 = Date.now();
    act(() => {
      startPausePomodoro(t0 - 25 * 60_000);
      completeExpiredPomodoroIfNeeded(t0);
      selectPomodoroPhase("focus");
      startPausePomodoro(t0);
    });
    const runningBefore = getUiStyleSnapshot().pomodoro;
    expect(runningBefore.status).toBe("running");
    expect(runningBefore.completedSessionsToday).toBe(1);
    const expectedDeadline = runningBefore.targetEndAtMs;
    expect(expectedDeadline).not.toBeNull();

    await initI18n(detectLang());
    const qc = createTestQueryClient();
    const settingsHook = renderHook(() => useSettings(), {
      wrapper: ({ children }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>,
    });
    await waitFor(() => expect(settingsHook.result.current.settings?.uiLang).toBe("zh-CN"));

    vi.stubGlobal("isTauri", true);
    mockWindows("main");
    mockIPC(vi.fn(async () => undefined));
    await act(showPomodoroWindow);

    mockWindows("pomodoro");
    await act(initPomodoroAppearance);
    const mini = render(<PomodoroMini />);
    expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("专注");

    // Runtime switch zh-CN -> en-US while Pomodoro mini is open
    await act(async () => {
      settingsHook.result.current.update({ uiLang: "en-US" });
    });
    await waitFor(() => expect(document.documentElement.lang).toBe("en-US"));
    await waitFor(() =>
      expect(JSON.parse(localStorage.getItem(APPEARANCE_KEY) ?? "{}").lang).toBe("en-US"),
    );
    await act(async () => {
      window.dispatchEvent(
        new StorageEvent("storage", {
          key: APPEARANCE_KEY,
          newValue: localStorage.getItem(APPEARANCE_KEY),
        }),
      );
      await Promise.resolve();
    });
    await waitFor(() =>
      expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("Focus"),
    );
    expect(screen.getByTestId("pomodoro-mini-break")).toHaveTextContent("Break");
    expect(getUiStyleSnapshot().pomodoro.targetEndAtMs).toBe(expectedDeadline);
    expect(getUiStyleSnapshot().pomodoro.completedSessionsToday).toBe(1);

    // Close mini window, switch en-US -> zh-CN, and reopen
    mini.unmount();
    await act(hidePomodoroWindow);
    await act(async () => {
      settingsHook.result.current.update({ uiLang: "zh-CN" });
    });
    await waitFor(() => expect(document.documentElement.lang).toBe("zh-CN"));

    mockWindows("main");
    await act(showPomodoroWindow);
    mockWindows("pomodoro");
    await act(initPomodoroAppearance);
    render(<PomodoroMini />);

    expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("专注");
    expect(screen.getByTestId("pomodoro-mini-break")).toHaveTextContent("短休");
    expect(getUiStyleSnapshot().pomodoro.targetEndAtMs).toBe(expectedDeadline);
    expect(getUiStyleSnapshot().pomodoro.completedSessionsToday).toBe(1);
    settingsHook.unmount();
  });

  it("syncs browser floating PomodoroOverlay language live and survives localStorage failure without resetting timer state", async () => {
    // 1. Browser floating overlay first-open (en-US OS + en-US setting from <html lang="zh-CN">) + live switch
    document.documentElement.lang = "zh-CN";
    vi.spyOn(window.navigator, "language", "get").mockReturnValue("en-US");
    mockStatefulSettings("en-US");

    await initI18n(detectLang());
    const qc = createTestQueryClient();
    const settingsHook = renderHook(() => useSettings(), {
      wrapper: ({ children }) => <QueryClientProvider client={qc}>{children}</QueryClientProvider>,
    });
    await waitFor(() => expect(settingsHook.result.current.settings?.uiLang).toBe("en-US"));
    expect(document.documentElement.lang).toBe("en-US");

    const overlayView = render(<PomodoroOverlay />);
    await act(showPomodoroWindow);
    expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("Focus");
    expect(screen.getByTestId("pomodoro-mini-break")).toHaveTextContent("Break");

    await act(async () => {
      settingsHook.result.current.update({ uiLang: "zh-CN" });
    });
    await waitFor(() =>
      expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("专注"),
    );
    await act(hidePomodoroWindow);
    overlayView.unmount();
    settingsHook.unmount();

    // 2. localStorage SecurityError / QuotaExceededError fallback preserves active countdown & completion count
    localStorage.clear();
    getUiStyleSnapshot();
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
      throw new DOMException("Storage disabled", "SecurityError");
    });
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("Storage quota exceeded", "QuotaExceededError");
    });

    const t0 = Date.now();
    act(() => {
      startPausePomodoro(t0 - 25 * 60_000);
      completeExpiredPomodoroIfNeeded(t0);
      selectPomodoroPhase("focus");
      startPausePomodoro(t0);
    });
    const inMemoryTimer = getUiStyleSnapshot().pomodoro;
    expect(inMemoryTimer.status).toBe("running");
    expect(inMemoryTimer.completedSessionsToday).toBe(1);
    const savedDeadline = inMemoryTimer.targetEndAtMs;

    document.documentElement.lang = "";
    await act(async () => {
      await initI18n("en-US");
    });
    vi.stubGlobal("isTauri", true);
    mockWindows("main");
    mockIPC(vi.fn(async () => undefined));
    await act(showPomodoroWindow);

    mockWindows("pomodoro");
    await act(initPomodoroAppearance);
    render(<PomodoroMini />);

    expect(screen.getByTestId("pomodoro-mini-focus")).toHaveTextContent("Focus");
    expect(screen.getByTestId("pomodoro-mini-break")).toHaveTextContent("Break");
    expect(getUiStyleSnapshot().pomodoro.status).toBe("running");
    expect(getUiStyleSnapshot().pomodoro.targetEndAtMs).toBe(savedDeadline);
    expect(getUiStyleSnapshot().pomodoro.completedSessionsToday).toBe(1);
  });
});
