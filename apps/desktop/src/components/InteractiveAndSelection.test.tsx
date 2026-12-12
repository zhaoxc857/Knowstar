import { useRef } from "react";
import { QueryClient } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { save } from "@tauri-apps/plugin-dialog";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { Route, useNavigate } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { ArtifactDetailPage } from "@/features/artifacts/ArtifactDetailPage";
import { PdfViewer } from "@/features/reader/PdfViewer";
import { TutorChatPane } from "@/features/tutor/TutorChatPane";
import { TutorDrawer } from "@/features/tutor/TutorDrawer";
import type {
  ArtifactDetail,
  Course,
  CreateFlashcardInput,
  CreateInteractiveArtifactInput,
  ExportArtifactRequest,
  InteractiveTemplateView,
  ResolvedChunk,
  SaveInteractiveTemplateInput,
  TutorMessage,
  TutorSaveToNoteInput,
} from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { DocRenderer } from "./DocRenderer";
import { FlashcardQuickModal } from "./FlashcardQuickModal";
import type { AgentSessionStartInput } from "@/lib/agentIpc";
import { InteractiveStudioModal } from "./InteractiveStudioModal";
import { SelectionActionMenu } from "./SelectionActionMenu";

const mockPdfGetTextContent = vi.fn(async () => ({
  items: [
    {
      str: "Selectable PDF text",
      dir: "ltr",
      width: 100,
      height: 12,
      transform: [12, 0, 0, 12, 50, 700],
      fontName: "f1",
      hasEOL: true,
    },
  ],
  styles: {
    f1: { fontFamily: "sans-serif", ascent: 0.8, descent: -0.2, vertical: false },
  },
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async () => () => {}),
}));

vi.mock("pdfjs-dist/legacy/build/pdf.mjs", () => {
  class MockTextLayer {
    private container: HTMLElement;
    private textContentSource: { items?: Array<{ str?: string }> };
    constructor(params: {
      container: HTMLElement;
      textContentSource: { items?: Array<{ str?: string }> };
    }) {
      this.container = params.container;
      this.textContentSource = params.textContentSource;
    }
    async render() {
      for (const item of this.textContentSource?.items ?? []) {
        if (item.str) {
          const span = document.createElement("span");
          span.textContent = item.str;
          this.container.appendChild(span);
        }
      }
    }
    cancel() {}
  }
  return {
    TextLayer: MockTextLayer,
    default: { TextLayer: MockTextLayer },
  };
});

vi.mock("@/lib/pdf", () => ({
  loadPdfDocument: vi.fn(() => ({
    promise: Promise.resolve({
      numPages: 3,
      getPage: vi.fn(async (pageNum: number) => ({
        pageNumber: pageNum,
        getViewport: ({ scale }: { scale: number }) => ({
          width: 600 * scale,
          height: 800 * scale,
        }),
        render: () => ({ promise: Promise.resolve(), cancel: vi.fn() }),
        getTextContent: mockPdfGetTextContent,
      })),
      cleanup: vi.fn(async () => {}),
    }),
    destroy: vi.fn(async () => {}),
  })),
}));

const SAMPLE_TEMPLATES: InteractiveTemplateView[] = [
  {
    id: "tpl-fc",
    slug: "flashcards",
    name: { "zh-CN": "交互式闪卡", "en-US": "Interactive Flashcards" },
    description: { "zh-CN": "翻卡记忆", "en-US": "Flip cards" },
    category: "study",
    source: "builtin",
    createdAt: 1000,
    updatedAt: 1000,
  },
  {
    id: "tpl-custom-1",
    slug: "custom-deck",
    name: { "zh-CN": "自定义模板", "en-US": "Custom Deck" },
    description: { "zh-CN": "自定义", "en-US": "Custom" },
    category: "custom",
    source: "custom",
    createdAt: 1000,
    updatedAt: 1000,
  },
];

function makeInteractiveArtifact(repairRounds = 0, id = "art-int-1"): ArtifactDetail {
  return {
    summary: {
      id,
      courseId: "c1",
      materialId: null,
      planId: null,
      taskId: null,
      skillId: "interactive.flashcards",
      stage: "learn",
      outputType: "interactive_html",
      title: `Eigen Flashcards (${id})`,
      outLang: "zh-CN",
      detailTier: null,
      createdAt: 1000,
      updatedAt: 1000,
    },
    contentMd: "<!doctype html><html><body><script id='ks-data'>{}</script></body></html>",
    sectionIds: [],
    citations: {},
    metadataJson: JSON.stringify({
      templateSlug: "flashcards",
      repairRounds,
      lastRuntimeError: null,
    }),
  };
}

describe("M4-B Interactive Studio, ArtifactDetailPage, SelectionActionMenu & Tutor Save-to-Note", () => {
  afterEach(async () => {
    cleanup();
    clearMocks();
    vi.restoreAllMocks();
    mockPdfGetTextContent.mockClear();
    useTutorDrawerStore.setState({
      isOpen: false,
      selectedSessionId: null,
      draftPrompt: "",
      context: {
        scopeType: "global",
        scopeId: null,
        materialId: null,
        kpId: null,
        mistakeId: null,
        artifactId: null,
        page: null,
        sectionTitle: null,
        selectionText: null,
        label: null,
      },
    });
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("InteractiveStudioModal creates template and free-HTML artifacts and deletes custom templates", async () => {
    let templates = [...SAMPLE_TEMPLATES];
    const createCalls: CreateInteractiveArtifactInput[] = [];
    const deletedIds: string[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "interactive_template_list") return templates;
      if (cmd === "interactive_template_delete") {
        const id = String((args as { id: string }).id);
        deletedIds.push(id);
        templates = templates.filter((t) => t.id !== id);
        return undefined;
      }
      if (cmd === "interactive_artifact_create") {
        const input = (args as { input: CreateInteractiveArtifactInput }).input;
        createCalls.push(input);
        return makeInteractiveArtifact(0);
      }
      if (cmd === "artifact_get") return makeInteractiveArtifact(0);
      return undefined;
    });

    const onClose = vi.fn();
    renderWithProviders(
      <InteractiveStudioModal isOpen onClose={onClose} courseId="c1" />,
      {
        route: "/courses/c1",
        path: "/courses/:courseId",
        extraRoutes: [
          <Route
            key="art"
            path="/artifacts/:artifactId"
            element={<div data-testid="navigated-artifact" />}
          />,
        ],
      },
    );

    await screen.findByTestId("interactive-template-option-flashcards");
    fireEvent.change(screen.getByTestId("interactive-title-input"), {
      target: { value: "Matrix Deck" },
    });
    fireEvent.change(screen.getByTestId("interactive-prompt-input"), {
      target: { value: "Create 5 cards" },
    });
    fireEvent.click(screen.getByTestId("interactive-generate-btn"));

    await waitFor(() => expect(createCalls).toHaveLength(1));
    expect(createCalls[0]).toMatchObject({
      courseId: "c1",
      templateSlug: "flashcards",
      title: "Matrix Deck",
      prompt: "Create 5 cards",
    });
    expect(await screen.findByTestId("navigated-artifact")).toBeInTheDocument();

    // Free HTML mode + Manage custom template deletion
    renderWithProviders(
      <InteractiveStudioModal isOpen onClose={vi.fn()} courseId="c1" />,
      {
        route: "/courses/c1",
        path: "/courses/:courseId",
        extraRoutes: [
          <Route
            key="art2"
            path="/artifacts/:artifactId"
            element={<div data-testid="navigated-artifact-2" />}
          />,
        ],
      },
    );

    fireEvent.click(await screen.findByTestId("interactive-tab-manage"));
    fireEvent.click(await screen.findByTestId("interactive-delete-template-tpl-custom-1"));
    expect(await screen.findByTestId("confirm-modal")).toBeInTheDocument();
    expect(deletedIds).toEqual([]);
    fireEvent.click(screen.getByTestId("confirm-modal-cancel"));
    expect(screen.queryByTestId("confirm-modal")).not.toBeInTheDocument();
    expect(deletedIds).toEqual([]);

    fireEvent.click(screen.getByTestId("interactive-delete-template-tpl-custom-1"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(deletedIds).toEqual(["tpl-custom-1"]));

    fireEvent.click(screen.getByTestId("interactive-tab-free-html"));
    fireEvent.change(screen.getByTestId("interactive-title-input"), {
      target: { value: "Free Demo" },
    });
    fireEvent.change(screen.getByTestId("interactive-raw-html-input"), {
      target: { value: "<html><body><h1>Hi</h1></body></html>" },
    });
    fireEvent.click(screen.getByTestId("interactive-generate-btn"));
    await waitFor(() => expect(createCalls).toHaveLength(2));
    expect(createCalls[1].rawHtml).toContain("<h1>Hi</h1>");
  });

  it("ArtifactDetailPage enforces 2-round repair cap, saves as template, and exports .html", async () => {
    let artifact = makeInteractiveArtifact(0);
    const savedTemplates: SaveInteractiveTemplateInput[] = [];
    const exportRequests: ExportArtifactRequest[] = [];
    vi.mocked(save).mockResolvedValue("C:\\exports\\eigen.html");

    mockIPC((cmd, args) => {
      if (cmd === "artifact_get") return artifact;
      if (cmd === "interactive_artifact_repair") {
        const nextRound = JSON.parse(artifact.metadataJson).repairRounds + 1;
        artifact = makeInteractiveArtifact(nextRound);
        return {
          artifact,
          repairRound: nextRound,
          maxRounds: 2,
          repairedSummary: `Round ${nextRound} fixed`,
        };
      }
      if (cmd === "interactive_template_save") {
        const input = (args as { input: SaveInteractiveTemplateInput }).input;
        savedTemplates.push(input);
        return {
          ...SAMPLE_TEMPLATES[1],
          name: input.name,
          category: input.category,
          htmlTemplate: input.htmlTemplate,
          jsonSchema: "{}",
        };
      }
      if (cmd === "export_check_tools") {
        return {
          pandocAvailable: true,
          pandocPath: "pandoc",
          pandocVersion: "3.1",
          typstAvailable: true,
          typstPath: "typst",
          typstVersion: "0.11",
          fontsAvailable: true,
          cjkFonts: ["Noto Sans SC"],
        };
      }
      if (cmd === "export_artifact") {
        const req = (args as { req: ExportArtifactRequest }).req;
        exportRequests.push(req);
        return {
          outputPath: req.outputPath,
          format: req.format,
          bytesWritten: 1024,
          artifactCount: 1,
          missingCitations: 0,
          warnings: [],
        };
      }
      return undefined;
    });

    renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art-int-1",
      path: "/artifacts/:artifactId",
    });

    const iframe = (await screen.findByTestId("sandbox-frame")) as HTMLIFrameElement;
    expect(iframe.getAttribute("sandbox")).toBe("allow-scripts");

    const triggerIframeError = (msg: string) => {
      const currentIframe = screen.getByTestId("sandbox-frame") as HTMLIFrameElement;
      const win = {} as Window;
      Object.defineProperty(currentIframe, "contentWindow", {
        value: win,
        configurable: true,
      });
      fireEvent(
        window,
        new MessageEvent("message", {
          source: win,
          origin: "null",
          data: {
            source: "knowstar-sandbox",
            type: "runtime-error",
            artifactId: "art-int-1",
            message: msg,
          },
        }),
      );
    };

    // Round 1
    triggerIframeError("Boom 1");
    expect(await screen.findByTestId("interactive-repair-banner")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("interactive-repair-btn"));
    expect(await screen.findByTestId("interactive-repair-summary")).toHaveTextContent("1 / 2");

    // Round 2
    triggerIframeError("Boom 2");
    await screen.findByTestId("interactive-repair-banner");
    fireEvent.click(screen.getByTestId("interactive-repair-btn"));
    expect(await screen.findByTestId("interactive-repair-summary")).toHaveTextContent("2 / 2");

    // Exhausted after 2 rounds
    triggerIframeError("Boom 3");
    await screen.findByTestId("interactive-repair-banner");
    expect(screen.getByTestId("interactive-repair-btn")).toBeDisabled();

    // Save as template
    fireEvent.click(screen.getByTestId("artifact-save-template-btn"));
    expect(await screen.findByTestId("save-template-modal")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("save-template-submit"));
    await waitFor(() => expect(savedTemplates).toHaveLength(1));
    expect(savedTemplates[0].htmlTemplate).toContain("ks-data");

    // Export modal restricted to html
    fireEvent.click(screen.getByTestId("artifact-export-btn"));
    expect(await screen.findByTestId("export-format-html")).toBeInTheDocument();
    expect(screen.queryByTestId("export-format-markdown")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await waitFor(() => expect(exportRequests).toHaveLength(1));
    expect(exportRequests[0].format).toBe("html");
  });

  it("SelectionActionMenu triggers action on selection and FlashcardQuickModal resolves fallback course", async () => {
    const actions: Array<{ action: string; text: string }> = [];
    const createdCards: CreateFlashcardInput[] = [];
    const courses: Course[] = [
      {
        id: "c-fallback",
        title: "Probability 101",
        description: null,
        isImplicit: false,
        materialCount: 1,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd, args) => {
      if (cmd === "course_list") return courses;
      if (cmd === "flashcard_create") {
        const input = (args as { input: CreateFlashcardInput }).input;
        createdCards.push(input);
        return {
          id: "fc-1",
          courseId: input.courseId ?? "c-fallback",
          kpId: null,
          kpTitle: null,
          front: input.front,
          back: input.back,
          tags: input.tags ?? [],
          sourceTaskId: null,
          createdAt: 1000,
          updatedAt: 1000,
        };
      }
      return undefined;
    });

    function Harness() {
      const ref = useRef<HTMLDivElement | null>(null);
      return (
        <div>
          <div ref={ref} data-testid="selection-region">
            Bayes theorem relates conditional probabilities.
          </div>
          <SelectionActionMenu
            containerRef={ref}
            onAction={(action, text) => actions.push({ action, text })}
          />
        </div>
      );
    }

    renderWithProviders(<Harness />);
    const region = screen.getByTestId("selection-region");
    const textNode = region.firstChild!;
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, 13);
    range.getBoundingClientRect = () =>
      ({
        top: 120,
        left: 160,
        bottom: 140,
        right: 260,
        width: 100,
        height: 20,
        x: 160,
        y: 120,
        toJSON: () => ({}),
      }) as DOMRect;
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);

    fireEvent.mouseUp(region);

    expect(await screen.findByTestId("selection-action-menu")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("selection-action-flashcard"));
    expect(actions).toEqual([{ action: "addFlashcard", text: "Bayes theorem" }]);

    // Render FlashcardQuickModal without courseId/materialId/planId -> fallback course selector
    renderWithProviders(
      <FlashcardQuickModal
        isOpen
        onClose={vi.fn()}
        initialFront="Bayes theorem"
        initialBack="P(A|B) = P(B|A)P(A)/P(B)"
      />,
    );

    const select = await screen.findByTestId("flashcard-course-select");
    await waitFor(() => expect((select as HTMLSelectElement).value).toBe("c-fallback"));
    fireEvent.change(screen.getByTestId("flashcard-tags-input"), {
      target: { value: "prob, bayes" },
    });
    fireEvent.click(screen.getByTestId("flashcard-save-btn"));

    await waitFor(() => expect(createdCards).toHaveLength(1));
    expect(createdCards[0]).toMatchObject({
      courseId: "c-fallback",
      front: "Bayes theorem",
      tags: ["prob", "bayes"],
    });
    expect(await screen.findByTestId("flashcard-quick-success")).toBeInTheDocument();
  });

  it("TutorChatPane invokes tutor_save_to_note preserving citations and opens saved note", async () => {
    const saveCalls: TutorSaveToNoteInput[] = [];
    const chunk: ResolvedChunk = {
      chunkId: "ck_la_1",
      materialId: "m1",
      materialTitle: "Linear Algebra.pdf",
      sectionId: "sec1",
      sectionTitle: "Eigenvalues",
      pageStart: 4,
      pageEnd: 4,
      bboxJson: null,
      snippet: "Av = lambda v",
    };
    const msgs: TutorMessage[] = [
      {
        id: "m-u1",
        sessionId: "sess-1",
        role: "user",
        content: "Explain eigenvalues",
        citations: [],
        citationsJson: null,
        contextSnippet: null,
        tokenIn: 0,
        tokenOut: 0,
        createdAt: "2026-12-05T10:00:00Z",
      },
      {
        id: "m-a1",
        sessionId: "sess-1",
        role: "assistant",
        content: "Eigenvalues satisfy $Av = \\lambda v$ [[cite:ck_la_1|p.4]].",
        citations: [chunk],
        citationsJson: JSON.stringify([chunk]),
        contextSnippet: null,
        tokenIn: 10,
        tokenOut: 20,
        createdAt: "2026-12-05T10:00:05Z",
      },
    ];

    mockIPC((cmd, args) => {
      if (cmd === "tutor_save_to_note") {
        const input = (args as { input: TutorSaveToNoteInput }).input;
        saveCalls.push(input);
        return {
          summary: {
            id: "art-saved-note-1",
            courseId: "c1",
            materialId: "m1",
            planId: null,
            taskId: null,
            skillId: "tutor.note",
            stage: "learn",
            outputType: "document",
            title: "Eigenvalues Note",
            outLang: "zh-CN",
            detailTier: null,
            createdAt: 1000,
            updatedAt: 1000,
          },
          contentMd: msgs[1].content,
          sectionIds: [],
          citations: { ck_la_1: chunk },
          metadataJson: "{}",
        } satisfies ArtifactDetail;
      }
      return undefined;
    });

    renderWithProviders(
      <TutorChatPane
        sessionId="sess-1"
        messages={msgs}
        pendingTurn={null}
        isStreaming={false}
        lastUsage={null}
        hasModel
        onSend={vi.fn(async () => {})}
        onCancel={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId("tutor-save-turn-note-btn-m-a1"));
    await waitFor(() => expect(saveCalls).toHaveLength(1));
    expect(saveCalls[0]).toEqual({ sessionId: "sess-1", messageIds: ["m-a1"] });

    const openLink = await screen.findByTestId("tutor-open-saved-note-btn");
    expect(openLink).toHaveAttribute("href", "/artifacts/art-saved-note-1");
  });

  it("DocRenderer toggles SelectionActionMenu via enableSelectionMenu and tutor actions open TutorDrawer with selection text", async () => {
    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return {
          uiLang: "en-US",
          outputLang: null,
          theme: "light",
          roles: { main: { providerId: "p1", model: "deepseek-chat" } },
        };
      }
      if (cmd === "tutor_session_list") return [];
      if (cmd === "skill_list") return [];
      return undefined;
    });

    const selectTextIn = (container: HTMLElement) => {
      const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT);
      const textNode = walker.nextNode()!;
      const range = document.createRange();
      range.setStart(textNode, 0);
      range.setEnd(textNode, Math.min(18, textNode.textContent?.length ?? 0));
      range.getBoundingClientRect = () =>
        ({
          top: 140,
          left: 160,
          bottom: 160,
          right: 260,
          width: 100,
          height: 20,
          x: 160,
          y: 140,
          toJSON: () => ({}),
        }) as DOMRect;
      const sel = window.getSelection()!;
      sel.removeAllRanges();
      sel.addRange(range);
      fireEvent.mouseUp(container);
    };

    const { unmount } = renderWithProviders(
      <DocRenderer
        content="Eigenvalues satisfy Av = lambda v."
        autoResolveCitations={false}
        enableSelectionMenu={false}
      />,
    );
    selectTextIn(screen.getByTestId("doc-renderer"));
    await new Promise((r) => setTimeout(r, 25));
    expect(screen.queryByTestId("selection-action-menu")).not.toBeInTheDocument();
    unmount();

    renderWithProviders(
      <>
        <DocRenderer
          content="Eigenvalues satisfy Av = lambda v."
          autoResolveCitations={false}
          enableSelectionMenu
          selectionContext={{ courseId: "c1", artifactId: "art-1", label: "Eigen Notes" }}
        />
        <TutorDrawer />
      </>,
    );

    const renderer = screen.getByTestId("doc-renderer");
    selectTextIn(renderer);
    expect(await screen.findByTestId("selection-action-menu")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("selection-action-explain"));
    let drawer = await screen.findByTestId("tutor-drawer");
    expect(within(drawer).getByTestId("tutor-context-snippet")).toHaveTextContent(
      "Eigenvalues satisf",
    );
    const explainBox = within(drawer).getByPlaceholderText(/Ask the AI tutor/i) as HTMLTextAreaElement;
    await waitFor(() => expect(explainBox.value).toContain("Eigenvalues satisf"));

    act(() => {
      useTutorDrawerStore.getState().closeTutor();
    });
    await waitFor(() => expect(screen.queryByTestId("tutor-drawer")).not.toBeInTheDocument());

    selectTextIn(renderer);
    expect(await screen.findByTestId("selection-action-menu")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("selection-action-quiz"));
    drawer = await screen.findByTestId("tutor-drawer");
    expect(within(drawer).getByTestId("tutor-context-snippet")).toHaveTextContent(
      "Eigenvalues satisf",
    );
    const quizBox = within(drawer).getByPlaceholderText(/Ask the AI tutor/i) as HTMLTextAreaElement;
    await waitFor(() => expect(quizBox.value).toMatch(/practice question/i));
  });

  it("PdfViewer renders .textLayer content when pdfPage.getTextContent is provided", async () => {
    mockIPC((cmd) => {
      if (cmd === "material_read_bytes") {
        return [0x25, 0x50, 0x44, 0x46];
      }
      return undefined;
    });

    renderWithProviders(
      <PdfViewer materialId="mat-pdf-1" page={1} totalPages={3} onPageChange={vi.fn()} />,
    );

    const textLayer = await screen.findByTestId("pdf-text-layer");
    expect(textLayer).toHaveClass("textLayer");
    expect(
      await within(textLayer).findByText("Selectable PDF text", {}, { timeout: 3000 }),
    ).toBeInTheDocument();
    expect(mockPdfGetTextContent).toHaveBeenCalledTimes(1);
  });

  it("ArtifactDetailPage resets repairRoundOverride and runtimeError when navigating to a fresh artifact", async () => {
    const exhausted = makeInteractiveArtifact(2, "art-exhausted");
    const fresh = makeInteractiveArtifact(0, "art-fresh");

    mockIPC((cmd, args) => {
      if (cmd === "artifact_get") {
        const id = String(
          (args as { artifactId?: string; id?: string }).artifactId ??
            (args as { id?: string }).id ??
            "",
        );
        return id === "art-exhausted" ? exhausted : fresh;
      }
      return undefined;
    });

    function ArtifactRouteHarness() {
      const navigate = useNavigate();
      return (
        <div>
          <button
            type="button"
            data-testid="nav-fresh-artifact"
            onClick={() => navigate("/artifacts/art-fresh")}
          >
            Next Artifact
          </button>
          <ArtifactDetailPage />
        </div>
      );
    }

    renderWithProviders(<ArtifactRouteHarness />, {
      route: "/artifacts/art-exhausted",
      path: "/artifacts/:artifactId",
    });

    const iframeExhausted = (await screen.findByTestId("sandbox-frame")) as HTMLIFrameElement;
    const winExhausted = {} as Window;
    Object.defineProperty(iframeExhausted, "contentWindow", {
      value: winExhausted,
      configurable: true,
    });
    fireEvent(
      window,
      new MessageEvent("message", {
        source: winExhausted,
        origin: "null",
        data: {
          source: "knowstar-sandbox",
          type: "runtime-error",
          artifactId: "art-exhausted",
          message: "Exhausted failure",
        },
      }),
    );

    const exhaustedBanner = await screen.findByTestId("interactive-repair-banner");
    expect(exhaustedBanner).toHaveTextContent("2 / 2");
    expect(screen.getByTestId("interactive-repair-btn")).toBeDisabled();

    fireEvent.click(screen.getByTestId("nav-fresh-artifact"));

    await waitFor(() =>
      expect(
        (screen.getByTestId("sandbox-frame") as HTMLIFrameElement).getAttribute("src"),
      ).toContain("art-fresh"),
    );
    expect(screen.queryByTestId("interactive-repair-banner")).not.toBeInTheDocument();

    const iframeFresh = screen.getByTestId("sandbox-frame") as HTMLIFrameElement;
    const winFresh = {} as Window;
    Object.defineProperty(iframeFresh, "contentWindow", {
      value: winFresh,
      configurable: true,
    });
    fireEvent(
      window,
      new MessageEvent("message", {
        source: winFresh,
        origin: "null",
        data: {
          source: "knowstar-sandbox",
          type: "runtime-error",
          artifactId: "art-fresh",
          message: "Fresh artifact failure",
        },
      }),
    );

    const freshBanner = await screen.findByTestId("interactive-repair-banner");
    expect(freshBanner).toHaveTextContent("0 / 2");
    expect(screen.getByTestId("interactive-repair-btn")).toBeEnabled();
  });

  it("DocRenderer propagates material scopeKind/scopeId into SelectionActionMenu and guards __research_library__ (R2-03)", async () => {
    const startCalls: AgentSessionStartInput[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startCalls.push(input);
        return {
          session: {
            id: `sess_doc_${startCalls.length}`,
            title: "Socratic Walkthrough",
            scopeType: input.scopeKind ?? "global",
            scopeId: input.scopeId ?? null,
            materialId: input.scopeKind === "material" ? (input.scopeId ?? null) : null,
            kpId: null,
            mistakeId: null,
            artifactId: null,
            providerId: null,
            modelId: null,
            createdAt: "2026-01-01T00:00:00.000Z",
            updatedAt: "2026-01-01T00:00:00.000Z",
          },
          agentId: "socratic-coach",
          agentName: "苏格拉底引导教练",
          messages: [],
          phase: "diagnose",
          phaseTitle: "定位知识断点",
          hintLevel: 0,
          maxHintLevel: 4,
          turnCount: 0,
          completed: false,
          revealUnlocked: false,
          canUnlockReveal: false,
          toolEvents: [],
          summary: null,
          mistakeId: null,
          flawedRule: null,
          invariantRule: null,
          mistakeResolved: false,
          verifiedByAttemptId: null,
          defenseMode: false,
        };
      }
      return undefined;
    });

    const selectRendererText = (container: HTMLElement) => {
      const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT);
      const textNode = walker.nextNode()!;
      const range = document.createRange();
      range.setStart(textNode, 0);
      range.setEnd(textNode, Math.min(18, textNode.textContent?.length ?? 0));
      range.getBoundingClientRect = () =>
        ({
          top: 100,
          left: 120,
          bottom: 120,
          right: 220,
          width: 100,
          height: 20,
          x: 120,
          y: 100,
          toJSON: () => ({}),
        }) as DOMRect;
      const sel = window.getSelection()!;
      sel.removeAllRanges();
      sel.addRange(range);
      fireEvent.mouseUp(container);
    };

    const first = renderWithProviders(
      <DocRenderer
        content="Singular value decomposition applies to any matrix."
        autoResolveCitations={false}
        enableSelectionMenu
        selectionContext={{ courseId: "c1", materialId: "mat_course_1" }}
      />,
    );
    selectRendererText(screen.getByTestId("doc-renderer"));
    fireEvent.click(await screen.findByTestId("selection-action-socratic-walkthrough"));
    await waitFor(() => expect(startCalls).toHaveLength(1));
    expect(startCalls[0].scopeKind).toBe("material");
    expect(startCalls[0].scopeId).toBe("mat_course_1");
    first.unmount();

    renderWithProviders(
      <DocRenderer
        content="Research paper excerpt under __research_library__."
        autoResolveCitations={false}
        enableSelectionMenu
        selectionContext={{ courseId: "__research_library__", materialId: "mat_res_1" }}
      />,
    );
    selectRendererText(screen.getByTestId("doc-renderer"));
    fireEvent.click(await screen.findByTestId("selection-action-socratic-walkthrough"));
    await waitFor(() => expect(startCalls).toHaveLength(2));
    expect(startCalls[1].scopeKind).toBe("global");
    expect(startCalls[1].scopeId).toBeNull();
  });

  it("enables research selection actions for paper & research_project scopes and saves paper notes via research_note_upsert without opening FlashcardQuickModal", async () => {
    const noteUpsertCalls: Array<Record<string, unknown>> = [];
    mockIPC((cmd, args) => {
      if (cmd === "research_note_upsert") {
        const input = (args as { input: Record<string, unknown> }).input;
        noteUpsertCalls.push(input);
        return {
          id: "pnote-1",
          paperId: input.paperId,
          pageNumber: input.pageNumber ?? 1,
          quoteText: input.quoteText ?? null,
          contentMd: input.contentMd,
          noteKind: input.noteKind ?? "insight",
          createdAt: 1000,
          updatedAt: 1000,
        };
      }
      return undefined;
    });

    const selectFirstWords = (container: HTMLElement) => {
      const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT);
      const textNode = walker.nextNode()!;
      const range = document.createRange();
      range.setStart(textNode, 0);
      range.setEnd(textNode, Math.min(24, textNode.textContent?.length ?? 0));
      range.getBoundingClientRect = () =>
        ({
          top: 120,
          left: 160,
          bottom: 140,
          right: 260,
          width: 100,
          height: 20,
          x: 160,
          y: 120,
          toJSON: () => ({}),
        }) as DOMRect;
      const sel = window.getSelection()!;
      sel.removeAllRanges();
      sel.addRange(range);
      fireEvent.mouseUp(container);
    };

    const invalidateSpy = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    const paperRender = renderWithProviders(
      <DocRenderer
        content="Scaled dot-product attention divides by sqrt(d_k)."
        autoResolveCitations={false}
        enableSelectionMenu
        selectionContext={{ paperId: "paper_attn_1", page: 4 }}
      />,
    );

    selectFirstWords(screen.getByTestId("doc-renderer"));
    const saveNoteBtn = await screen.findByTestId("selection-action-save-note");
    expect(screen.getByTestId("selection-action-translate-academic")).toBeInTheDocument();
    expect(screen.getByTestId("selection-action-explain-formula")).toBeInTheDocument();

    fireEvent.click(saveNoteBtn);
    await waitFor(() => expect(noteUpsertCalls).toHaveLength(1));
    expect(noteUpsertCalls[0]).toMatchObject({
      paperId: "paper_attn_1",
      pageNumber: 4,
      quoteText: "Scaled dot-product atten",
      contentMd: "Scaled dot-product atten",
    });
    expect(screen.queryByTestId("flashcard-quick-modal")).not.toBeInTheDocument();
    await waitFor(() =>
      expect(invalidateSpy).toHaveBeenCalledWith({
        queryKey: ["researchNotes", "paper_attn_1"],
      }),
    );
    paperRender.unmount();

    // Project-level saveResearchNote opens Tutor scoped to research_project instead of FlashcardQuickModal
    renderWithProviders(
      <DocRenderer
        content="Charter hypothesis H1 targets 30% prefill latency reduction."
        autoResolveCitations={false}
        enableSelectionMenu
        selectionContext={{ researchProjectId: "proj_sparse_1" }}
      />,
    );
    selectFirstWords(screen.getByTestId("doc-renderer"));
    fireEvent.click(await screen.findByTestId("selection-action-save-note"));
    expect(screen.queryByTestId("flashcard-quick-modal")).not.toBeInTheDocument();
    expect(useTutorDrawerStore.getState().isOpen).toBe(true);
    expect(useTutorDrawerStore.getState().context.scopeType).toBe("research_project");
    expect(useTutorDrawerStore.getState().context.scopeId).toBe("proj_sparse_1");
  });
});
