import { create } from "zustand";
import type { NoteRect } from "./quickNoteLayout";

const WINDOW_KEY = "knowstar.quickNoteWindow";

interface WindowSettings {
  lastMode: "floating" | "docked";
  rect: NoteRect | null;
  ratio: number;
}

interface QuickNoteWindowState extends WindowSettings {
  mode: WindowSettings["lastMode"] | "minimized";
  open: () => void;
  minimize: () => void;
  dock: () => void;
  float: () => void;
  setRect: (rect: NoteRect | null) => void;
  setRatio: (ratio: number) => void;
}

export function readWindowSettings(): WindowSettings {
  const settings: WindowSettings = { lastMode: "floating", rect: null, ratio: 0.45 };
  try {
    const saved = JSON.parse(window.localStorage.getItem(WINDOW_KEY) ?? "{}");
    if (saved.lastMode === "docked") settings.lastMode = "docked";
    if (Number.isFinite(saved.ratio) && saved.ratio > 0 && saved.ratio < 1) settings.ratio = saved.ratio;
    if (saved.rect) {
      const { left, top, width, height } = saved.rect;
      if ([left, top, width, height].every(Number.isFinite)) settings.rect = { left, top, width, height };
    }
  } catch {
    // Invalid preferences or blocked local storage should never prevent editing.
  }
  return settings;
}

export const useQuickNoteWindow = create<QuickNoteWindowState>((set, get) => {
  function save(changes: Partial<WindowSettings>) {
    set(changes.lastMode ? { ...changes, mode: changes.lastMode } : changes);
    const { lastMode, rect, ratio } = get();
    try {
      window.localStorage.setItem(WINDOW_KEY, JSON.stringify({ lastMode, rect, ratio }));
    } catch {
      // Window geometry is optional and completely independent of note storage.
    }
  }

  return {
    ...readWindowSettings(),
    mode: "minimized",
    open: () => set({ mode: get().lastMode }),
    minimize: () => set({ mode: "minimized" }),
    dock: () => save({ lastMode: "docked" }),
    float: () => save({ lastMode: "floating" }),
    setRect: (rect) => save({ rect }),
    setRatio: (ratio) => save({ ratio }),
  };
});
