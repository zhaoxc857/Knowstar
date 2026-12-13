import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { Route, Routes, useLocation } from "react-router";
import { DEFAULT_APPEARANCE } from "@/app/useAppearance";
import type {
  AppearanceSettings,
  AppSettings,
  Course,
  Material,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import {
  getUiStyleSnapshot,
  UI_STYLE_STORAGE_KEY,
} from "@/stores/uiStyleStore";
import { renderWithProviders } from "@/test/testUtils";
import {
  QUICK_CLIP_PREFILL_EVENT,
  SpotlightCommandPalette,
} from "./SpotlightCommandPalette";

function LocationProbe() {
  const location = useLocation();
  return <div data-testid="location-probe">{location.pathname}</div>;
}

describe("SpotlightCommandPalette", () => {
  afterEach(() => {
    cleanup();
    clearMocks();
    window.localStorage.removeItem(UI_STYLE_STORAGE_KEY);
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    delete document.documentElement.dataset.widgetStyle;
    delete document.documentElement.dataset.chromeLayout;
    delete document.documentElement.dataset.zenPeek;
  });

  it("opens via Ctrl+K / Cmd+K, supports arrow + Enter keyboard navigation, filters materials -> reader jump, and toggles UI styles", async () => {
    let settings: AppSettings = {
      uiLang: "zh-CN",
      outputLang: null,
      theme: "dark",
      roles: {},
    };
    let appearance: AppearanceSettings = {
      ...DEFAULT_APPEARANCE,
      themePreset: "midnight-aurora",
    };
    const courses: Course[] = [
      {
        id: "c-alg",
        title: "算法导论",
        description: "CLRS",
        isImplicit: false,
        materialCount: 3,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    const materials: Material[] = [
      {
        id: "m-lec1",
        courseId: "c-alg",
        kind: "pdf",
        title: "动态规划核心讲义.pdf",
        filePath: "C:\\docs\\dp.pdf",
        sha256: "abc",
        pageCount: 42,
        parseStatus: "ready",
        lang: "zh-CN",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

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
      if (cmd === "course_list") return courses;
      if (cmd === "material_list") return materials;
      return undefined;
    });

    renderWithProviders(
      <Routes>
        <Route
          path="*"
          element={
            <>
              <LocationProbe />
              <SpotlightCommandPalette />
            </>
          }
        />
      </Routes>,
      { route: "/", path: "*" },
    );

    expect(screen.queryByTestId("spotlight-dialog")).not.toBeInTheDocument();

    // Open via Ctrl+K
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(await screen.findByTestId("spotlight-dialog")).toBeInTheDocument();

    // Filter material and press Enter -> navigates to /reader/m-lec1
    const input = screen.getByTestId("spotlight-search-input");
    await screen.findByTestId("spotlight-material-m-lec1");
    fireEvent.change(input, { target: { value: "动态规划" } });

    expect(screen.getByTestId("spotlight-material-m-lec1")).toBeInTheDocument();
    fireEvent.keyDown(screen.getByTestId("spotlight-dialog"), { key: "Enter" });

    await waitFor(() =>
      expect(screen.getByTestId("location-probe")).toHaveTextContent(
        "/reader/m-lec1",
      ),
    );
    expect(screen.queryByTestId("spotlight-dialog")).not.toBeInTheDocument();

    // Reopen via Cmd+K (metaKey), navigate with ArrowDown, toggle Floating Island, Widget Style, Zen Peek, Polarity & Task Drawer
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    expect(await screen.findByTestId("spotlight-dialog")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("spotlight-action-toggleChromeLayout"));
    expect(getUiStyleSnapshot().chromeLayout).toBe("floating");

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const dialog = await screen.findByTestId("spotlight-dialog");
    fireEvent.keyDown(dialog, { key: "ArrowDown" });
    fireEvent.keyDown(dialog, { key: "ArrowDown" });
    // Index 0 = quickClip, 1 = togglePolarity, 2 = toggleWidgetStyle
    fireEvent.keyDown(dialog, { key: "Enter" });
    expect(getUiStyleSnapshot().widgetStyle).toBe("classic");

    // Reconcile polarity dark -> light
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    await screen.findByTestId("spotlight-dialog");
    fireEvent.click(screen.getByTestId("spotlight-action-togglePolarity"));
    await waitFor(() => expect(settings.theme).toBe("light"));
    await waitFor(() => expect(appearance.themePreset).toBe("ios26-frost"));

    // Open Task Drawer action
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    await screen.findByTestId("spotlight-dialog");
    fireEvent.click(screen.getByTestId("spotlight-action-openTaskDrawer"));
    expect(useTaskDrawerStore.getState().isOpen).toBe(true);
  });

  it("detects typed https:// URLs, launches QuickClipModal, and dispatches knowstar:quick-clip-prefill event", async () => {
    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "dark", roles: {} };
      }
      if (cmd === "appearance_get") return DEFAULT_APPEARANCE;
      if (cmd === "wallpaper_list") return [];
      if (cmd === "course_list") return [];
      if (cmd === "material_list") return [];
      return undefined;
    });

    const prefillUrls: string[] = [];
    const onPrefill = (event: Event) => {
      const custom = event as CustomEvent<{ url?: string }>;
      if (custom.detail?.url) {
        prefillUrls.push(custom.detail.url);
      }
    };
    window.addEventListener(QUICK_CLIP_PREFILL_EVENT, onPrefill);

    renderWithProviders(<SpotlightCommandPalette />);

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const input = await screen.findByTestId("spotlight-search-input");

    fireEvent.change(input, {
      target: { value: "https://arxiv.org/abs/2501.01234" },
    });

    expect(
      screen.getByTestId("spotlight-action-clipTypedUrl"),
    ).toHaveTextContent("https://arxiv.org/abs/2501.01234");

    fireEvent.keyDown(screen.getByTestId("spotlight-dialog"), { key: "Enter" });

    expect(await screen.findByTestId("quick-clip-modal")).toBeInTheDocument();
    expect(prefillUrls).toEqual(["https://arxiv.org/abs/2501.01234"]);

    window.removeEventListener(QUICK_CLIP_PREFILL_EVENT, onPrefill);
  });
});
