import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { DEFAULT_APPEARANCE, THEME_PRESETS } from "@/app/useAppearance";
import type { AppearanceSettings, AppSettings } from "@/lib/ipc";
import {
  getUiStyleSnapshot,
  UI_STYLE_STORAGE_KEY,
} from "@/stores/uiStyleStore";
import { renderWithProviders } from "@/test/testUtils";
import { QuickAppearancePopover } from "./QuickAppearancePopover";

describe("QuickAppearancePopover", () => {
  afterEach(() => {
    cleanup();
    clearMocks();
    window.localStorage.removeItem(UI_STYLE_STORAGE_KEY);
    document.documentElement.removeAttribute("style");
    delete document.documentElement.dataset.themePreset;
    delete document.documentElement.dataset.wallpaperPaused;
    delete document.documentElement.dataset.widgetStyle;
    delete document.documentElement.dataset.chromeLayout;
    delete document.documentElement.dataset.zenPeek;
  });

  it("switches polarity, applies all 7 presets, updates live glass sliders, and closes on Escape", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "light",
      roles: {},
    };
    let appearance: AppearanceSettings = { ...DEFAULT_APPEARANCE };

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return settings;
      if (cmd === "settings_set") {
        settings = (args as { settings: AppSettings }).settings;
        return undefined;
      }
      if (cmd === "appearance_get") return appearance;
      if (cmd === "appearance_set") {
        appearance = (args as { appearance: AppearanceSettings }).appearance;
        return appearance;
      }
      if (cmd === "wallpaper_list") return [];
      return undefined;
    });

    renderWithProviders(<QuickAppearancePopover />);

    const trigger = screen.getByTestId("quick-appearance-trigger");
    fireEvent.click(trigger);

    expect(await screen.findByTestId("quick-appearance-popover")).toBeInTheDocument();

    // All 7 preset swatches render inside the HUD
    for (const preset of THEME_PRESETS) {
      expect(screen.getByTestId(`quick-preset-${preset.id}`)).toBeInTheDocument();
    }

    // Selecting fixed-dark nebula-amethyst syncs theme -> dark
    fireEvent.click(screen.getByTestId("quick-preset-nebula-amethyst"));
    await waitFor(() => expect(appearance.themePreset).toBe("nebula-amethyst"));
    await waitFor(() => expect(settings.theme).toBe("dark"));

    // Switching polarity back to light resets incompatible fixed-dark preset to ios26-frost
    await waitFor(() =>
      expect(screen.getByTestId("quick-theme-polarity-light")).not.toBeDisabled(),
    );
    fireEvent.click(screen.getByTestId("quick-theme-polarity-light"));
    await waitFor(() => expect(settings.theme).toBe("light"));
    await waitFor(() => expect(appearance.themePreset).toBe("ios26-frost"));

    // Live opacity, blur, and dim sliders update document tokens and switch preset to custom
    fireEvent.change(screen.getByTestId("quick-glass-opacity"), {
      target: { value: "0.60" },
    });
    await waitFor(() => expect(appearance.glassOpacity).toBe(0.6));
    expect(appearance.themePreset).toBe("custom");
    expect(document.documentElement.style.getPropertyValue("--ks-glass-chrome-alpha")).toBe("0.60");
    expect(document.documentElement.style.getPropertyValue("--ks-glass-surface-alpha")).toBe("0.68");

    fireEvent.change(screen.getByTestId("quick-glass-blur"), {
      target: { value: "28" },
    });
    await waitFor(() => expect(appearance.glassBlurPx).toBe(28));
    expect(document.documentElement.style.getPropertyValue("--ks-glass-blur")).toBe("28px");

    fireEvent.change(screen.getByTestId("quick-wallpaper-dim"), {
      target: { value: "0.35" },
    });
    await waitFor(() => expect(appearance.wallpaperDim).toBe(0.35));

    // Escape closes the popover
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByTestId("quick-appearance-popover")).not.toBeInTheDocument();
  });

  it("toggles chromeLayout (docked <-> floating), widgetStyle (bento <-> classic), and Zen Peek mode", async () => {
    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "dark", roles: {} };
      }
      if (cmd === "appearance_get") return DEFAULT_APPEARANCE;
      if (cmd === "wallpaper_list") return [];
      return undefined;
    });

    renderWithProviders(<QuickAppearancePopover />);

    fireEvent.click(screen.getByTestId("quick-appearance-trigger"));
    expect(await screen.findByTestId("quick-appearance-popover")).toBeInTheDocument();

    expect(screen.getByTestId("quick-chrome-docked")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    fireEvent.click(screen.getByTestId("quick-chrome-floating"));
    expect(getUiStyleSnapshot().chromeLayout).toBe("floating");
    expect(document.documentElement.dataset.chromeLayout).toBe("floating");
    expect(screen.getByTestId("quick-chrome-floating")).toHaveAttribute(
      "aria-pressed",
      "true",
    );

    expect(screen.getByTestId("quick-widget-bento")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    fireEvent.click(screen.getByTestId("quick-widget-classic"));
    expect(getUiStyleSnapshot().widgetStyle).toBe("classic");
    expect(document.documentElement.dataset.widgetStyle).toBe("classic");

    fireEvent.click(screen.getByTestId("quick-zen-peek-btn"));
    expect(getUiStyleSnapshot().zenPeek).toBe(true);
    expect(document.documentElement.dataset.zenPeek).toBe("true");
    // Clicking Zen Peek closes the popover so wallpaper is unobstructed
    expect(screen.queryByTestId("quick-appearance-popover")).not.toBeInTheDocument();
  });
});
