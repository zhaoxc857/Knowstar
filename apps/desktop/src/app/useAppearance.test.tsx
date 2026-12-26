import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createTestQueryClient } from "@/test/testUtils";
import {
  applyAppearanceToDocument,
  BUILTIN_WALLPAPERS,
  DEFAULT_APPEARANCE,
  isPresetIncompatibleWithTheme,
  pauseAppearanceForRestore,
  THEME_PRESETS,
  useAppearance,
} from "./useAppearance";
import type { AppearanceSettings } from "@/lib/ipc";

function wrapper({ children }: { children: ReactNode }) {
  const qc = createTestQueryClient();
  return <QueryClientProvider client={qc}>{children}</QueryClientProvider>;
}

describe("useAppearance", () => {
  afterEach(() => {
    clearMocks();
    document.documentElement.removeAttribute("style");
    delete document.documentElement.dataset.themePreset;
    delete document.documentElement.dataset.highContrast;
    delete document.documentElement.dataset.reducedTransparency;
  });

  it("exposes 7 theme presets and 6 built-in fluid/mesh wallpapers", () => {
    expect(THEME_PRESETS.map((p) => p.id)).toEqual([
      "ios26-frost",
      "midnight-aurora",
      "warm-parchment",
      "ocean-glass",
      "nebula-amethyst",
      "pure-minimal",
      "custom",
    ]);
    expect(BUILTIN_WALLPAPERS.map((w) => w.id)).toEqual([
      "aurora-indigo",
      "midnight-cosmos",
      "warm-sand",
      "ocean-mist",
      "nebula-violet",
      "minimal-slate",
    ]);
    expect(isPresetIncompatibleWithTheme("nebula-amethyst", "light")).toBe(true);
    expect(isPresetIncompatibleWithTheme("nebula-amethyst", "dark")).toBe(false);
    expect(isPresetIncompatibleWithTheme("pure-minimal", "light")).toBe(false);
    expect(isPresetIncompatibleWithTheme("pure-minimal", "dark")).toBe(false);
  });

  it("falls back safely to DEFAULT_APPEARANCE when appearance_get returns undefined", async () => {
    mockIPC(() => undefined);
    const { result } = renderHook(() => useAppearance(), { wrapper });
    expect(result.current.appearance).toEqual(DEFAULT_APPEARANCE);
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    expect(result.current.appearance).toEqual(DEFAULT_APPEARANCE);
  });

  it("computes 3-tier chrome/surface/dense alphas and opaque fallback on reducedTransparency", () => {
    const lowOpacity: AppearanceSettings = {
      ...DEFAULT_APPEARANCE,
      glassOpacity: 0.35,
      glassBlurPx: 28,
      highContrastText: true,
      reducedTransparency: false,
    };
    applyAppearanceToDocument(lowOpacity);
    expect(document.documentElement.style.getPropertyValue("--ks-glass-chrome-alpha")).toBe("0.35");
    expect(document.documentElement.style.getPropertyValue("--ks-glass-surface-alpha")).toBe("0.48");
    expect(document.documentElement.style.getPropertyValue("--ks-glass-dense-alpha")).toBe("0.82");
    expect(document.documentElement.dataset.highContrast).toBe("true");

    applyAppearanceToDocument({ ...DEFAULT_APPEARANCE, glassOpacity: 0.72 });
    expect(document.documentElement.style.getPropertyValue("--ks-glass-chrome-alpha")).toBe("0.72");
    expect(document.documentElement.style.getPropertyValue("--ks-glass-surface-alpha")).toBe("0.80");
    expect(document.documentElement.style.getPropertyValue("--ks-glass-dense-alpha")).toBe("0.86");

    applyAppearanceToDocument({ ...lowOpacity, reducedTransparency: true });
    expect(document.documentElement.style.getPropertyValue("--ks-glass-chrome-alpha")).toBe("0.96");
    expect(document.documentElement.style.getPropertyValue("--ks-glass-surface-alpha")).toBe("0.97");
    expect(document.documentElement.style.getPropertyValue("--ks-glass-dense-alpha")).toBe("0.99");
    expect(document.documentElement.style.getPropertyValue("--ks-glass-blur")).toBe("0px");
    expect(document.documentElement.dataset.reducedTransparency).toBe("true");
  });

  it("adapts control text to the chosen accent and restores theme colors on reset", () => {
    const style = document.documentElement.style;
    applyAppearanceToDocument({ ...DEFAULT_APPEARANCE, accentColor: "#f59e0b" });
    expect(style.getPropertyValue("--primary")).toBe("#f59e0b");
    expect(style.getPropertyValue("--primary-foreground")).toBe("#000000");

    applyAppearanceToDocument({ ...DEFAULT_APPEARANCE, accentColor: "#4338ca" });
    expect(style.getPropertyValue("--primary-foreground")).toBe("#ffffff");

    applyAppearanceToDocument({ ...DEFAULT_APPEARANCE, accentColor: null });
    expect(style.getPropertyValue("--primary")).toBe("");
    expect(style.getPropertyValue("--primary-foreground")).toBe("");
    expect(style.getPropertyValue("--ring")).toBe("");
  });

  it("persists appearance updates and syncs fixed preset polarity via applyThemePreset", async () => {
    let stored: AppearanceSettings = { ...DEFAULT_APPEARANCE };
    mockIPC((cmd, args) => {
      if (cmd === "appearance_get") return stored;
      if (cmd === "appearance_set") {
        stored = (args as { appearance: AppearanceSettings }).appearance;
        return stored;
      }
      if (cmd === "wallpaper_list") return [];
      return undefined;
    });

    const { result } = renderHook(() => useAppearance(), { wrapper });
    await waitFor(() => expect(result.current.isLoading).toBe(false));

    const polaritySpy = vi.fn();
    act(() => {
      result.current.applyThemePreset("nebula-amethyst", polaritySpy);
    });
    expect(polaritySpy).toHaveBeenCalledWith("dark");
    await waitFor(() => expect(stored.themePreset).toBe("nebula-amethyst"));
    expect(stored.wallpaperId).toBe("nebula-violet");

    act(() => {
      result.current.updateAppearance({
        themePreset: "custom",
        glassOpacity: 0.62,
        accentColor: "#0ea5e9",
      });
    });

    await waitFor(() => expect(stored.glassOpacity).toBe(0.62));
    expect(stored.accentColor).toBe("#0ea5e9");
    expect(document.documentElement.style.getPropertyValue("--primary")).toBe("#0ea5e9");
  });

  it("pauses debounced writes during restore, resumes on failure and drops old writes on success", async () => {
    const client = createTestQueryClient();
    const writes: number[] = [];
    let finish!: (appearance: AppearanceSettings) => void;
    mockIPC((cmd, args) => {
      if (cmd === "appearance_get") return DEFAULT_APPEARANCE;
      if (cmd === "wallpaper_list") return [];
      if (cmd === "appearance_set") {
        writes.push((args as { appearance: AppearanceSettings }).appearance.glassOpacity);
        return new Promise<AppearanceSettings>((resolve) => { finish = resolve; });
      }
    });
    const { result } = renderHook(() => useAppearance(), {
      wrapper: ({ children }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>,
    });
    await waitFor(() => expect(result.current.isLoading).toBe(false));
    vi.useFakeTimers();
    try {
      act(() => {
        result.current.updateAppearance({ glassOpacity: 0.4 }, { debounceMs: 50 });
        const resume = pauseAppearanceForRestore(client);
        vi.advanceTimersByTime(100);
        expect(writes).toEqual([]);
        resume(false);
        expect(writes).toEqual([0.4]);
        const commit = pauseAppearanceForRestore(client);
        client.setQueryData(["appearance"], DEFAULT_APPEARANCE);
        commit(true);
      });
      await act(async () => finish({ ...DEFAULT_APPEARANCE, glassOpacity: 0.4 }));
      expect(client.getQueryData(["appearance"])).toEqual(DEFAULT_APPEARANCE);
      act(() => {
        result.current.updateAppearance({ glassOpacity: 0.5 }, { debounceMs: 50 });
        const commit = pauseAppearanceForRestore(client);
        client.setQueryData(["appearance"], DEFAULT_APPEARANCE);
        commit(true);
        vi.advanceTimersByTime(100);
      });
      expect(writes).toEqual([0.4]);
      expect(client.getQueryData(["appearance"])).toEqual(DEFAULT_APPEARANCE);
      expect(result.current.isSaving).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("respects OS prefers-reduced-transparency and discards stale out-of-order debounced IPC responses", async () => {
    const origMatchMedia = window.matchMedia;
    window.matchMedia = vi.fn().mockImplementation((q: string) => ({
      matches: q.includes("prefers-reduced-transparency"),
      media: q,
      onchange: null,
      addListener: vi.fn(),
      removeListener: vi.fn(),
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
      dispatchEvent: vi.fn(),
    }));

    try {
      applyAppearanceToDocument({
        ...DEFAULT_APPEARANCE,
        glassOpacity: 0.45,
        reducedTransparency: false,
      });
      expect(document.documentElement.style.getPropertyValue("--ks-glass-chrome-alpha")).toBe(
        "0.96",
      );
      expect(document.documentElement.style.getPropertyValue("--ks-glass-blur")).toBe("0px");
      expect(document.documentElement.dataset.reducedTransparency).toBe("true");
    } finally {
      window.matchMedia = origMatchMedia;
    }

    const resolvers: Array<(saved: AppearanceSettings) => void> = [];
    const sentOpacities: number[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "appearance_get") return DEFAULT_APPEARANCE;
      if (cmd === "wallpaper_list") return [];
      if (cmd === "appearance_set") {
        const payload = (args as { appearance: AppearanceSettings }).appearance;
        sentOpacities.push(payload.glassOpacity);
        return new Promise<AppearanceSettings>((resolve) => {
          resolvers.push(resolve);
        });
      }
      return undefined;
    });

    const { result } = renderHook(() => useAppearance(), { wrapper });
    await waitFor(() => expect(result.current.isLoading).toBe(false));

    // Rapid debounced slider updates apply CSS immediately and coalesce into 1 IPC call
    act(() => {
      result.current.updateAppearance({ glassOpacity: 0.5 }, { debounceMs: 60 });
      result.current.updateAppearance({ glassOpacity: 0.55 }, { debounceMs: 60 });
      result.current.updateAppearance({ glassOpacity: 0.6 }, { debounceMs: 60 });
    });
    expect(document.documentElement.style.getPropertyValue("--ks-glass-chrome-alpha")).toBe(
      "0.60",
    );
    expect(sentOpacities).toEqual([]);

    await waitFor(() => expect(sentOpacities).toEqual([0.6]));

    // Trigger an immediate newer write (0.85) BEFORE the older 0.60 IPC finishes
    act(() => {
      result.current.updateAppearance({ glassOpacity: 0.85 });
    });
    expect(sentOpacities).toEqual([0.6, 0.85]);

    // Resolve newer (0.85) first, then stale (0.60) -> stale response MUST be discarded!
    await act(async () => {
      resolvers[1]({ ...DEFAULT_APPEARANCE, glassOpacity: 0.85 });
      resolvers[0]({ ...DEFAULT_APPEARANCE, glassOpacity: 0.6 });
    });

    expect(result.current.appearance.glassOpacity).toBe(0.85);
    expect(document.documentElement.style.getPropertyValue("--ks-glass-chrome-alpha")).toBe(
      "0.85",
    );
  });
});
