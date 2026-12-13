import { useEffect, useState, useSyncExternalStore } from "react";

export const UI_STYLE_STORAGE_KEY = "knowstar.uiStyle.v1";
export const UI_STYLE_CHANGE_EVENT = "knowstar:ui-style-change";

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

export const BENTO_WIDGET_IDS: readonly BentoWidgetId[] = [
  "todayPulse",
  "pomodoro",
  "libraryTelemetry",
  "modelQuota",
  "activePipeline",
] as const;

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

function formatLocalYmd(date = new Date()): string {
  const year = date.getFullYear();
  const month = String(date.getMonth() + 1).padStart(2, "0");
  const day = String(date.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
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

export function parseUiStylePersistedState(raw: string | null): UiStylePersistedState {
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
        targetEndAtMs,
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

function readRawStorage(): string | null {
  try {
    if (typeof window === "undefined") return null;
    return window.localStorage?.getItem(UI_STYLE_STORAGE_KEY) ?? null;
  } catch {
    return null;
  }
}

function readZenPeekFromDataset(): boolean {
  if (typeof document === "undefined") return false;
  return document.documentElement.dataset.zenPeek === "true";
}

export function syncUiStyleDataset(snapshot: UiStyleSnapshot): void {
  if (typeof document === "undefined") return;
  const ds = document.documentElement.dataset;
  ds.widgetStyle = snapshot.widgetStyle;
  ds.chromeLayout = snapshot.chromeLayout;
  ds.zenPeek = snapshot.zenPeek ? "true" : "false";
}

function dispatchUiStyleChange(): void {
  if (typeof window === "undefined") return;
  window.dispatchEvent(new CustomEvent(UI_STYLE_CHANGE_EVENT));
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
  const raw = readRawStorage();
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

export function subscribeUiStyle(onStoreChange: () => void): () => void {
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
  dispatchUiStyleChange();
  return cachedSnapshot;
}

export function setWidgetStyle(mode: WidgetStyleMode): UiStyleSnapshot {
  return writePersistedState((prev) => ({
    ...prev,
    widgetStyle: mode,
  }));
}

export function toggleWidgetStyle(): UiStyleSnapshot {
  const current = getUiStyleSnapshot();
  return setWidgetStyle(current.widgetStyle === "bento" ? "classic" : "bento");
}

export function setChromeLayout(mode: ChromeLayoutMode): UiStyleSnapshot {
  return writePersistedState((prev) => ({
    ...prev,
    chromeLayout: mode,
  }));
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
  dispatchUiStyleChange();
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
  return writePersistedState((prev) => ({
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

export function startPausePomodoro(nowMs = Date.now()): UiStyleSnapshot {
  return writePersistedState((prev) => {
    const p = prev.pomodoro;
    if (p.status === "running") {
      const remaining =
        p.targetEndAtMs !== null
          ? Math.max(0, p.targetEndAtMs - nowMs)
          : p.remainingMs;
      return {
        ...prev,
        pomodoro: {
          ...p,
          status: "paused",
          remainingMs: remaining,
          targetEndAtMs: null,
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
        targetEndAtMs: nowMs + baseRemaining,
      },
    };
  });
}

export function resetPomodoro(): UiStyleSnapshot {
  return writePersistedState((prev) => ({
    ...prev,
    pomodoro: {
      ...prev.pomodoro,
      status: "idle",
      remainingMs: prev.pomodoro.presetMinutes * 60 * 1000,
      targetEndAtMs: null,
    },
  }));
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

  const todayYmd = formatLocalYmd(new Date(nowMs));
  const priorCount =
    pomodoro.lastSessionDateYmd === todayYmd
      ? pomodoro.completedSessionsToday
      : 0;

  writePersistedState((prev) => ({
    ...prev,
    pomodoro: {
      ...prev.pomodoro,
      status: "completed",
      remainingMs: 0,
      targetEndAtMs: null,
      completedSessionsToday: priorCount + 1,
      lastSessionDateYmd: todayYmd,
    },
  }));
  return true;
}

export function getLivePomodoroRemainingMs(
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
}

export function usePomodoroCountdown(): LivePomodoroCountdown {
  const snapshot = useUiStyleStore();
  const { pomodoro } = snapshot;
  const isRunning = pomodoro.status === "running" && pomodoro.targetEndAtMs !== null;
  const [nowMs, setNowMs] = useState<number>(() => Date.now());

  useEffect(() => {
    if (!isRunning) return;
    setNowMs(Date.now());
    completeExpiredPomodoroIfNeeded(Date.now());
    const timer = window.setInterval(() => {
      const tickNow = Date.now();
      setNowMs(tickNow);
      completeExpiredPomodoroIfNeeded(tickNow);
    }, 1000);
    return () => {
      window.clearInterval(timer);
    };
  }, [isRunning, pomodoro.targetEndAtMs]);

  const remainingMs = getLivePomodoroRemainingMs(pomodoro, nowMs);
  return {
    pomodoro,
    isRunning: pomodoro.status === "running",
    remainingMs,
    formattedClock: formatPomodoroClock(remainingMs),
  };
}
