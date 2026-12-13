import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route, Routes, useLocation } from "react-router";
import { DEFAULT_APPEARANCE } from "@/app/useAppearance";
import type {
  AppearanceSettings,
  AppSettings,
  ArtifactSummary,
  Course,
  Material,
  MistakeView,
  PaperView,
  ResearchProjectView,
  SearchHit,
  SkillView,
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
  return (
    <div data-testid="location-probe">
      {location.pathname}
      {location.search}
    </div>
  );
}

describe("SpotlightCommandPalette", () => {
  afterEach(() => {
    cleanup();
    clearMocks();
    vi.useRealTimers();
    vi.restoreAllMocks();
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

  it("registers global window keydown listener exactly once and does not re-attach across typing or renders", async () => {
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

    const addSpy = vi.spyOn(window, "addEventListener");
    const removeSpy = vi.spyOn(window, "removeEventListener");

    const view = renderWithProviders(<SpotlightCommandPalette />);

    const countKeydownCalls = (spy: typeof addSpy) =>
      spy.mock.calls.filter(([eventName]) => eventName === "keydown").length;

    expect(countKeydownCalls(addSpy)).toBe(1);
    expect(countKeydownCalls(removeSpy)).toBe(0);

    // Open with Ctrl+K and type multiple characters -> listener must NOT detach/re-attach!
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const input = await screen.findByTestId("spotlight-search-input");
    fireEvent.change(input, { target: { value: "a" } });
    fireEvent.change(input, { target: { value: "ab" } });
    fireEvent.change(input, { target: { value: "abc" } });
    fireEvent.keyDown(screen.getByTestId("spotlight-dialog"), { key: "ArrowDown" });
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    expect(screen.queryByTestId("spotlight-dialog")).not.toBeInTheDocument();

    expect(countKeydownCalls(addSpy)).toBe(1);
    expect(countKeydownCalls(removeSpy)).toBe(0);

    view.unmount();
    expect(countKeydownCalls(removeSpy)).toBe(1);
  });

  it("queries debounced RAG, papers, research projects, artifacts, mistakes, and skills and jumps to exact sources", async () => {
    const ragQueries: string[] = [];
    const ragHits: SearchHit[] = [
      {
        chunkId: "chk-eig-42",
        materialId: "m-linalg",
        materialTitle: "Linear Algebra Notes",
        courseId: "c-math",
        sectionId: "sec-3",
        sectionTitle: "Spectral Theorem",
        pageStart: 14,
        pageEnd: 15,
        bboxJson: null,
        snippet: "Every symmetric matrix admits an orthonormal eigenbasis decomposition.",
        score: 0.92,
      },
    ];
    const papers: PaperView[] = [
      {
        id: "pap-trans",
        materialId: null,
        materialParseStatus: null,
        title: "Spectral Attention Transformers",
        authors: ["Alice Smith", "Bob Lee"],
        abstractText: "Spectral methods for attention",
        year: 2025,
        venue: "NeurIPS",
        doi: null,
        arxivId: "2501.00001",
        openalexId: null,
        s2Id: null,
        url: null,
        pdfUrl: null,
        isOpenAccess: true,
        citationCount: 120,
        referenceCount: 30,
        bibtexRaw: null,
        readStatus: "reading",
        rating: 5,
        tags: ["spectral"],
        tldrJson: null,
        reproChecklistJson: null,
        sourceProvider: "arxiv",
        projectIds: ["rp-spec"],
        noteCount: 2,
        createdAt: 1000,
        updatedAt: 2000,
      },
      {
        id: "pap-pdf",
        materialId: "m-paper-pdf",
        materialParseStatus: "ready",
        title: "Spectral Diffusion PDF",
        authors: ["Carol Wu"],
        abstractText: null,
        year: 2024,
        venue: "ICLR",
        doi: null,
        arxivId: null,
        openalexId: null,
        s2Id: null,
        url: null,
        pdfUrl: null,
        isOpenAccess: true,
        citationCount: 55,
        referenceCount: 20,
        bibtexRaw: null,
        readStatus: "finished",
        rating: 4,
        tags: [],
        tldrJson: null,
        reproChecklistJson: null,
        sourceProvider: "arxiv",
        projectIds: [],
        noteCount: 0,
        createdAt: 1000,
        updatedAt: 2000,
      },
    ];
    const projects: ResearchProjectView[] = [
      {
        id: "rp-spec",
        title: "Spectral Theory Survey",
        description: "Matrix analysis in deep learning",
        field: "Machine Learning",
        tags: ["spectral"],
        status: "active",
        paperCount: 2,
        finishedCount: 1,
        createdAt: 1000,
        updatedAt: 2000,
      },
    ];
    const artifacts: ArtifactSummary[] = [
      {
        id: "art-spec",
        courseId: "c-math",
        materialId: "m-linalg",
        planId: null,
        taskId: null,
        skillId: "ks.review.guide",
        stage: "review",
        outputType: "markdown",
        title: "Spectral Decomposition Cheat Sheet",
        outLang: "en-US",
        detailTier: "standard",
        createdAt: 1000,
        updatedAt: 2000,
      },
    ];
    const mistakes: MistakeView[] = [
      {
        id: "mis-spec",
        courseId: "c-math",
        questionId: null,
        attemptId: null,
        kpId: "kp-1",
        kpTitle: "Spectral Radius",
        status: "open",
        errorType: "concept_unclear",
        errorReason: null,
        diagnosis: null,
        sourceImagePath: null,
        stem: "Prove spectral radius is bounded by any operator norm",
        notes: null,
        variantQuestionIds: [],
        variantCount: 0,
        createdAt: 1000,
        updatedAt: 2000,
      },
    ];
    const skills: SkillView[] = [
      {
        id: "ks.math.spectral",
        version: "1.0.0",
        source: "builtin",
        stage: "learn",
        scope: ["course"],
        name: { "zh-CN": "谱分析推导助手", "en-US": "Spectral Proof Assistant" },
        description: { "zh-CN": "推导谱定理", "en-US": "Derive spectral proofs" },
        params: {},
        enabled: true,
        outputType: "document",
      },
    ];

    mockIPC((cmd, args) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "dark", roles: {} };
      }
      if (cmd === "appearance_get") return DEFAULT_APPEARANCE;
      if (cmd === "wallpaper_list") return [];
      if (cmd === "course_list") return [];
      if (cmd === "material_list") return [];
      if (cmd === "rag_search") {
        ragQueries.push((args as { query: string }).query);
        return ragHits;
      }
      if (cmd === "research_paper_list") {
        return { items: papers, total: papers.length };
      }
      if (cmd === "research_project_list") return projects;
      if (cmd === "artifacts_list") return artifacts;
      if (cmd === "mistakes_list") return mistakes;
      if (cmd === "skill_list") return skills;
      return undefined;
    });

    vi.useFakeTimers({ shouldAdvanceTime: true });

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

    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    const input = await screen.findByTestId("spotlight-search-input");

    // Typing 1 char does NOT trigger rag_search
    fireEvent.change(input, { target: { value: "S" } });
    act(() => {
      vi.advanceTimersByTime(250);
    });
    expect(ragQueries).toHaveLength(0);

    // Typing "Spectral" triggers debounced deep library search after 180ms
    fireEvent.change(input, { target: { value: "Spectral" } });
    expect(ragQueries).toHaveLength(0);
    act(() => {
      vi.advanceTimersByTime(200);
    });

    expect(await screen.findByTestId("spotlight-rag-chk-eig-42")).toBeInTheDocument();
    expect(screen.getByTestId("spotlight-paper-pap-trans")).toBeInTheDocument();
    expect(screen.getByTestId("spotlight-paper-pap-pdf")).toBeInTheDocument();
    expect(screen.getByTestId("spotlight-research-project-rp-spec")).toBeInTheDocument();
    expect(screen.getByTestId("spotlight-artifact-art-spec")).toBeInTheDocument();
    expect(screen.getByTestId("spotlight-mistake-mis-spec")).toBeInTheDocument();
    expect(screen.getByTestId("spotlight-skill-ks.math.spectral")).toBeInTheDocument();
    expect(ragQueries).toEqual(["Spectral"]);

    // Press Enter on top RAG hit -> jumps directly to PDF page & chunkId!
    fireEvent.keyDown(screen.getByTestId("spotlight-dialog"), { key: "Enter" });
    await waitFor(() =>
      expect(screen.getByTestId("location-probe")).toHaveTextContent(
        "/reader/m-linalg?page=14&chunkId=chk-eig-42",
      ),
    );

    // Reopen and verify paper without PDF jumps to /research?tab=library&paperId=...
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    fireEvent.change(await screen.findByTestId("spotlight-search-input"), {
      target: { value: "Spectral" },
    });
    act(() => {
      vi.advanceTimersByTime(200);
    });
    fireEvent.click(await screen.findByTestId("spotlight-paper-pap-trans"));
    await waitFor(() =>
      expect(screen.getByTestId("location-probe")).toHaveTextContent(
        "/research?tab=library&paperId=pap-trans",
      ),
    );

    // Reopen and verify paper WITH PDF jumps directly to reader
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    fireEvent.change(await screen.findByTestId("spotlight-search-input"), {
      target: { value: "Spectral" },
    });
    act(() => {
      vi.advanceTimersByTime(200);
    });
    fireEvent.click(await screen.findByTestId("spotlight-paper-pap-pdf"));
    await waitFor(() =>
      expect(screen.getByTestId("location-probe")).toHaveTextContent("/reader/m-paper-pdf"),
    );

    // Reopen and verify mistake jumps to /courses/:courseId?tab=mistakes
    fireEvent.keyDown(window, { key: "k", ctrlKey: true });
    fireEvent.change(await screen.findByTestId("spotlight-search-input"), {
      target: { value: "Spectral" },
    });
    act(() => {
      vi.advanceTimersByTime(200);
    });
    fireEvent.click(await screen.findByTestId("spotlight-mistake-mis-spec"));
    await waitFor(() =>
      expect(screen.getByTestId("location-probe")).toHaveTextContent(
        "/courses/c-math?tab=mistakes",
      ),
    );
  });
});
