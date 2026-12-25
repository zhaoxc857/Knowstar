import { useEffect, useState, useSyncExternalStore } from "react";

export const UI_STYLE_STORAGE_KEY = "knowstar.uiStyle.v1";
// The floating window must never write a stale copy of the main window's layout.
export const POMODORO_STORAGE_KEY = "knowstar.pomodoro.v1";
export const SHORT_BREAK_MINUTES = 5;
export const UI_STYLE_CHANGE_EVENT = "knowstar:ui-style-change";
export const FOCUS_TELEMETRY_STORAGE_KEY = "knowstar.focusTelemetry.v1";
const FOCUS_TELEMETRY_CHANGE_EVENT = "knowstar:focus-telemetry-change";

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
export type PomodoroPresetMinutes = 25 | 45 | 15;
export type PomodoroPhase = "focus" | "break";
export type PomodoroStatus = "idle" | "running" | "paused" | "completed";

export interface PomodoroState {
  phase: PomodoroPhase;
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

export interface UiStyleSnapshot extends UiStylePersistedState {
  zenPeek: boolean;
}

export interface FocusDayRecord {
  minutes: number;
  sessions: number;
}

export interface FocusTelemetryState {
  version: 1;
  lastPomodoroEndAtMs?: number;
  byDate: Record<string, FocusDayRecord>;
  pendingCompletionMinutes: number | null;
  pendingCompletionDateYmd: string;
}

export const BENTO_WIDGET_IDS: readonly BentoWidgetId[] = [
  "todayPulse",
  "pomodoro",
  "libraryTelemetry",
  "modelQuota",
  "activePipeline",
] as const;

const DEFAULT_ENABLED_WIDGETS: Record<BentoWidgetId, boolean> = {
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
    phase: "focus",
    presetMinutes: 25,
    status: "idle",
    remainingMs: 25 * 60 * 1000,
    targetEndAtMs: null,
    completedSessionsToday: 0,
    lastSessionDateYmd: "",
  },
};

const DEFAULT_FOCUS_TELEMETRY_STATE: FocusTelemetryState = {
  version: 1,
  byDate: {},
  pendingCompletionMinutes: null,
  pendingCompletionDateYmd: "",
};

function formatLocalYmd(date = new Date()): string {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

function shiftLocalYmd(ymd: string, deltaDays: number): string {
  const [y, m, d] = ymd.split("-").map(Number);
  const shifted = new Date(y, (m || 1) - 1, (d || 1) + deltaDays);
  return formatLocalYmd(shifted);
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function sanitizePresetMinutes(value: unknown): PomodoroPresetMinutes {
  return value === 45 || value === 15 || value === 25 ? value : 25;
}

function sanitizePomodoroStatus(value: unknown): PomodoroStatus {
  return value === "running" ||
    value === "paused" ||
    value === "completed" ||
    value === "idle"
    ? value
    : "idle";
}

function durationMs(phase: PomodoroPhase, minutes: PomodoroPresetMinutes): number {
  return (phase === "break" ? SHORT_BREAK_MINUTES : minutes) * 60_000;
}

function parsePomodoro(value: unknown): PomodoroState {
  const raw = isPlainRecord(value) ? value : {};
  const phase = raw.phase === "break" ? "break" : "focus";
  const presetMinutes = sanitizePresetMinutes(raw.presetMinutes);
  const duration = durationMs(phase, presetMinutes);
  const target = typeof raw.targetEndAtMs === "number" &&
    Number.isSafeInteger(raw.targetEndAtMs) && raw.targetEndAtMs > 0
    ? raw.targetEndAtMs : null;
  let status = sanitizePomodoroStatus(raw.status);
  if (status === "running" && target === null) status = "paused";
  const remaining = typeof raw.remainingMs === "number" && Number.isFinite(raw.remainingMs)
    ? Math.max(0, Math.min(duration, Math.round(raw.remainingMs)))
    : duration;
  return {
    phase,
    presetMinutes,
    status,
    remainingMs: status === "completed" ? 0 : status === "idle" ? duration : remaining,
    targetEndAtMs: status === "running" ? target : null,
    completedSessionsToday: typeof raw.completedSessionsToday === "number" &&
      Number.isSafeInteger(raw.completedSessionsToday) && raw.completedSessionsToday >= 0
        ? raw.completedSessionsToday : 0,
    lastSessionDateYmd: typeof raw.lastSessionDateYmd === "string" ? raw.lastSessionDateYmd : "",
  };
}

function parseUiStylePersistedState(raw: string | null): UiStylePersistedState {
  if (!raw) {
    return {
      ...DEFAULT_UI_STYLE_STATE,
      enabledWidgets: { ...DEFAULT_ENABLED_WIDGETS },
      pomodoro: { ...DEFAULT_UI_STYLE_STATE.pomodoro },
    };
  }

  try {
    const parsed: unknown = JSON.parse(raw);
    if (!isPlainRecord(parsed)) {
      throw new Error("Invalid UI style JSON root");
    }

    const widgetStyle: WidgetStyleMode =
      parsed.widgetStyle === "classic" ? "classic" : "bento";
    const chromeLayout: ChromeLayoutMode =
      parsed.chromeLayout === "floating" ? "floating" : "docked";

    const rawWidgets = isPlainRecord(parsed.enabledWidgets)
      ? parsed.enabledWidgets
      : {};
    const enabledWidgets: Record<BentoWidgetId, boolean> = {
      todayPulse:
        typeof rawWidgets.todayPulse === "boolean"
          ? rawWidgets.todayPulse
          : DEFAULT_ENABLED_WIDGETS.todayPulse,
      pomodoro:
        typeof rawWidgets.pomodoro === "boolean"
          ? rawWidgets.pomodoro
          : DEFAULT_ENABLED_WIDGETS.pomodoro,
      libraryTelemetry:
        typeof rawWidgets.libraryTelemetry === "boolean"
          ? rawWidgets.libraryTelemetry
          : DEFAULT_ENABLED_WIDGETS.libraryTelemetry,
      modelQuota:
        typeof rawWidgets.modelQuota === "boolean"
          ? rawWidgets.modelQuota
          : DEFAULT_ENABLED_WIDGETS.modelQuota,
      activePipeline:
        typeof rawWidgets.activePipeline === "boolean"
          ? rawWidgets.activePipeline
          : DEFAULT_ENABLED_WIDGETS.activePipeline,
    };

    return {
      version: 1,
      widgetStyle,
      chromeLayout,
      enabledWidgets,
      // Existing installations stored the timer here before it had a window.
      pomodoro: parsePomodoro(parsed.pomodoro),
    };
  } catch {
    return {
      ...DEFAULT_UI_STYLE_STATE,
      enabledWidgets: { ...DEFAULT_ENABLED_WIDGETS },
      pomodoro: { ...DEFAULT_UI_STYLE_STATE.pomodoro },
    };
  }
}

function readRawStorage(key: string): string | null {
  try {
    if (typeof window === "undefined") return null;
    return window.localStorage?.getItem(key) ?? null;
  } catch {
    return null;
  }
}

function readZenPeekFromDataset(): boolean {
  if (typeof document === "undefined") return false;
  return document.documentElement.dataset.zenPeek === "true";
}

function syncUiStyleDataset(snapshot: UiStyleSnapshot): void {
  if (typeof document === "undefined") return;
  const ds = document.documentElement.dataset;
  ds.widgetStyle = snapshot.widgetStyle;
  ds.chromeLayout = snapshot.chromeLayout;
  ds.zenPeek = snapshot.zenPeek ? "true" : "false";
}

function dispatchWindowEvent(eventName: string): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent(eventName));
}

const UNINITIALIZED = Symbol("uninitialized");
let cachedRawStorage: string | null | typeof UNINITIALIZED = UNINITIALIZED;
let cachedTimerRaw: string | null | typeof UNINITIALIZED = UNINITIALIZED;
let cachedZenPeek = false;
let cachedSnapshot: UiStyleSnapshot = {
  ...DEFAULT_UI_STYLE_STATE,
  enabledWidgets: { ...DEFAULT_ENABLED_WIDGETS },
  pomodoro: { ...DEFAULT_UI_STYLE_STATE.pomodoro },
  zenPeek: false,
};

export function getUiStyleSnapshot(): UiStyleSnapshot {
  const raw = readRawStorage(UI_STYLE_STORAGE_KEY);
  const timerRaw = readRawStorage(POMODORO_STORAGE_KEY);
  const zenPeek = readZenPeekFromDataset();
  if (raw === cachedRawStorage && timerRaw === cachedTimerRaw && zenPeek === cachedZenPeek) {
    return cachedSnapshot;
  }
  const persisted = parseUiStylePersistedState(raw);
  if (timerRaw !== null) {
    try {
      persisted.pomodoro = parsePomodoro(JSON.parse(timerRaw));
    } catch {
      persisted.pomodoro = { ...DEFAULT_UI_STYLE_STATE.pomodoro };
    }
  }
  cachedTimerRaw = timerRaw;
  cachedRawStorage = raw;
  cachedZenPeek = zenPeek;
  cachedSnapshot = {
    ...persisted,
    zenPeek,
  };
  return cachedSnapshot;
}

function getServerSnapshot(): UiStyleSnapshot {
  return cachedSnapshot;
}

function subscribeUiStyle(onStoreChange: () => void): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  const handleChange = () => {
    const next = getUiStyleSnapshot();
    syncUiStyleDataset(next);
    onStoreChange();
  };
  const handleStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === UI_STYLE_STORAGE_KEY || event.key === POMODORO_STORAGE_KEY) {
      handleChange();
    }
  };
  window.addEventListener(UI_STYLE_CHANGE_EVENT, handleChange);
  window.addEventListener("storage", handleStorage);
  return () => {
    window.removeEventListener(UI_STYLE_CHANGE_EVENT, handleChange);
    window.removeEventListener("storage", handleStorage);
  };
}

function writePersistedState(
  updater: (prev: UiStylePersistedState) => UiStylePersistedState,
): UiStyleSnapshot {
  const current = getUiStyleSnapshot();
  const prevPersisted: UiStylePersistedState = {
    version: 1,
    widgetStyle: current.widgetStyle,
    chromeLayout: current.chromeLayout,
    enabledWidgets: { ...current.enabledWidgets },
    pomodoro: { ...current.pomodoro },
  };
  const nextPersisted = updater(prevPersisted);
  const serialized = JSON.stringify({
    ...nextPersisted,
    pomodoro: cachedTimerRaw === null ? nextPersisted.pomodoro : undefined,
  });
  try {
    if (typeof window !== "undefined") {
      window.localStorage?.setItem(UI_STYLE_STORAGE_KEY, serialized);
    }
  } catch {
    // ignore quota or sandbox errors
  }
  const zenPeek = readZenPeekFromDataset();
  cachedRawStorage = serialized;
  cachedZenPeek = zenPeek;
  cachedSnapshot = {
    ...nextPersisted,
    zenPeek,
  };
  syncUiStyleDataset(cachedSnapshot);
  dispatchWindowEvent(UI_STYLE_CHANGE_EVENT);
  return cachedSnapshot;
}

// ---------------------------------------------------------------------------
// Focus Telemetry Slice (knowstar.focusTelemetry.v1)
// ---------------------------------------------------------------------------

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
    if (!isPlainRecord(parsed)) return DEFAULT_FOCUS_TELEMETRY_STATE;

    const rawByDate = isPlainRecord(parsed.byDate) ? parsed.byDate : {};
    const byDate: Record<string, FocusDayRecord> = {};
    for (const [key, val] of Object.entries(rawByDate)) {
      if (!YMD_PATTERN.test(key) || !isPlainRecord(val)) continue;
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
      ...(typeof parsed.lastPomodoroEndAtMs === "number" && Number.isSafeInteger(parsed.lastPomodoroEndAtMs)
        ? { lastPomodoroEndAtMs: parsed.lastPomodoroEndAtMs }
        : {}),
      pendingCompletionMinutes: pendingCompletionDateYmd ? pendingCompletionMinutes : null,
      pendingCompletionDateYmd: pendingCompletionMinutes ? pendingCompletionDateYmd : "",
    };
  } catch {
    return DEFAULT_FOCUS_TELEMETRY_STATE;
  }
}

let cachedFocusRaw: string | null | typeof UNINITIALIZED = UNINITIALIZED;
let cachedFocusSnapshot: FocusTelemetryState = DEFAULT_FOCUS_TELEMETRY_STATE;

export function getFocusTelemetrySnapshot(): FocusTelemetryState {
  const raw = readRawStorage(FOCUS_TELEMETRY_STORAGE_KEY);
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
  if (rawNext === prev) return prev;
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
  cachedFocusSnapshot = next;
  try {
    if (typeof window !== "undefined" && window.localStorage) {
      window.localStorage.setItem(FOCUS_TELEMETRY_STORAGE_KEY, serialized);
      cachedFocusRaw = serialized;
    }
  } catch {
    // Ignore storage quota errors while preserving in-memory snapshot
  }
  dispatchWindowEvent(FOCUS_TELEMETRY_CHANGE_EVENT);
  pomodoroChannel?.postMessage(FOCUS_TELEMETRY_STORAGE_KEY);
  return next;
}

function subscribeFocusTelemetry(onStoreChange: () => void): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  const handleCustom = () => onStoreChange();
  const handleStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === FOCUS_TELEMETRY_STORAGE_KEY) {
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
  pomodoroEndAtMs?: number,
): FocusTelemetryState {
  const safeMinutes = Math.max(1, Math.round(minutes));
  const safeSessions = Math.max(1, Math.floor(sessionDelta));
  const todayYmd = formatLocalYmd(new Date(nowMs));
  return writeFocusTelemetryState((prev) => {
    // More than one WebView may observe the same absolute deadline.
    if (pomodoroEndAtMs !== undefined && prev.lastPomodoroEndAtMs === pomodoroEndAtMs) {
      return prev;
    }
    const existing = prev.byDate[todayYmd] ?? { minutes: 0, sessions: 0 };
    return {
      ...prev,
      ...(pomodoroEndAtMs !== undefined ? { lastPomodoroEndAtMs: pomodoroEndAtMs } : {}),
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

// ---------------------------------------------------------------------------
// Single Shared 1-Second Pomodoro Ticker
// ---------------------------------------------------------------------------

const pomodoroTickListeners = new Set<() => void>();
let pomodoroTickerId: number | null = null;
let pomodoroTickNowMs = 0;
let pomodoroChannel: BroadcastChannel | null = null;

function notifyPomodoroTickListeners(): void {
  for (const listener of pomodoroTickListeners) {
    listener();
  }
}

function stopPomodoroTicker(): void {
  if (pomodoroTickerId !== null && typeof window !== "undefined") {
    window.clearInterval(pomodoroTickerId);
    pomodoroTickerId = null;
  }
}

function syncPomodoroTicker(): void {
  if (typeof window === "undefined") return;
  const { pomodoro } = getUiStyleSnapshot();
  const shouldRun =
    pomodoroTickListeners.size > 0 &&
    pomodoro.status === "running" &&
    pomodoro.targetEndAtMs !== null;

  if (!shouldRun) {
    stopPomodoroTicker();
    if (pomodoroTickListeners.size === 0) {
      pomodoroTickNowMs = 0;
    }
    return;
  }

  if (pomodoroTickerId === null) {
    pomodoroTickNowMs = Date.now();
    completeExpiredPomodoroIfNeeded(pomodoroTickNowMs);
    const after = getUiStyleSnapshot().pomodoro;
    if (after.status !== "running" || after.targetEndAtMs === null) {
      notifyPomodoroTickListeners();
      return;
    }
    pomodoroTickerId = window.setInterval(() => {
      const tickNow = Date.now();
      pomodoroTickNowMs = tickNow;
      completeExpiredPomodoroIfNeeded(tickNow);
      syncPomodoroTicker();
      notifyPomodoroTickListeners();
    }, 1000);
  }
}

function refreshPomodoroWindow(): void {
  pomodoroTickNowMs = Date.now();
  completeExpiredPomodoroIfNeeded(pomodoroTickNowMs);
  dispatchWindowEvent(UI_STYLE_CHANGE_EVENT);
  dispatchWindowEvent(FOCUS_TELEMETRY_CHANGE_EVENT);
  notifyPomodoroTickListeners();
}

function subscribePomodoroTick(onStoreChange: () => void): () => void {
  pomodoroTickListeners.add(onStoreChange);
  if (pomodoroTickListeners.size === 1) {
    // Treat messages as invalidations, never as snapshots: a late notification
    // must read the latest persisted deadline rather than restore an old one.
    if (typeof window.BroadcastChannel === "function") {
      try {
        pomodoroChannel = new window.BroadcastChannel(POMODORO_STORAGE_KEY);
        pomodoroChannel.onmessage = refreshPomodoroWindow;
      } catch {
        // The storage event remains available in restricted WebViews.
      }
    }
    window.addEventListener("focus", refreshPomodoroWindow);
    window.addEventListener("pageshow", refreshPomodoroWindow);
    document.addEventListener("visibilitychange", refreshPomodoroWindow);
  }
  const unsubscribeStyle = subscribeUiStyle(() => {
    syncPomodoroTicker();
  });
  syncPomodoroTicker();
  return () => {
    pomodoroTickListeners.delete(onStoreChange);
    if (pomodoroTickListeners.size === 0) {
      pomodoroChannel?.close();
      pomodoroChannel = null;
      window.removeEventListener("focus", refreshPomodoroWindow);
      window.removeEventListener("pageshow", refreshPomodoroWindow);
      document.removeEventListener("visibilitychange", refreshPomodoroWindow);
    }
    unsubscribeStyle();
    syncPomodoroTicker();
  };
}

function getPomodoroTickNowSnapshot(): number {
  return pomodoroTickNowMs;
}

function getPomodoroTickServerSnapshot(): number {
  return 0;
}

// ---------------------------------------------------------------------------
// UI Style & Pomodoro Actions
// ---------------------------------------------------------------------------

export function setWidgetStyle(mode: WidgetStyleMode): UiStyleSnapshot {
  return writePersistedState((prev) =>
    prev.widgetStyle === mode ? prev : { ...prev, widgetStyle: mode },
  );
}

export function toggleWidgetStyle(): UiStyleSnapshot {
  const current = getUiStyleSnapshot();
  return setWidgetStyle(current.widgetStyle === "bento" ? "classic" : "bento");
}

export function setChromeLayout(mode: ChromeLayoutMode): UiStyleSnapshot {
  return writePersistedState((prev) =>
    prev.chromeLayout === mode ? prev : { ...prev, chromeLayout: mode },
  );
}

export function toggleChromeLayout(): UiStyleSnapshot {
  const current = getUiStyleSnapshot();
  return setChromeLayout(current.chromeLayout === "docked" ? "floating" : "docked");
}

export function setZenPeek(enabled: boolean): UiStyleSnapshot {
  if (typeof document !== "undefined") {
    document.documentElement.dataset.zenPeek = enabled ? "true" : "false";
  }
  const next = getUiStyleSnapshot();
  syncUiStyleDataset(next);
  dispatchWindowEvent(UI_STYLE_CHANGE_EVENT);
  return next;
}

export function toggleZenPeek(): UiStyleSnapshot {
  return setZenPeek(!readZenPeekFromDataset());
}

export function toggleBentoWidget(widgetId: BentoWidgetId): UiStyleSnapshot {
  return writePersistedState((prev) => ({
    ...prev,
    enabledWidgets: {
      ...prev.enabledWidgets,
      [widgetId]: !prev.enabledWidgets[widgetId],
    },
  }));
}

export function resetBentoWidgets(): UiStyleSnapshot {
  return writePersistedState((prev) => ({
    ...prev,
    enabledWidgets: { ...DEFAULT_ENABLED_WIDGETS },
  }));
}

function writePomodoro(pomodoro: PomodoroState, now = Date.now()): UiStyleSnapshot {
  const current = getUiStyleSnapshot();
  const serialized = JSON.stringify(pomodoro);
  try {
    window.localStorage.setItem(POMODORO_STORAGE_KEY, serialized);
    cachedTimerRaw = serialized;
  } catch {
    // Keep the current window usable when persistence is unavailable.
  }
  cachedSnapshot = { ...current, pomodoro };
  pomodoroTickNowMs = pomodoroTickListeners.size ? now : 0;
  dispatchWindowEvent(UI_STYLE_CHANGE_EVENT);
  pomodoroChannel?.postMessage(POMODORO_STORAGE_KEY);
  notifyPomodoroTickListeners();
  return cachedSnapshot;
}

function idleTimer(
  previous: PomodoroState,
  phase: PomodoroPhase,
  minutes = previous.presetMinutes,
): PomodoroState {
  return {
    ...previous,
    phase,
    presetMinutes: minutes,
    status: "idle",
    remainingMs: durationMs(phase, minutes),
    targetEndAtMs: null,
  };
}

export function selectPomodoroPreset(minutes: PomodoroPresetMinutes): UiStyleSnapshot {
  completeExpiredPomodoroIfNeeded();
  return writePomodoro(idleTimer(getUiStyleSnapshot().pomodoro, "focus", minutes));
}

export function selectPomodoroPhase(phase: PomodoroPhase): UiStyleSnapshot {
  completeExpiredPomodoroIfNeeded();
  return writePomodoro(idleTimer(getUiStyleSnapshot().pomodoro, phase));
}

function nextPhase(pomodoro: PomodoroState): PomodoroPhase {
  if (pomodoro.status !== "completed") return pomodoro.phase;
  return pomodoro.phase === "focus" ? "break" : "focus";
}

export function startPausePomodoro(nowMs?: number): UiStyleSnapshot {
  const now = typeof nowMs === "number" && Number.isFinite(nowMs) ? nowMs : Date.now();
  if (completeExpiredPomodoroIfNeeded(now)) return getUiStyleSnapshot();
  const { pomodoro } = getUiStyleSnapshot();
  if (pomodoro.status === "running") {
    return writePomodoro({
      ...pomodoro,
      status: "paused",
      remainingMs: getLivePomodoroRemainingMs(pomodoro, now),
      targetEndAtMs: null,
    }, now);
  }
  // An expired timer stays at 00:00 until the user explicitly starts the next phase.
  const phase = nextPhase(pomodoro);
  const remainingMs = pomodoro.status === "paused" && pomodoro.remainingMs > 0
    ? pomodoro.remainingMs
    : durationMs(phase, pomodoro.presetMinutes);
  const today = formatLocalYmd(new Date(now));
  return writePomodoro({
    ...pomodoro,
    phase,
    status: "running",
    remainingMs,
    targetEndAtMs: now + remainingMs,
    completedSessionsToday: pomodoro.lastSessionDateYmd === today ? pomodoro.completedSessionsToday : 0,
    lastSessionDateYmd: today,
  }, now);
}

export function resetPomodoro(): UiStyleSnapshot {
  completeExpiredPomodoroIfNeeded();
  const { pomodoro } = getUiStyleSnapshot();
  return writePomodoro(idleTimer(pomodoro, pomodoro.phase));
}

export function completeExpiredPomodoroIfNeeded(nowMs = Date.now()): boolean {
  const { pomodoro } = getUiStyleSnapshot();
  const endAt = pomodoro.targetEndAtMs;
  if (pomodoro.status !== "running" || endAt === null || endAt > nowMs) return false;

  // After sleep or a restart, credit the actual finishing day, not the reopening day.
  const endedOn = formatLocalYmd(new Date(endAt));
  const count = pomodoro.lastSessionDateYmd === endedOn ? pomodoro.completedSessionsToday : 0;
  const isFocus = pomodoro.phase === "focus";
  writePomodoro({
    ...pomodoro,
    status: "completed",
    remainingMs: 0,
    targetEndAtMs: null,
    completedSessionsToday: count + (isFocus ? 1 : 0),
    lastSessionDateYmd: endedOn,
  }, nowMs);
  if (isFocus) {
    recordFocusSessionCompletion(pomodoro.presetMinutes, endAt, 1, endAt);
  }
  return true;
}

function getLivePomodoroRemainingMs(
  pomodoro: PomodoroState,
  nowMs = Date.now(),
): number {
  if (pomodoro.status === "running" && pomodoro.targetEndAtMs !== null) {
    return Math.max(0, Math.min(pomodoro.remainingMs, pomodoro.targetEndAtMs - nowMs));
  }
  return Math.max(0, pomodoro.remainingMs);
}

export function formatPomodoroClock(remainingMs: number): string {
  const totalSeconds = Math.max(0, Math.ceil(remainingMs / 1000));
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  return `${String(minutes).padStart(2, "0")}:${String(seconds).padStart(2, "0")}`;
}

// ---------------------------------------------------------------------------
// React Hooks
// ---------------------------------------------------------------------------

export function useUiStyleStore(): UiStyleSnapshot {
  const snapshot = useSyncExternalStore(
    subscribeUiStyle,
    getUiStyleSnapshot,
    getServerSnapshot,
  );

  useEffect(() => {
    syncUiStyleDataset(snapshot);
  }, [snapshot]);

  return snapshot;
}

export interface LivePomodoroCountdown {
  pomodoro: PomodoroState;
  nextPhase: PomodoroPhase;
  durationMs: number;
  progressPct: number;
  isRunning: boolean;
  remainingMs: number;
  formattedClock: string;
  todayYmd: string;
  todayCompletedSessions: number;
}

export function usePomodoroCountdown(): LivePomodoroCountdown {
  const snapshot = useUiStyleStore();
  const { pomodoro } = snapshot;
  const [mountNowMs] = useState<number>(() => Date.now());
  const tickerNowMs = useSyncExternalStore(
    subscribePomodoroTick,
    getPomodoroTickNowSnapshot,
    getPomodoroTickServerSnapshot,
  );

  const effectiveNowMs = tickerNowMs > 0 ? tickerNowMs : mountNowMs;
  const remainingMs = getLivePomodoroRemainingMs(pomodoro, effectiveNowMs);
  const duration = durationMs(pomodoro.phase, pomodoro.presetMinutes);
  const todayYmd = formatLocalYmd(new Date(effectiveNowMs));
  const todayCompletedSessions =
    pomodoro.lastSessionDateYmd === todayYmd ? pomodoro.completedSessionsToday : 0;

  return {
    pomodoro,
    nextPhase: nextPhase(pomodoro),
    durationMs: duration,
    progressPct: Math.min(100, Math.max(0, (1 - remainingMs / duration) * 100)),
    isRunning: pomodoro.status === "running",
    remainingMs,
    formattedClock: formatPomodoroClock(remainingMs),
    todayYmd,
    todayCompletedSessions,
  };
}

export interface FocusTelemetryView {
  focusTelemetry: FocusTelemetryState;
  todayFocusMinutes: number;
  focusStreakDays: number;
  pendingCompletionMinutes: number | null;
}

export function useFocusTelemetry(todayYmd: string): FocusTelemetryView {
  const focusTelemetry = useSyncExternalStore(
    subscribeFocusTelemetry,
    getFocusTelemetrySnapshot,
    getFocusServerSnapshot,
  );

  const todayFocusMinutes = focusTelemetry.byDate[todayYmd]?.minutes ?? 0;
  const focusStreakDays = computeFocusStreak(focusTelemetry.byDate, todayYmd);
  const pendingCompletionMinutes =
    focusTelemetry.pendingCompletionDateYmd === todayYmd
      ? focusTelemetry.pendingCompletionMinutes
      : null;

  return {
    focusTelemetry,
    todayFocusMinutes,
    focusStreakDays,
    pendingCompletionMinutes,
  };
}
