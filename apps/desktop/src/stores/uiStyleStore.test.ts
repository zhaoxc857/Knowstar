import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  completeExpiredPomodoroIfNeeded,
  DEFAULT_UI_STYLE_STATE,
  FOCUS_TELEMETRY_STORAGE_KEY,
  formatPomodoroClock,
  getFocusTelemetrySnapshot,
  getUiStyleSnapshot,
  resetBentoWidgets,
  resetPomodoro,
  selectPomodoroPreset,
  setChromeLayout,
  setWidgetStyle,
  setZenPeek,
  startPausePomodoro,
  toggleBentoWidget,
  toggleChromeLayout,
  toggleWidgetStyle,
  toggleZenPeek,
  UI_STYLE_CHANGE_EVENT,
  UI_STYLE_STORAGE_KEY,
  usePomodoroCountdown,
  useUiStyleStore,
} from "./uiStyleStore";

describe("uiStyleStore", () => {
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    window.localStorage.removeItem(UI_STYLE_STORAGE_KEY);
    window.localStorage.removeItem(FOCUS_TELEMETRY_STORAGE_KEY);
    delete document.documentElement.dataset.widgetStyle;
    delete document.documentElement.dataset.chromeLayout;
    delete document.documentElement.dataset.zenPeek;
  });

  it("returns referentially stable default snapshot and recovers cleanly from corrupt localStorage JSON", () => {
    const first = getUiStyleSnapshot();
    const second = getUiStyleSnapshot();
    expect(first).toBe(second);
    expect(first.widgetStyle).toBe("bento");
    expect(first.chromeLayout).toBe("docked");
    expect(first.zenPeek).toBe(false);
    expect(first.enabledWidgets).toEqual(DEFAULT_UI_STYLE_STATE.enabledWidgets);
    expect(first.pomodoro.presetMinutes).toBe(25);

    window.localStorage.setItem(UI_STYLE_STORAGE_KEY, "{corrupt-json!!");
    const recovered = getUiStyleSnapshot();
    expect(recovered.widgetStyle).toBe("bento");
    expect(recovered.chromeLayout).toBe("docked");
    expect(recovered.pomodoro.status).toBe("idle");
    expect(getUiStyleSnapshot()).toBe(recovered);

    // Running status without targetEndAtMs sanitizes to paused
    window.localStorage.setItem(
      UI_STYLE_STORAGE_KEY,
      JSON.stringify({
        version: 1,
        widgetStyle: "classic",
        chromeLayout: "floating",
        enabledWidgets: { pomodoro: false },
        pomodoro: {
          presetMinutes: 45,
          status: "running",
          remainingMs: 60_000,
          targetEndAtMs: null,
        },
      }),
    );
    const sanitized = getUiStyleSnapshot();
    expect(sanitized.widgetStyle).toBe("classic");
    expect(sanitized.chromeLayout).toBe("floating");
    expect(sanitized.enabledWidgets.pomodoro).toBe(false);
    expect(sanitized.enabledWidgets.todayPulse).toBe(true);
    expect(sanitized.pomodoro.presetMinutes).toBe(45);
    expect(sanitized.pomodoro.status).toBe("paused");
  });

  it("persists widgetStyle, chromeLayout, and enabledWidgets while keeping zenPeek ephemeral and synced to dataset", () => {
    let eventCount = 0;
    const onChange = () => {
      eventCount += 1;
    };
    window.addEventListener(UI_STYLE_CHANGE_EVENT, onChange);

    const { result } = renderHook(() => useUiStyleStore());
    expect(document.documentElement.dataset.widgetStyle).toBe("bento");
    expect(document.documentElement.dataset.chromeLayout).toBe("docked");
    expect(document.documentElement.dataset.zenPeek).toBe("false");

    act(() => {
      setChromeLayout("floating");
      setWidgetStyle("classic");
      setZenPeek(true);
    });

    expect(result.current.chromeLayout).toBe("floating");
    expect(result.current.widgetStyle).toBe("classic");
    expect(result.current.zenPeek).toBe(true);
    expect(document.documentElement.dataset.chromeLayout).toBe("floating");
    expect(document.documentElement.dataset.widgetStyle).toBe("classic");
    expect(document.documentElement.dataset.zenPeek).toBe("true");
    expect(eventCount).toBeGreaterThanOrEqual(3);

    // Persisted JSON must NOT store ephemeral zenPeek
    const rawSaved = JSON.parse(
      window.localStorage.getItem(UI_STYLE_STORAGE_KEY) ?? "{}",
    ) as Record<string, unknown>;
    expect(rawSaved.chromeLayout).toBe("floating");
    expect(rawSaved.widgetStyle).toBe("classic");
    expect("zenPeek" in rawSaved).toBe(false);

    // Simulating fresh reload clears dataset.zenPeek -> defaults back to false
    act(() => {
      delete document.documentElement.dataset.zenPeek;
      window.dispatchEvent(new CustomEvent(UI_STYLE_CHANGE_EVENT));
    });
    expect(result.current.zenPeek).toBe(false);

    act(() => {
      toggleChromeLayout();
      toggleWidgetStyle();
      toggleZenPeek();
      toggleBentoWidget("modelQuota");
    });
    expect(result.current.chromeLayout).toBe("docked");
    expect(result.current.widgetStyle).toBe("bento");
    expect(result.current.zenPeek).toBe(true);
    expect(result.current.enabledWidgets.modelQuota).toBe(false);

    act(() => {
      resetBentoWidgets();
    });
    expect(result.current.enabledWidgets.modelQuota).toBe(true);

    window.removeEventListener(UI_STYLE_CHANGE_EVENT, onChange);
  });

  it("ticks live 1s Pomodoro countdown while running, pauses/resumes accurately, and completes session on expiry", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-13T10:00:00Z"));

    const { result } = renderHook(() => usePomodoroCountdown());
    expect(result.current.isRunning).toBe(false);
    expect(result.current.formattedClock).toBe("25:00");

    act(() => {
      selectPomodoroPreset(15);
    });
    expect(result.current.formattedClock).toBe("15:00");

    act(() => {
      startPausePomodoro(Date.now());
    });
    expect(result.current.isRunning).toBe(true);

    act(() => {
      vi.advanceTimersByTime(65_000);
    });
    expect(result.current.formattedClock).toBe("13:55");

    // Pause preserves remaining time
    act(() => {
      startPausePomodoro(Date.now());
    });
    expect(result.current.isRunning).toBe(false);
    expect(result.current.pomodoro.status).toBe("paused");
    expect(formatPomodoroClock(result.current.remainingMs)).toBe("13:55");

    // Resume and advance past targetEndAtMs -> auto-completes and increments completedSessionsToday
    act(() => {
      startPausePomodoro(Date.now());
    });
    expect(result.current.isRunning).toBe(true);

    act(() => {
      vi.advanceTimersByTime(14 * 60 * 1000);
    });
    expect(result.current.isRunning).toBe(false);
    expect(result.current.pomodoro.status).toBe("completed");
    expect(result.current.pomodoro.completedSessionsToday).toBe(1);
    expect(result.current.formattedClock).toBe("00:00");
    expect(completeExpiredPomodoroIfNeeded(Date.now())).toBe(false);

    act(() => {
      resetPomodoro();
    });
    expect(result.current.pomodoro.status).toBe("idle");
    expect(result.current.formattedClock).toBe("15:00");
  });

  it("shares a single 1s Pomodoro ticker across multiple mounted consumers and records focus telemetry on expiry", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 11, 13, 10, 0, 0));
    const setIntervalSpy = vi.spyOn(window, "setInterval");

    const first = renderHook(() => usePomodoroCountdown());
    const second = renderHook(() => usePomodoroCountdown());

    act(() => {
      selectPomodoroPreset(15);
      startPausePomodoro(Date.now());
    });

    expect(setIntervalSpy).toHaveBeenCalledTimes(1);

    act(() => {
      vi.advanceTimersByTime(15 * 60 * 1000);
    });

    expect(first.result.current.pomodoro.status).toBe("completed");
    expect(second.result.current.pomodoro.status).toBe("completed");
    expect(first.result.current.todayCompletedSessions).toBe(1);
    expect(getFocusTelemetrySnapshot().byDate["2026-12-13"]).toEqual({
      minutes: 15,
      sessions: 1,
    });
    setIntervalSpy.mockRestore();
  });
});
