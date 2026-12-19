import { useEffect, useState, useSyncExternalStore } from "react";

export const UI_STYLE_STORAGE_KEY = "knowstar.uiStyle.v1";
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

export interface UiStyleSnapshot extends UiStylePersistedState {
  zenPeek: boolean;
}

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

    const rawPomodoro = isPlainRecord(parsed.pomodoro) ? parsed.pomodoro : {};
    const presetMinutes = sanitizePresetMinutes(rawPomodoro.presetMinutes);
    let status = sanitizePomodoroStatus(rawPomodoro.status);
    const defaultRemainingMs = presetMinutes * 60 * 1000;
    const remainingMs =
      typeof rawPomodoro.remainingMs === "number" &&
      Number.isFinite(rawPomodoro.remainingMs) &&
      rawPomodoro.remainingMs >= 0
        ? Math.round(rawPomodoro.remainingMs)
        : defaultRemainingMs;
    const targetEndAtMs =
      typeof rawPomodoro.targetEndAtMs === "number" &&
      Number.isFinite(rawPomodoro.targetEndAtMs)
        ? Math.round(rawPomodoro.targetEndAtMs)
        : null;
    if (status === "running" && targetEndAtMs === null) {
      status = "paused";
    }
    const completedSessionsToday =
      typeof rawPomodoro.completedSessionsToday === "number" &&
      Number.isFinite(rawPomodoro.completedSessionsToday) &&
      rawPomodoro.completedSessionsToday >= 0
        ? Math.floor(rawPomodoro.completedSessionsToday)
        : 0;
    const lastSessionDateYmd =
      typeof rawPomodoro.lastSessionDateYmd === "string"
        ? rawPomodoro.lastSessionDateYmd
        : "";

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
let cachedZenPeek = false;
let cachedSnapshot: UiStyleSnapshot = {
  ...DEFAULT_UI_STYLE_STATE,
  enabledWidgets: { ...DEFAULT_ENABLED_WIDGETS },
  pomodoro: { ...DEFAULT_UI_STYLE_STATE.pomodoro },
  zenPeek: false,
};

export function getUiStyleSnapshot(): UiStyleSnapshot {
  const raw = readRawStorage(UI_STYLE_STORAGE_KEY);
  const zenPeek = readZenPeekFromDataset();
  if (raw === cachedRawStorage && zenPeek === cachedZenPeek) {
    return cachedSnapshot;
  }
  const persisted = parseUiStylePersistedState(raw);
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
    if (event.key === null || event.key === UI_STYLE_STORAGE_KEY) {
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
  const serialized = JSON.stringify(nextPersisted);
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
    if (typeof window !== "undefined") {
      window.localStorage?.setItem(FOCUS_TELEMETRY_STORAGE_KEY, serialized);
    }
  } catch {
    // Ignore storage quota errors while preserving in-memory snapshot
  }
  dispatchWindowEvent(FOCUS_TELEMETRY_CHANGE_EVENT);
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
): FocusTelemetryState {
  const safeMinutes = Math.max(1, Math.round(minutes));
  const safeSessions = Math.max(1, Math.floor(sessionDelta));
  const todayYmd = formatLocalYmd(new Date(nowMs));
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

// ---------------------------------------------------------------------------
// Single Shared 1-Second Pomodoro Ticker
// ---------------------------------------------------------------------------

const pomodoroTickListeners = new Set<() => void>();
let pomodoroTickerId: number | null = null;
let pomodoroTickNowMs = 0;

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

function subscribePomodoroTick(onStoreChange: () => void): () => void {
  pomodoroTickListeners.add(onStoreChange);
  const unsubscribeStyle = subscribeUiStyle(() => {
    syncPomodoroTicker();
  });
  syncPomodoroTicker();
  return () => {
    pomodoroTickListeners.delete(onStoreChange);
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

export function selectPomodoroPreset(
  presetMinutes: PomodoroPresetMinutes,
): UiStyleSnapshot {
  const next = writePersistedState((prev) => ({
    ...prev,
    pomodoro: {
      ...prev.pomodoro,
      presetMinutes,
      status: "idle",
      remainingMs: presetMinutes * 60 * 1000,
      targetEndAtMs: null,
    },
  }));
  syncPomodoroTicker();
  return next;
}

export function startPausePomodoro(nowMs?: number): UiStyleSnapshot {
  const safeNowMs =
    typeof nowMs === "number" && Number.isFinite(nowMs) ? nowMs : Date.now();
  const next = writePersistedState((prev) => {
    const p = prev.pomodoro;
    const todayYmd = formatLocalYmd(new Date(safeNowMs));
    const sessionsToday =
      p.lastSessionDateYmd === todayYmd ? p.completedSessionsToday : 0;

    if (p.status === "running") {
      const remaining =
        p.targetEndAtMs !== null
          ? Math.max(0, p.targetEndAtMs - safeNowMs)
          : p.remainingMs;
      return {
        ...prev,
        pomodoro: {
          ...p,
          status: "paused",
          remainingMs: remaining,
          targetEndAtMs: null,
          completedSessionsToday: sessionsToday,
          lastSessionDateYmd: todayYmd,
        },
      };
    }

    const baseRemaining =
      p.status === "completed" || p.remainingMs <= 0
        ? p.presetMinutes * 60 * 1000
        : p.remainingMs;

    return {
      ...prev,
      pomodoro: {
        ...p,
        status: "running",
        remainingMs: baseRemaining,
        targetEndAtMs: safeNowMs + baseRemaining,
        completedSessionsToday: sessionsToday,
        lastSessionDateYmd: todayYmd,
      },
    };
  });

  if (pomodoroTickListeners.size > 0) {
    pomodoroTickNowMs = safeNowMs;
    syncPomodoroTicker();
    notifyPomodoroTickListeners();
  }
  return next;
}

export function resetPomodoro(): UiStyleSnapshot {
  const next = writePersistedState((prev) => ({
    ...prev,
    pomodoro: {
      ...prev.pomodoro,
      status: "idle",
      remainingMs: prev.pomodoro.presetMinutes * 60 * 1000,
      targetEndAtMs: null,
    },
  }));
  syncPomodoroTicker();
  return next;
}

export function completeExpiredPomodoroIfNeeded(nowMs = Date.now()): boolean {
  const snapshot = getUiStyleSnapshot();
  const { pomodoro } = snapshot;
  if (
    pomodoro.status !== "running" ||
    pomodoro.targetEndAtMs === null ||
    pomodoro.targetEndAtMs > nowMs
  ) {
    return false;
  }

  let completed = false;
  let completedPresetMinutes: PomodoroPresetMinutes = pomodoro.presetMinutes;
  writePersistedState((prev) => {
    if (
      prev.pomodoro.status !== "running" ||
      prev.pomodoro.targetEndAtMs === null ||
      prev.pomodoro.targetEndAtMs > nowMs
    ) {
      return prev;
    }
    completed = true;
    completedPresetMinutes = prev.pomodoro.presetMinutes;
    const todayYmd = formatLocalYmd(new Date(nowMs));
    const priorCount =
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
        completedSessionsToday: priorCount + 1,
        lastSessionDateYmd: todayYmd,
      },
    };
  });

  if (completed) {
    recordFocusSessionCompletion(completedPresetMinutes, nowMs, 1);
    syncPomodoroTicker();
  }
  return completed;
}

function getLivePomodoroRemainingMs(
  pomodoro: PomodoroState,
  nowMs = Date.now(),
): number {
  if (pomodoro.status === "running" && pomodoro.targetEndAtMs !== null) {
    return Math.max(0, pomodoro.targetEndAtMs - nowMs);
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
  const todayYmd = formatLocalYmd(new Date(effectiveNowMs));
  const todayCompletedSessions =
    pomodoro.lastSessionDateYmd === todayYmd ? pomodoro.completedSessionsToday : 0;

  return {
    pomodoro,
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
