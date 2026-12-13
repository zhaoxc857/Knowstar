import { useCallback, useEffect, useState, useSyncExternalStore } from "react";

export const UI_STYLE_STORAGE_KEY = "knowstar.uiStyle.v1";
export const UI_STYLE_CHANGE_EVENT = "knowstar:ui-style-change";
export const FOCUS_TELEMETRY_STORAGE_KEY = "knowstar.focusTelemetry.v1";
export const FOCUS_TELEMETRY_CHANGE_EVENT = "knowstar:focus-telemetry-change";

export interface FocusDayRecord {
  minutes: number;
  sessions: number;
}

export interface FocusTelemetryState {
  version: 1;
  byDate: Record<string, FocusDayRecord>;
  pendingCompletionMinutes: number | null;
  pendingCompletionDateYmd: string;
}

export const DEFAULT_FOCUS_TELEMETRY_STATE: FocusTelemetryState = {
  version: 1,
  byDate: {},
  pendingCompletionMinutes: null,
  pendingCompletionDateYmd: "",
};

const YMD_PATTERN = /^\d{4}-\d{2}-\d{2}$/;
const MAX_STORED_FOCUS_DAYS = 90;

export type WidgetStyleMode = "bento" | "classic";
export type ChromeLayoutMode = "docked" | "floating";
export type BentoWidgetId =
  | "todayPulse"
  | "pomodoro"
  | "libraryTelemetry"
  | "modelQuota"
  | "activePipeline";

export const ALL_BENTO_WIDGET_IDS: readonly BentoWidgetId[] = [
  "todayPulse",
  "pomodoro",
  "libraryTelemetry",
  "modelQuota",
  "activePipeline",
] as const;

export type PomodoroPresetMinutes = 25 | 45 | 15;
export type PomodoroStatus = "idle" | "running" | "paused" | "completed";

export interface PomodoroState {
  presetMinutes: PomodoroPresetMinutes;
  status: PomodoroStatus;
  remainingMs: number;
  targetEndAtMs: number | null;
  completedSessionsToday: number;
  lastSessionDateYmd: string;
}

export interface UiStylePersistedState {
  version: 1;
  widgetStyle: WidgetStyleMode;
  chromeLayout: ChromeLayoutMode;
  enabledWidgets: Record<BentoWidgetId, boolean>;
  pomodoro: PomodoroState;
}

export const DEFAULT_ENABLED_WIDGETS: Record<BentoWidgetId, boolean> = {
  todayPulse: true,
  pomodoro: true,
  libraryTelemetry: true,
  modelQuota: true,
  activePipeline: true,
};

export const DEFAULT_UI_STYLE_STATE: UiStylePersistedState = {
  version: 1,
  widgetStyle: "bento",
  chromeLayout: "docked",
  enabledWidgets: { ...DEFAULT_ENABLED_WIDGETS },
  pomodoro: {
    presetMinutes: 25,
    status: "idle",
    remainingMs: 25 * 60 * 1000,
    targetEndAtMs: null,
    completedSessionsToday: 0,
    lastSessionDateYmd: "",
  },
};

function formatBridgeLocalYmd(d = new Date()): string {
  const year = d.getFullYear();
  const month = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function shiftLocalYmd(ymd: string, deltaDays: number): string {
  const [y, m, d] = ymd.split("-").map(Number);
  const shifted = new Date(y, (m || 1) - 1, (d || 1) + deltaDays);
  return formatBridgeLocalYmd(shifted);
}

export function computeFocusStreak(
  byDate: Record<string, FocusDayRecord>,
  todayYmd: string,
): number {
  if (!YMD_PATTERN.test(todayYmd)) return 0;
  let cursor =
    (byDate[todayYmd]?.minutes ?? 0) > 0
      ? todayYmd
      : (byDate[shiftLocalYmd(todayYmd, -1)]?.minutes ?? 0) > 0
        ? shiftLocalYmd(todayYmd, -1)
        : null;
  if (!cursor) return 0;

  let streak = 0;
  while (cursor && (byDate[cursor]?.minutes ?? 0) > 0 && streak < 3650) {
    streak += 1;
    cursor = shiftLocalYmd(cursor, -1);
  }
  return streak;
}

export function parseFocusTelemetryState(raw: string | null): FocusTelemetryState {
  if (!raw) return DEFAULT_FOCUS_TELEMETRY_STATE;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isRecord(parsed)) return DEFAULT_FOCUS_TELEMETRY_STATE;

    const rawByDate = isRecord(parsed.byDate) ? parsed.byDate : {};
    const byDate: Record<string, FocusDayRecord> = {};
    for (const [key, val] of Object.entries(rawByDate)) {
      if (!YMD_PATTERN.test(key) || !isRecord(val)) continue;
      const minutes =
        typeof val.minutes === "number" && Number.isFinite(val.minutes) && val.minutes > 0
          ? Math.round(val.minutes)
          : 0;
      const sessions =
        typeof val.sessions === "number" && Number.isFinite(val.sessions) && val.sessions > 0
          ? Math.floor(val.sessions)
          : 0;
      if (minutes > 0 || sessions > 0) {
        byDate[key] = { minutes, sessions };
      }
    }

    const pendingCompletionMinutes =
      typeof parsed.pendingCompletionMinutes === "number" &&
      Number.isFinite(parsed.pendingCompletionMinutes) &&
      parsed.pendingCompletionMinutes > 0
        ? Math.round(parsed.pendingCompletionMinutes)
        : null;
    const pendingCompletionDateYmd =
      typeof parsed.pendingCompletionDateYmd === "string" &&
      YMD_PATTERN.test(parsed.pendingCompletionDateYmd)
        ? parsed.pendingCompletionDateYmd
        : "";

    return {
      version: 1,
      byDate,
      pendingCompletionMinutes: pendingCompletionDateYmd ? pendingCompletionMinutes : null,
      pendingCompletionDateYmd: pendingCompletionMinutes ? pendingCompletionDateYmd : "",
    };
  } catch {
    return DEFAULT_FOCUS_TELEMETRY_STATE;
  }
}

function readRawFocusTelemetryStorage(): string | null {
  try {
    if (typeof window === "undefined" || !window.localStorage) {
      return null;
    }
    return window.localStorage.getItem(FOCUS_TELEMETRY_STORAGE_KEY);
  } catch {
    return null;
  }
}

let cachedFocusRaw: string | null | undefined = undefined;
let cachedFocusSnapshot: FocusTelemetryState = DEFAULT_FOCUS_TELEMETRY_STATE;

export function getFocusTelemetrySnapshot(): FocusTelemetryState {
  const raw = readRawFocusTelemetryStorage();
  if (raw === cachedFocusRaw) {
    return cachedFocusSnapshot;
  }
  const parsed = parseFocusTelemetryState(raw);
  cachedFocusRaw = raw;
  cachedFocusSnapshot = parsed;
  return cachedFocusSnapshot;
}

function getFocusServerSnapshot(): FocusTelemetryState {
  return DEFAULT_FOCUS_TELEMETRY_STATE;
}

function writeFocusTelemetryState(
  updater: (prev: FocusTelemetryState) => FocusTelemetryState,
): FocusTelemetryState {
  const prev = getFocusTelemetrySnapshot();
  const rawNext = updater(prev);
  const dateKeys = Object.keys(rawNext.byDate).sort();
  let nextByDate = rawNext.byDate;
  if (dateKeys.length > MAX_STORED_FOCUS_DAYS) {
    nextByDate = {};
    for (const k of dateKeys.slice(-MAX_STORED_FOCUS_DAYS)) {
      nextByDate[k] = rawNext.byDate[k];
    }
  }
  const next: FocusTelemetryState = {
    ...rawNext,
    byDate: nextByDate,
  };
  const serialized = JSON.stringify(next);
  cachedFocusRaw = serialized;
  cachedFocusSnapshot = next;
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(FOCUS_TELEMETRY_STORAGE_KEY, serialized);
    }
  } catch {
    // Ignore storage quota errors while preserving in-memory snapshot
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(FOCUS_TELEMETRY_CHANGE_EVENT));
  }
  return next;
}

export function subscribeFocusTelemetry(onStoreChange: () => void): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  const handleCustom = () => onStoreChange();
  const handleStorage = (e: StorageEvent) => {
    if (e.key === null || e.key === FOCUS_TELEMETRY_STORAGE_KEY) {
      onStoreChange();
    }
  };
  window.addEventListener(FOCUS_TELEMETRY_CHANGE_EVENT, handleCustom);
  window.addEventListener("storage", handleStorage);
  return () => {
    window.removeEventListener(FOCUS_TELEMETRY_CHANGE_EVENT, handleCustom);
    window.removeEventListener("storage", handleStorage);
  };
}

export function recordFocusSessionCompletion(
  minutes: number,
  nowMs = Date.now(),
  sessionDelta = 1,
): FocusTelemetryState {
  const safeMinutes = Math.max(1, Math.round(minutes));
  const safeSessions = Math.max(1, Math.floor(sessionDelta));
  const todayYmd = formatBridgeLocalYmd(new Date(nowMs));
  return writeFocusTelemetryState((prev) => {
    const existing = prev.byDate[todayYmd] ?? { minutes: 0, sessions: 0 };
    return {
      version: 1,
      byDate: {
        ...prev.byDate,
        [todayYmd]: {
          minutes: existing.minutes + safeMinutes,
          sessions: existing.sessions + safeSessions,
        },
      },
      pendingCompletionMinutes: safeMinutes,
      pendingCompletionDateYmd: todayYmd,
    };
  });
}

export function dismissPendingFocusCompletion(): FocusTelemetryState {
  return writeFocusTelemetryState((prev) => {
    if (prev.pendingCompletionMinutes === null && !prev.pendingCompletionDateYmd) {
      return prev;
    }
    return {
      ...prev,
      pendingCompletionMinutes: null,
      pendingCompletionDateYmd: "",
    };
  });
}

export function reconcileExternalPomodoroCompletion(
  pomodoro: PomodoroState,
  nowMs = Date.now(),
): boolean {
  const todayYmd = formatBridgeLocalYmd(new Date(nowMs));
  if (
    pomodoro.status !== "completed" ||
    pomodoro.lastSessionDateYmd !== todayYmd ||
    pomodoro.completedSessionsToday <= 0
  ) {
    return false;
  }
  const telemetry = getFocusTelemetrySnapshot();
  const recordedSessions = telemetry.byDate[todayYmd]?.sessions ?? 0;
  const missingSessions = pomodoro.completedSessionsToday - recordedSessions;
  if (missingSessions <= 0) {
    return false;
  }
  recordFocusSessionCompletion(
    missingSessions * pomodoro.presetMinutes,
    nowMs,
    missingSessions,
  );
  return true;
}

export function formatPomodoroMmSs(remainingMs: number): string {
  const totalSec = Math.max(0, Math.ceil(remainingMs / 1000));
  const mins = Math.floor(totalSec / 60);
  const secs = totalSec % 60;
  return `${String(mins).padStart(2, "0")}:${String(secs).padStart(2, "0")}`;
}

function isRecord(val: unknown): val is Record<string, unknown> {
  return typeof val === "object" && val !== null && !Array.isArray(val);
}

function parsePresetMinutes(val: unknown): PomodoroPresetMinutes {
  return val === 25 || val === 45 || val === 15 ? val : 25;
}

function parsePomodoroStatus(val: unknown): PomodoroStatus {
  return val === "idle" || val === "running" || val === "paused" || val === "completed"
    ? val
    : "idle";
}

export function parseUiStyleState(raw: string | null): UiStylePersistedState {
  if (!raw) {
    return DEFAULT_UI_STYLE_STATE;
  }
  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isRecord(parsed)) {
      return DEFAULT_UI_STYLE_STATE;
    }

    const widgetStyle: WidgetStyleMode =
      parsed.widgetStyle === "classic" || parsed.widgetStyle === "bento"
        ? parsed.widgetStyle
        : "bento";
    const chromeLayout: ChromeLayoutMode =
      parsed.chromeLayout === "floating" || parsed.chromeLayout === "docked"
        ? parsed.chromeLayout
        : "docked";

    const rawEnabled = isRecord(parsed.enabledWidgets) ? parsed.enabledWidgets : {};
    const enabledWidgets: Record<BentoWidgetId, boolean> = {
      todayPulse:
        typeof rawEnabled.todayPulse === "boolean"
          ? rawEnabled.todayPulse
          : DEFAULT_ENABLED_WIDGETS.todayPulse,
      pomodoro:
        typeof rawEnabled.pomodoro === "boolean"
          ? rawEnabled.pomodoro
          : DEFAULT_ENABLED_WIDGETS.pomodoro,
      libraryTelemetry:
        typeof rawEnabled.libraryTelemetry === "boolean"
          ? rawEnabled.libraryTelemetry
          : DEFAULT_ENABLED_WIDGETS.libraryTelemetry,
      modelQuota:
        typeof rawEnabled.modelQuota === "boolean"
          ? rawEnabled.modelQuota
          : DEFAULT_ENABLED_WIDGETS.modelQuota,
      activePipeline:
        typeof rawEnabled.activePipeline === "boolean"
          ? rawEnabled.activePipeline
          : DEFAULT_ENABLED_WIDGETS.activePipeline,
    };

    const rawPom = isRecord(parsed.pomodoro) ? parsed.pomodoro : {};
    const presetMinutes = parsePresetMinutes(rawPom.presetMinutes);
    let status = parsePomodoroStatus(rawPom.status);
    const defaultDuration = presetMinutes * 60 * 1000;
    const remainingMs =
      typeof rawPom.remainingMs === "number" &&
      Number.isFinite(rawPom.remainingMs) &&
      rawPom.remainingMs >= 0
        ? rawPom.remainingMs
        : defaultDuration;
    const targetEndAtMs =
      typeof rawPom.targetEndAtMs === "number" && Number.isFinite(rawPom.targetEndAtMs)
        ? rawPom.targetEndAtMs
        : null;
    if (status === "running" && targetEndAtMs === null) {
      status = "paused";
    }
    const completedSessionsToday =
      typeof rawPom.completedSessionsToday === "number" &&
      Number.isFinite(rawPom.completedSessionsToday) &&
      rawPom.completedSessionsToday >= 0
        ? Math.floor(rawPom.completedSessionsToday)
        : 0;
    const lastSessionDateYmd =
      typeof rawPom.lastSessionDateYmd === "string" ? rawPom.lastSessionDateYmd : "";

    return {
      version: 1,
      widgetStyle,
      chromeLayout,
      enabledWidgets,
      pomodoro: {
        presetMinutes,
        status,
        remainingMs,
        targetEndAtMs: status === "running" ? targetEndAtMs : null,
        completedSessionsToday,
        lastSessionDateYmd,
      },
    };
  } catch {
    return DEFAULT_UI_STYLE_STATE;
  }
}

function readRawStorage(): string | null {
  try {
    if (typeof window === "undefined" || !window.localStorage) {
      return null;
    }
    return window.localStorage.getItem(UI_STYLE_STORAGE_KEY);
  } catch {
    return null;
  }
}

export function syncUiStyleDataset(state: UiStylePersistedState): void {
  if (typeof document !== "undefined" && document.documentElement) {
    document.documentElement.dataset.widgetStyle = state.widgetStyle;
    document.documentElement.dataset.chromeLayout = state.chromeLayout;
  }
}

let cachedRaw: string | null | undefined = undefined;
let cachedSnapshot: UiStylePersistedState = DEFAULT_UI_STYLE_STATE;

export function getUiStyleSnapshot(): UiStylePersistedState {
  const raw = readRawStorage();
  if (raw === cachedRaw) {
    return cachedSnapshot;
  }
  const parsed = parseUiStyleState(raw);
  cachedRaw = raw;
  cachedSnapshot = parsed;
  syncUiStyleDataset(parsed);
  return cachedSnapshot;
}

function getServerSnapshot(): UiStylePersistedState {
  return DEFAULT_UI_STYLE_STATE;
}

function writeUiStyleState(
  updater: (prev: UiStylePersistedState) => UiStylePersistedState,
): UiStylePersistedState {
  const prev = getUiStyleSnapshot();
  const next = updater(prev);
  const serialized = JSON.stringify(next);
  cachedRaw = serialized;
  cachedSnapshot = next;
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(UI_STYLE_STORAGE_KEY, serialized);
    }
  } catch {
    // Ignore storage quota errors while preserving in-memory snapshot
  }
  syncUiStyleDataset(next);
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent(UI_STYLE_CHANGE_EVENT));
  }
  return next;
}

export function subscribeUiStyle(onStoreChange: () => void): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  const handleCustom = () => onStoreChange();
  const handleStorage = (e: StorageEvent) => {
    if (e.key === null || e.key === UI_STYLE_STORAGE_KEY) {
      onStoreChange();
    }
  };
  window.addEventListener(UI_STYLE_CHANGE_EVENT, handleCustom);
  window.addEventListener("storage", handleStorage);
  return () => {
    window.removeEventListener(UI_STYLE_CHANGE_EVENT, handleCustom);
    window.removeEventListener("storage", handleStorage);
  };
}

export function setWidgetStyle(widgetStyle: WidgetStyleMode): void {
  writeUiStyleState((prev) =>
    prev.widgetStyle === widgetStyle ? prev : { ...prev, widgetStyle },
  );
}

export function toggleWidget(widgetId: BentoWidgetId): void {
  writeUiStyleState((prev) => ({
    ...prev,
    enabledWidgets: {
      ...prev.enabledWidgets,
      [widgetId]: !prev.enabledWidgets[widgetId],
    },
  }));
}

export function resetWidgets(): void {
  writeUiStyleState((prev) => ({
    ...prev,
    enabledWidgets: { ...DEFAULT_ENABLED_WIDGETS },
  }));
}

export function selectPomodoroPreset(presetMinutes: PomodoroPresetMinutes): void {
  writeUiStyleState((prev) => ({
    ...prev,
    pomodoro: {
      ...prev.pomodoro,
      presetMinutes,
      status: "idle",
      remainingMs: presetMinutes * 60 * 1000,
      targetEndAtMs: null,
    },
  }));
}

export function startPausePomodoro(nowMs = Date.now()): void {
  writeUiStyleState((prev) => {
    const todayYmd = formatBridgeLocalYmd(new Date(nowMs));
    const sessionsToday =
      prev.pomodoro.lastSessionDateYmd === todayYmd
        ? prev.pomodoro.completedSessionsToday
        : 0;

    if (prev.pomodoro.status === "running") {
      const remaining =
        prev.pomodoro.targetEndAtMs !== null
          ? Math.max(0, prev.pomodoro.targetEndAtMs - nowMs)
          : prev.pomodoro.remainingMs;
      return {
        ...prev,
        pomodoro: {
          ...prev.pomodoro,
          status: "paused",
          remainingMs: remaining,
          targetEndAtMs: null,
          completedSessionsToday: sessionsToday,
          lastSessionDateYmd: todayYmd,
        },
      };
    }

    const baseDurationMs =
      prev.pomodoro.status === "completed" || prev.pomodoro.remainingMs <= 0
        ? prev.pomodoro.presetMinutes * 60 * 1000
        : prev.pomodoro.remainingMs;

    return {
      ...prev,
      pomodoro: {
        ...prev.pomodoro,
        status: "running",
        remainingMs: baseDurationMs,
        targetEndAtMs: nowMs + baseDurationMs,
        completedSessionsToday: sessionsToday,
        lastSessionDateYmd: todayYmd,
      },
    };
  });
}

export function resetPomodoro(): void {
  writeUiStyleState((prev) => ({
    ...prev,
    pomodoro: {
      ...prev.pomodoro,
      status: "idle",
      remainingMs: prev.pomodoro.presetMinutes * 60 * 1000,
      targetEndAtMs: null,
    },
  }));
}

export function completePomodoroIfDue(nowMs = Date.now()): boolean {
  const current = getUiStyleSnapshot();
  if (
    current.pomodoro.status !== "running" ||
    current.pomodoro.targetEndAtMs === null ||
    nowMs < current.pomodoro.targetEndAtMs
  ) {
    return false;
  }

  let completed = false;
  let completedPresetMinutes = current.pomodoro.presetMinutes;
  writeUiStyleState((prev) => {
    if (
      prev.pomodoro.status !== "running" ||
      prev.pomodoro.targetEndAtMs === null ||
      nowMs < prev.pomodoro.targetEndAtMs
    ) {
      return prev;
    }
    completed = true;
    completedPresetMinutes = prev.pomodoro.presetMinutes;
    const todayYmd = formatBridgeLocalYmd(new Date(nowMs));
    const priorSessions =
      prev.pomodoro.lastSessionDateYmd === todayYmd
        ? prev.pomodoro.completedSessionsToday
        : 0;
    return {
      ...prev,
      pomodoro: {
        ...prev.pomodoro,
        status: "completed",
        remainingMs: 0,
        targetEndAtMs: null,
        completedSessionsToday: priorSessions + 1,
        lastSessionDateYmd: todayYmd,
      },
    };
  });
  if (completed) {
    recordFocusSessionCompletion(completedPresetMinutes, nowMs, 1);
  }
  return completed;
}

export function useHomeUiBridge() {
  const state = useSyncExternalStore(
    subscribeUiStyle,
    getUiStyleSnapshot,
    getServerSnapshot,
  );
  const focusTelemetry = useSyncExternalStore(
    subscribeFocusTelemetry,
    getFocusTelemetrySnapshot,
    getFocusServerSnapshot,
  );
  const [nowMs, setNowMs] = useState<number>(() => Date.now());

  useEffect(() => {
    syncUiStyleDataset(state);
  }, [state]);

  useEffect(() => {
    if (state.pomodoro.status === "completed") {
      reconcileExternalPomodoroCompletion(state.pomodoro, Date.now());
    }
  }, [
    state.pomodoro,
    state.pomodoro.status,
    state.pomodoro.completedSessionsToday,
    state.pomodoro.lastSessionDateYmd,
  ]);

  useEffect(() => {
    if (state.pomodoro.status !== "running" || state.pomodoro.targetEndAtMs === null) {
      return;
    }
    const tick = () => {
      const currentNow = Date.now();
      setNowMs(currentNow);
      completePomodoroIfDue(currentNow);
    };
    tick();
    const timerId = window.setInterval(tick, 1000);
    return () => window.clearInterval(timerId);
  }, [state.pomodoro.status, state.pomodoro.targetEndAtMs]);

  const liveRemainingMs =
    state.pomodoro.status === "running" && state.pomodoro.targetEndAtMs !== null
      ? Math.max(0, state.pomodoro.targetEndAtMs - nowMs)
      : state.pomodoro.remainingMs;

  const todayYmd = formatBridgeLocalYmd(new Date(nowMs));
  const todayCompletedSessions =
    state.pomodoro.lastSessionDateYmd === todayYmd
      ? state.pomodoro.completedSessionsToday
      : 0;
  const todayFocusMinutes = focusTelemetry.byDate[todayYmd]?.minutes ?? 0;
  const focusStreakDays = computeFocusStreak(focusTelemetry.byDate, todayYmd);
  const pendingCompletionMinutes =
    focusTelemetry.pendingCompletionDateYmd === todayYmd
      ? focusTelemetry.pendingCompletionMinutes
      : null;

  const handleStartPause = useCallback(() => {
    const currentNow = Date.now();
    setNowMs(currentNow);
    startPausePomodoro(currentNow);
  }, []);

  return {
    state,
    widgetStyle: state.widgetStyle,
    chromeLayout: state.chromeLayout,
    enabledWidgets: state.enabledWidgets,
    pomodoro: state.pomodoro,
    liveRemainingMs,
    todayCompletedSessions,
    focusTelemetry,
    todayFocusMinutes,
    focusStreakDays,
    pendingCompletionMinutes,
    todayYmd,
    setWidgetStyle,
    toggleWidget,
    resetWidgets,
    selectPomodoroPreset,
    startPausePomodoro: handleStartPause,
    resetPomodoro,
    dismissPendingFocusCompletion,
  };
}
