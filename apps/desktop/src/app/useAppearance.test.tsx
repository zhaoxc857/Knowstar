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
});
