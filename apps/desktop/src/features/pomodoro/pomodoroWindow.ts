import { useSyncExternalStore } from "react";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import i18n, { detectLang, initI18n, type Lang } from "@/i18n";
import { api } from "@/lib/ipc";

const APPEARANCE_KEY = "knowstar.pomodoro.appearance.v1";
const listeners = new Set<() => void>();
let overlayVisible = false;
let opening: Promise<void> | undefined;
let appearanceObserver: MutationObserver | undefined;
let appearanceListenersBound = false;

export function isPomodoroWindow(): boolean {
  try {
    return isTauri() && getCurrentWindow().label === "pomodoro";
  } catch {
    return false;
  }
}

function setOverlay(visible: boolean) {
  if (overlayVisible === visible) return;
  overlayVisible = visible;
  for (const notify of listeners) notify();
}

function subscribe(notify: () => void) {
  listeners.add(notify);
  return () => listeners.delete(notify);
}

export function usePomodoroOverlayVisible() {
  return useSyncExternalStore(subscribe, () => overlayVisible, () => false);
}

// Share only visual preferences. The mini window doesn't need to load or
// subscribe to settings, wallpapers, the router or workspace queries.
function shareAppearance() {
  const root = document.documentElement;
  const lang: Lang =
    root.lang === "en-US" || root.lang === "zh-CN"
      ? root.lang
      : i18n.language === "en-US" || i18n.language === "zh-CN"
        ? i18n.language
        : detectLang();
  try {
    localStorage.setItem(APPEARANCE_KEY, JSON.stringify({
      lang,
      dark: root.classList.contains("dark"),
      themePreset: root.dataset.themePreset,
      highContrast: root.dataset.highContrast,
      reducedTransparency: root.dataset.reducedTransparency,
    }));
  } catch {
    // Webviews without local storage can still use OS language and contrast.
  }
}

function applyAppearance(): Lang {
  const root = document.documentElement;
  let lang = detectLang();
  let dark = window.matchMedia?.("(prefers-color-scheme: dark)").matches ?? false;
  try {
    const saved = JSON.parse(localStorage.getItem(APPEARANCE_KEY) ?? "{}");
    if (saved.lang === "en-US" || saved.lang === "zh-CN") lang = saved.lang;
    if (typeof saved.dark === "boolean") dark = saved.dark;
    for (const key of ["themePreset", "highContrast", "reducedTransparency"]) {
      if (typeof saved[key] === "string") root.dataset[key] = saved[key];
      else delete root.dataset[key];
    }
  } catch {
    // Invalid or unavailable preferences fall back to the system defaults.
  }
  root.lang = lang;
  root.classList.toggle("dark", dark);
  return lang;
}

export async function initPomodoroAppearance() {
  if (!appearanceListenersBound) {
    appearanceListenersBound = true;
    window.addEventListener("keydown", (event) => {
      if (event.key === "Escape" && !event.repeat) void hidePomodoroWindow();
    });
    window.addEventListener("storage", (event) => {
      if (event.key === APPEARANCE_KEY) void initI18n(applyAppearance());
    });
  }
  await initI18n(applyAppearance());
}

async function openTimer() {
  if (isTauri()) {
    try {
      shareAppearance();
      if (!appearanceObserver) {
        appearanceObserver = new MutationObserver(shareAppearance);
        appearanceObserver.observe(document.documentElement, {
          attributeFilter: ["lang", "class", "data-theme-preset", "data-high-contrast", "data-reduced-transparency"],
        });
      }
      await api.pomodoroWindowSetVisible(true);
      return;
    } catch {
      // Native creation can fail on desktops with restricted window management.
      appearanceObserver?.disconnect();
      appearanceObserver = undefined;
    }
  }
  setOverlay(true);
}

export function showPomodoroWindow(): Promise<void> {
  if (overlayVisible || isPomodoroWindow()) return Promise.resolve();
  opening ??= openTimer().finally(() => { opening = undefined; });
  return opening;
}

export async function hidePomodoroWindow(): Promise<void> {
  if (opening) await opening;
  if (overlayVisible) {
    setOverlay(false);
  } else if (isTauri()) {
    try {
      await api.pomodoroWindowSetVisible(false);
    } catch {
      // Destruction may already have raced the command response.
      if (isPomodoroWindow()) await getCurrentWindow().close().catch(() => undefined);
    }
  }
}
