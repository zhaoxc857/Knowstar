import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { open } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_APPEARANCE, THEME_PRESETS } from "@/app/useAppearance";
import type {
  AppearanceSettings,
  AppSettings,
  WallpaperEngineScanResult,
  WallpaperRecord,
} from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { AppearanceSettings as AppearanceSettingsView } from "./AppearanceSettings";

describe("AppearanceSettings", () => {
  afterEach(() => {
    clearMocks();
    vi.clearAllMocks();
  });

  it("switches all 7 presets with polarity sync, adjusts glass sliders, and imports/deletes local image & video wallpapers", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "system",
      roles: {},
    };
    let appearance: AppearanceSettings = { ...DEFAULT_APPEARANCE };
    let wallpapers: WallpaperRecord[] = [];

    vi.mocked(open).mockResolvedValueOnce("C:\\wallpapers\\nebula.mp4");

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
      if (cmd === "wallpaper_list") return wallpapers;
      if (cmd === "wallpaper_import") {
        const rec: WallpaperRecord = {
          id: "wp-local-1",
          name: "nebula.mp4",
          filePath: "C:\\data\\wallpapers\\wp-local-1.mp4",
          mime: "video/mp4",
          mediaKind: "video",
          width: 1920,
          height: 1080,
          bytesSize: 2048000,
          createdAt: 1000,
        };
        wallpapers = [rec];
        return rec;
      }
      if (cmd === "wallpaper_delete") {
        const { id } = args as { id: string };
        wallpapers = wallpapers.filter((w) => w.id !== id);
        if (appearance.wallpaperKind === "local" && appearance.wallpaperId === id) {
          appearance = {
            ...appearance,
            wallpaperKind: "builtin",
            wallpaperId: "aurora-indigo",
          };
        }
        return undefined;
      }
      return undefined;
    });

    renderWithProviders(<AppearanceSettingsView />);

    for (const preset of THEME_PRESETS) {
      expect(await screen.findByTestId(`appearance-preset-${preset.id}`)).toBeInTheDocument();
    }

    // Fixed-polarity dark presets sync AppSettings.theme -> dark
    fireEvent.click(screen.getByTestId("appearance-preset-nebula-amethyst"));
    await waitFor(() => expect(settings.theme).toBe("dark"));
    expect(appearance.themePreset).toBe("nebula-amethyst");
    expect(appearance.wallpaperId).toBe("nebula-violet");

    // Fixed-polarity light preset syncs AppSettings.theme -> light
    fireEvent.click(screen.getByTestId("appearance-preset-warm-parchment"));
    await waitFor(() => expect(settings.theme).toBe("light"));
    expect(appearance.themePreset).toBe("warm-parchment");

    // Adaptive pure-minimal preset applies without forcing polarity change
    fireEvent.click(screen.getByTestId("appearance-preset-pure-minimal"));
    await waitFor(() => expect(appearance.themePreset).toBe("pure-minimal"));
    expect(settings.theme).toBe("light");

    // Slider switches preset to custom
    fireEvent.change(screen.getByTestId("appearance-glass-opacity"), {
      target: { value: "0.55" },
    });
    await waitFor(() => expect(appearance.glassOpacity).toBe(0.55));
    expect(appearance.themePreset).toBe("custom");

    // Progressive disclosure opens advanced fine-tuning panel
    expect(screen.queryByTestId("appearance-advanced-panel")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("appearance-advanced-toggle"));
    expect(screen.getByTestId("appearance-advanced-panel")).toBeInTheDocument();
    expect(screen.getByTestId("appearance-glass-saturate")).toBeInTheDocument();

    // Import local dynamic MP4 video wallpaper
    fireEvent.click(screen.getByTestId("appearance-wallpaper-import"));
    expect(await screen.findByTestId("appearance-local-wp-wp-local-1")).toBeInTheDocument();
    expect(screen.getByTestId("appearance-local-wp-video-badge-wp-local-1")).toBeInTheDocument();
    expect(appearance.wallpaperKind).toBe("local");
    expect(appearance.wallpaperId).toBe("wp-local-1");

    // Delete local wallpaper via ConfirmModal -> falls back to builtin aurora-indigo
    fireEvent.click(screen.getByTestId("appearance-delete-wp-wp-local-1"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.queryByTestId("appearance-local-wp-wp-local-1")).not.toBeInTheDocument(),
    );
    expect(appearance.wallpaperKind).toBe("builtin");
    expect(appearance.wallpaperId).toBe("aurora-indigo");
  });

  it("scans Steam Wallpaper Engine (431960) items, supports custom directory picking, and applies workshop wallpapers on 1-click", async () => {
    let appearance: AppearanceSettings = { ...DEFAULT_APPEARANCE };
    let lastScannedCustomDir: string | null | undefined;
    const scanPayload: WallpaperEngineScanResult = {
      detectedDirs: ["D:\\SteamLibrary\\steamapps\\workshop\\content\\431960"],
      items: [
        {
          id: "3001001",
          title: "Polaris Astral Loop",
          itemType: "video",
          playbackMode: "native_video",
          hasPreview: true,
        },
        {
          id: "3001002",
          title: "Glass Observatory Scene",
          itemType: "scene",
          playbackMode: "preview_ambient_fallback",
          hasPreview: true,
        },
      ],
    };

    vi.mocked(open).mockResolvedValueOnce("E:\\CustomWorkshop\\431960");

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "dark", roles: {} };
      }
      if (cmd === "appearance_get") return appearance;
      if (cmd === "appearance_set") {
        appearance = (args as { appearance: AppearanceSettings }).appearance;
        return appearance;
      }
      if (cmd === "wallpaper_list") return [];
      if (cmd === "wallpaper_engine_scan") {
        lastScannedCustomDir = (args as { customDir: string | null }).customDir;
        return scanPayload;
      }
      return undefined;
    });

    renderWithProviders(<AppearanceSettingsView />);

    // Scan default Steam Workshop libraries
    fireEvent.click(await screen.findByTestId("appearance-workshop-scan-btn"));
    expect(await screen.findByTestId("appearance-workshop-item-3001001")).toBeInTheDocument();
    expect(screen.getByTestId("appearance-workshop-item-3001002")).toBeInTheDocument();
    expect(screen.getByTestId("appearance-workshop-detected-dirs")).toBeInTheDocument();
    expect(lastScannedCustomDir).toBeNull();

    // 1-click apply workshop video item
    fireEvent.click(screen.getByTestId("appearance-workshop-item-3001001"));
    await waitFor(() => expect(appearance.wallpaperKind).toBe("workshop"));
    expect(appearance.wallpaperId).toBe("3001001");
    expect(appearance.themePreset).toBe("custom");

    // Pick custom Steam Workshop directory -> persists workshopCustomDir and triggers scan
    fireEvent.click(screen.getByTestId("appearance-workshop-pick-dir-btn"));
    await waitFor(() => expect(appearance.workshopCustomDir).toBe("E:\\CustomWorkshop\\431960"));
    await waitFor(() => expect(lastScannedCustomDir).toBe("E:\\CustomWorkshop\\431960"));
  });

  it("debounces rapid slider drags into a single appearance_set write with instant CSS preview, ignores stale responses, and avoids duplicate workshop scans", async () => {
    let appearance: AppearanceSettings = { ...DEFAULT_APPEARANCE };
    const setCalls: AppearanceSettings[] = [];
    let scanCount = 0;
    let resolveFirstSave!: (val: AppearanceSettings) => void;

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "dark", roles: {} };
      }
      if (cmd === "appearance_get") return appearance;
      if (cmd === "appearance_set") {
        const next = (args as { appearance: AppearanceSettings }).appearance;
        setCalls.push(next);
        if (setCalls.length === 1 && next.glassOpacity === 0.5) {
          return new Promise<AppearanceSettings>((res) => {
            resolveFirstSave = res;
          });
        }
        appearance = next;
        return appearance;
      }
      if (cmd === "wallpaper_list") return [];
      if (cmd === "wallpaper_engine_scan") {
        scanCount += 1;
        return { detectedDirs: [], items: [] } satisfies WallpaperEngineScanResult;
      }
      return undefined;
    });

    renderWithProviders(<AppearanceSettingsView />);
    const slider = (await screen.findByTestId("appearance-glass-opacity")) as HTMLInputElement;

    // Rapid drag events within 200ms window: instant CSS preview, single debounced IPC
    fireEvent.change(slider, { target: { value: "0.60" } });
    fireEvent.change(slider, { target: { value: "0.52" } });
    fireEvent.change(slider, { target: { value: "0.50" } });
    expect(
      document.documentElement.style.getPropertyValue("--ks-glass-chrome-alpha"),
    ).toBe("0.50");
    expect(setCalls).toHaveLength(0);

    await waitFor(() => expect(setCalls).toHaveLength(1));
    expect(setCalls[0]?.glassOpacity).toBe(0.5);

    // Newer slider movement supersedes the still-in-flight 0.50 request
    fireEvent.change(slider, { target: { value: "0.85" } });
    await waitFor(() => expect(setCalls).toHaveLength(2));
    expect(slider.value).toBe("0.85");

    // Stale 0.50 response resolving late must be ignored and NOT jump slider back to 0.50
    await act(async () => {
      resolveFirstSave({ ...DEFAULT_APPEARANCE, themePreset: "custom", glassOpacity: 0.5 });
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(slider.value).toBe("0.85");
    expect(
      document.documentElement.style.getPropertyValue("--ks-glass-chrome-alpha"),
    ).toBe("0.85");

    // Clicking Scan Workshop fires wallpaper_engine_scan strictly once (no double scan)
    fireEvent.click(screen.getByTestId("appearance-workshop-scan-btn"));
    await waitFor(() => expect(scanCount).toBe(1));
    await act(async () => {
      await new Promise((r) => setTimeout(r, 30));
    });
    expect(scanCount).toBe(1);
  });
});
