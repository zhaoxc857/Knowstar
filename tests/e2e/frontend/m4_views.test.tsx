import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { RouterProvider } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import {
  emitMockTauriEvent,
  mockDialogSave,
  mockInvoke,
  mockState,
  resetMockState,
  type MockArtifactDetail,
  type MockCourse,
  type MockMaterial,
  type MockMistake,
  type MockResolvedChunk,
  type MockStudyPlan,
  type MockTutorMessage,
  type MockTutorSession,
} from "./setup";

async function renderApp(initialRoute = "/") {
  cleanup();
  window.location.hash = `#${initialRoute}`;
  await act(async () => {
    await preloadRouteForPathname(initialRoute);
    await router.navigate(initialRoute);
  });
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

function readerSelection(text: string): Selection {
  return {
    rangeCount: 1,
    getRangeAt: () => ({ commonAncestorContainer: screen.getByTestId("reader-region") }),
    toString: () => text,
  } as unknown as Selection;
}

function seedTutorBase(uiLang: "zh-CN" | "en-US" = "en-US") {
  const now = Date.now();
  const nowIso = "2026-12-03T10:00:00.000Z";
  const course: MockCourse = {
    id: "c-m4",
    title: "Linear Algebra",
    description: "Matrix theory and eigenvalues",
    isImplicit: false,
    materialCount: 1,
    createdAt: now,
    updatedAt: now,
  };
  const mat: MockMaterial = {
    id: "mat-m4-1",
    courseId: course.id,
    kind: "pdf",
    title: "Eigenvalues Textbook.pdf",
    filePath: "C:\\fixtures\\eigen.pdf",
    sha256: "e".repeat(64),
    pageCount: 6,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: now,
    updatedAt: now,
  };
  const plan: MockStudyPlan = {
    id: "p-m4",
    courseId: course.id,
    title: "Midterm Prep",
    goal: "Master diagonalization",
    deadline: now + 7 * 86_400_000,
    materialIds: [mat.id],
    createdAt: now,
    updatedAt: now,
  };
  const chunk: MockResolvedChunk = {
    chunkId: "chk-m4-1",
    materialId: mat.id,
    materialTitle: mat.title,
    sectionId: "sec-m4-1",
    sectionTitle: "Spectral Theorem",
    pageStart: 5,
    pageEnd: 5,
    bboxJson: null,
    snippet: "Every real symmetric matrix is orthogonally diagonalizable.",
  };
  const artifact: MockArtifactDetail = {
    summary: {
      id: "art-m4",
      courseId: course.id,
      materialId: mat.id,
      planId: null,
      taskId: "task-m4",
      skillId: "ks.learn.lecture-notes",
      stage: "learn",
      outputType: "document",
      title: "Spectral Theorem Notes",
      outLang: uiLang,
      detailTier: "standard",
      createdAt: now,
      updatedAt: now,
    },
    contentMd: "# Spectral Theorem\n\nSymmetric matrices have real eigenvalues.",
    sectionIds: ["sec-m4-1"],
    citations: { [chunk.chunkId]: chunk },
    metadataJson: "{}",
  };
  const mistake: MockMistake = {
    id: "m-1",
    courseId: course.id,
    kpId: "kp-m4-1",
    kpTitle: "Orthogonal Matrices",
    questionId: "q-m4-1",
    attemptId: "att-m4-1",
    stem: "Is every invertible matrix diagonalizable?",
    userAnswerJson: '"true"',
    correctAnswerJson: '"false"',
    errorType: "concept_confusion",
    errorReason: "Shear matrices are invertible but not diagonalizable.",
    sourceImagePath: null,
    status: "open",
    notes: null,
    createdAt: now,
    updatedAt: now,
  };

  resetMockState({
    settings: {
      uiLang,
      outputLang: null,
      theme: "light",
      roles: {
        main: { providerId: "prov-ds", model: "deepseek-chat" },
      },
    },
    providers: [
      {
        id: "prov-ds",
        name: "DeepSeek",
        kind: "deepseek",
        baseUrl: "https://api.deepseek.com",
        hasKey: true,
        models: [
          {
            id: "deepseek-chat",
            caps: { vision: false, json: true, tools: true, reasoning: true, contextWindow: 64_000 },
          },
        ],
      },
    ],
    courses: [course],
    materials: [mat],
    details: {
      [mat.id]: {
        material: mat,
        sections: [
          {
            id: "sec-m4-1",
            materialId: mat.id,
            parentId: null,
            ord: 0,
            level: 1,
            title: "Spectral Theorem",
            pageStart: 1,
            pageEnd: 6,
          },
        ],
        textContent: null,
        slideImages: [],
      },
    },
    plans: [plan],
    artifacts: [artifact],
    mistakes: [mistake],
    resolvedChunks: { [chunk.chunkId]: chunk },
    tutorSessions: [],
    tutorMessages: {},
  });

  return { course, mat, plan, chunk, artifact, mistake, nowIso };
}

afterEach(() => {
  cleanup();
  // PDF and slide fixtures reuse the same workspace, material ID and hash.
  // Reset jsdom storage between tests, while retaining progress across routes within a test.
  window.localStorage.clear();
  vi.restoreAllMocks();
});

describe("M4 Contextual AI Tutor Frontend E2E (M4-01, M4-02, M4-03)", () => {
  it("T1-M4-01-4: PlaygroundPage lists, creates, selects, and deletes tutor sessions", async () => {
    const { course, nowIso } = seedTutorBase("en-US");
    const sess1: MockTutorSession = {
      id: "sess-1",
      title: "Global Limits Chat",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: "prov-ds",
      modelId: "deepseek-chat",
      createdAt: nowIso,
      updatedAt: "2026-12-03T10:02:00.000Z",
    };
    const sess2: MockTutorSession = {
      id: "sess-2",
      title: "Course Notes Chat",
      scopeType: "course",
      scopeId: course.id,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: "prov-ds",
      modelId: "deepseek-chat",
      createdAt: nowIso,
      updatedAt: "2026-12-03T10:01:00.000Z",
    };
    mockState.tutorSessions = [sess1, sess2];
    mockState.tutorMessages = {
      "sess-1": [
        {
          id: "msg-1",
          sessionId: "sess-1",
          role: "user",
          content: "Explain delta-epsilon limits",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 0,
          tokenOut: 0,
          createdAt: nowIso,
        },
        {
          id: "msg-2",
          sessionId: "sess-1",
          role: "assistant",
          content: "A limit holds when every epsilon neighborhood admits a delta radius.",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 10,
          tokenOut: 14,
          createdAt: nowIso,
        },
      ],
      "sess-2": [],
    };

    await initI18n("en-US");
    await renderApp("/playground");

    expect(await screen.findByTestId("playground-session-item-sess-1")).toBeInTheDocument();
    expect(screen.getByTestId("playground-session-item-sess-2")).toBeInTheDocument();

    // Select sess-1 -> loads history and updates URL ?sessionId=
    fireEvent.click(within(screen.getByTestId("playground-session-item-sess-1")).getByText("Global Limits Chat"));
    expect(
      await screen.findByText("A limit holds when every epsilon neighborhood admits a delta radius."),
    ).toBeInTheDocument();
    expect(window.location.hash).toContain("sessionId=sess-1");

    // Start new session and send prompt -> creates session via tutor_session_create
    fireEvent.click(screen.getByTestId("playground-new-session-btn"));
    expect(window.location.hash).not.toContain("sessionId=");
    const textarea = await screen.findByPlaceholderText(/Ask something/i);
    fireEvent.change(textarea, { target: { value: "New Eigenvalue Question" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    expect(await screen.findByText("Mock response ready.")).toBeInTheDocument();
    expect(mockState.tutorSessions.length).toBe(3);

    // Delete sess-2 via ConfirmModal
    fireEvent.click(screen.getByTestId("playground-delete-session-sess-2"));
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("tutor_session_delete", { sessionId: "sess-2" }),
    );
    await waitFor(() =>
      expect(screen.queryByTestId("playground-session-item-sess-2")).not.toBeInTheDocument(),
    );
  });

  it("T1-M4-01-5: PlaygroundPage scope selector switches targets and syncs URL ?sessionId=", async () => {
    const { course, mat, plan, nowIso } = seedTutorBase("en-US");
    const sessCourse: MockTutorSession = {
      id: "sess-course",
      title: "Linear Algebra Session",
      scopeType: "course",
      scopeId: course.id,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: "prov-ds",
      modelId: "deepseek-chat",
      createdAt: nowIso,
      updatedAt: nowIso,
    };
    mockState.tutorSessions = [sessCourse];
    mockState.tutorMessages = { "sess-course": [] };

    await initI18n("en-US");
    await renderApp("/playground");

    const scopeSelect = (await screen.findByTestId("playground-scope-type")) as HTMLSelectElement;
    expect(scopeSelect.value).toBe("global");
    expect(screen.queryByTestId("playground-scope-target")).not.toBeInTheDocument();

    fireEvent.change(scopeSelect, { target: { value: "course" } });
    const targetSelect = (await screen.findByTestId("playground-scope-target")) as HTMLSelectElement;
    await waitFor(() => expect(within(targetSelect).getByText(course.title)).toBeInTheDocument());

    fireEvent.change(scopeSelect, { target: { value: "plan" } });
    await waitFor(() => expect(within(screen.getByTestId("playground-scope-target")).getByText(plan.title)).toBeInTheDocument());

    fireEvent.change(scopeSelect, { target: { value: "material" } });
    await waitFor(() => expect(within(screen.getByTestId("playground-scope-target")).getByText(mat.title)).toBeInTheDocument());

    // Navigating directly to ?sessionId=sess-course syncs draftScopeType and target
    cleanup();
    await renderApp("/playground?sessionId=sess-course");
    await waitFor(() =>
      expect((screen.getByTestId("playground-scope-type") as HTMLSelectElement).value).toBe("course"),
    );
    await waitFor(() =>
      expect((screen.getByTestId("playground-scope-target") as HTMLSelectElement).value).toBe(course.id),
    );
  });

  it("T2-M4-01-3: PlaygroundPage handles empty session list and missing sessionId error banner", async () => {
    seedTutorBase("en-US");
    await initI18n("en-US");

    await renderApp("/playground");
    expect(await screen.findByText(/No saved sessions yet/i)).toBeInTheDocument();

    cleanup();
    await renderApp("/playground?sessionId=missing-sess-xyz");
    const alert = await screen.findByTestId("playground-error-banner");
    expect(alert).toHaveAttribute("role", "alert");
    expect(alert.textContent).toMatch(/Tutor session not found|missing-sess-xyz/i);
  });

  it("T2-M4-01-4: ConfirmModal session delete cancel preserves session and confirm deletes", async () => {
    const { nowIso } = seedTutorBase("en-US");
    mockState.tutorSessions = [
      {
        id: "sess-del-1",
        title: "Keep Or Delete",
        scopeType: "global",
        scopeId: null,
        materialId: null,
        kpId: null,
        mistakeId: null,
        artifactId: null,
        providerId: "prov-ds",
        modelId: "deepseek-chat",
        createdAt: nowIso,
        updatedAt: nowIso,
      },
    ];
    mockState.tutorMessages = { "sess-del-1": [] };
    const confirmSpy = vi.spyOn(window, "confirm");

    await initI18n("en-US");
    await renderApp("/playground");

    fireEvent.click(await screen.findByTestId("playground-delete-session-sess-del-1"));
    expect(confirmSpy).not.toHaveBeenCalled();
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-cancel"));
    await waitFor(() => expect(screen.queryByTestId("confirm-modal")).not.toBeInTheDocument());
    expect(mockInvoke).not.toHaveBeenCalledWith("tutor_session_delete", expect.anything());
    expect(screen.getByTestId("playground-session-item-sess-del-1")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("playground-delete-session-sess-del-1"));
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("tutor_session_delete", { sessionId: "sess-del-1" }),
    );
    expect(confirmSpy).not.toHaveBeenCalled();
  });

  it("T2-M4-01-5: Blank prompt and missing role model guards prevent tutor_send", async () => {
    seedTutorBase("en-US");
    mockState.settings.roles = {};
    await initI18n("en-US");

    await renderApp("/playground");
    expect(await screen.findByTestId("tutor-no-model-empty")).toBeInTheDocument();
    expect(screen.getByTestId("tutor-send-btn")).toBeDisabled();

    // Configure main role, verify whitespace-only prompt does not invoke tutor_send, and unconfigured reasoner shows guard
    cleanup();
    seedTutorBase("en-US");
    await renderApp("/playground");
    await screen.findByText("deepseek-chat");

    const textarea = screen.getByPlaceholderText(/Ask something/i);
    fireEvent.change(textarea, { target: { value: "   \n   " } });
    expect(screen.getByTestId("tutor-send-btn")).toBeDisabled();
    fireEvent.keyDown(textarea, { key: "Enter", shiftKey: false });
    expect(mockInvoke).not.toHaveBeenCalledWith("tutor_send", expect.anything());

    fireEvent.change(screen.getByLabelText("Role"), { target: { value: "reasoner" } });
    expect(await screen.findByTestId("tutor-no-model-empty")).toBeInTheDocument();
    expect(screen.getByTestId("tutor-send-btn")).toBeDisabled();
  });

  it("T1-M4-02-4: llm:delta and llm:done stream content and reasoning without usage details", async () => {
    seedTutorBase("en-US");
    mockState.tutorAutoStream = false;
    await initI18n("en-US");

    let activeSessionId = "";
    let activeStreamId = "";
    let activeAstMsgId = "";
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      const res = await baseImpl(cmd, args);
      if (cmd === "tutor_session_create") {
        activeSessionId = (res as { id: string }).id;
      }
      if (cmd === "tutor_send") {
        const ack = res as { streamId: string; assistantMessageId: string };
        activeStreamId = ack.streamId;
        activeAstMsgId = ack.assistantMessageId;
      }
      return res;
    });

    try {
      await renderApp("/playground");
      await screen.findByText("deepseek-chat");
      fireEvent.change(screen.getByPlaceholderText(/Ask something/i), {
        target: { value: "Differentiate x^2" },
      });
      fireEvent.click(screen.getByTestId("tutor-send-btn"));

      await waitFor(() => expect(activeStreamId).not.toBe(""));
      expect(await screen.findByTestId("tutor-stop-btn")).toBeInTheDocument();

      await act(async () => {
        emitMockTauriEvent("llm:delta", {
          streamId: activeStreamId,
          sessionId: activeSessionId,
          messageId: activeAstMsgId,
          delta: "Derivative is 2x.",
          reasoningDelta: "Step 1: apply power rule",
        });
      });

      expect(await screen.findByText("Derivative is 2x.")).toBeInTheDocument();
      expect(screen.getByText("Reasoning")).toBeInTheDocument();
      expect(screen.getByText("Step 1: apply power rule")).toBeInTheDocument();

      await act(async () => {
        emitMockTauriEvent("llm:done", {
          streamId: activeStreamId,
          sessionId: activeSessionId,
          messageId: activeAstMsgId,
          content: "Derivative is 2x.",
          citations: [],
          usage: { promptTokens: 42, completionTokens: 18 },
          cancelled: false,
        });
      });

      expect(await screen.findByTestId("tutor-send-btn")).toBeInTheDocument();
      expect(screen.queryByTestId("tutor-stop-btn")).not.toBeInTheDocument();
      expect(screen.queryByText(/completion tokens/i)).not.toBeInTheDocument();
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  it("T1-M4-02-5: Single-bracket [cite:...] normalizes to CitationLink and CitationList navigates to reader", async () => {
    const { mat, chunk } = seedTutorBase("en-US");
    mockState.tutorAutoStream = false;
    await initI18n("en-US");

    let activeSessionId = "";
    let activeStreamId = "";
    let activeAstMsgId = "";
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      const res = await baseImpl(cmd, args);
      if (cmd === "tutor_session_create") {
        activeSessionId = (res as { id: string }).id;
      }
      if (cmd === "tutor_send") {
        const ack = res as { streamId: string; assistantMessageId: string };
        activeStreamId = ack.streamId;
        activeAstMsgId = ack.assistantMessageId;
      }
      return res;
    });

    try {
      await renderApp("/playground");
      await screen.findByText("deepseek-chat");
      fireEvent.change(screen.getByPlaceholderText(/Ask something/i), {
        target: { value: "Explain Spectral Theorem" },
      });
      fireEvent.click(screen.getByTestId("tutor-send-btn"));
      await waitFor(() => expect(activeStreamId).not.toBe(""));

      await act(async () => {
        emitMockTauriEvent("llm:done", {
          streamId: activeStreamId,
          sessionId: activeSessionId,
          messageId: activeAstMsgId,
          content: `Symmetric matrices diagonalize [cite:${chunk.chunkId}|p.5].`,
          citations: [chunk],
          usage: { promptTokens: 15, completionTokens: 12 },
          cancelled: false,
        });
      });

      const citeList = await screen.findByTestId("tutor-citation-list");
      const listTrigger = within(citeList).getByTestId("citation-link-trigger");
      expect(listTrigger).toHaveAttribute("data-chunk-id", chunk.chunkId);
      fireEvent.click(listTrigger);

      await waitFor(() => expect(window.location.hash).toContain(`#/reader/${mat.id}?page=5&chunkId=${chunk.chunkId}`));
      expect(await screen.findByTestId("material-reader-page")).toBeInTheDocument();
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  it("T2-M4-02-3: In-flight tutor_send cancel race invokes tutor_cancel once ack resolves", async () => {
    seedTutorBase("en-US");
    await initI18n("en-US");

    let resolveSend!: (val: { streamId: string; userMessageId: string; assistantMessageId: string }) => void;
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "tutor_send") {
        return new Promise((resolve) => {
          resolveSend = resolve;
        });
      }
      return baseImpl(cmd, args);
    });

    try {
      await renderApp("/playground");
      await screen.findByText("deepseek-chat");
      fireEvent.change(screen.getByPlaceholderText(/Ask something/i), {
        target: { value: "Cancel while in flight" },
      });
      fireEvent.click(screen.getByTestId("tutor-send-btn"));

      const stopBtn = await screen.findByTestId("tutor-stop-btn");
      fireEvent.click(stopBtn);
      expect(await screen.findByTestId("tutor-send-btn")).toBeInTheDocument();

      await act(async () => {
        resolveSend({
          streamId: "stream-inflight-1",
          userMessageId: "u-inflight-1",
          assistantMessageId: "a-inflight-1",
        });
      });

      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith("tutor_cancel", { streamId: "stream-inflight-1" }),
      );
      expect(screen.getByText("Cancel while in flight")).toBeInTheDocument();
      fireEvent.change(screen.getByPlaceholderText(/Ask something/i), {
        target: { value: "Follow-up prompt" },
      });
      expect(screen.getByTestId("tutor-send-btn")).toBeEnabled();
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  it("T2-M4-02-4: llm:error surfaces localized error message and resets streaming state", async () => {
    seedTutorBase("en-US");
    mockState.tutorErrorCode = "rate_limited";
    await initI18n("en-US");

    await renderApp("/playground");
    await screen.findByText("deepseek-chat");
    fireEvent.change(screen.getByPlaceholderText(/Ask something/i), {
      target: { value: "Trigger rate limit" },
    });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    expect(
      await screen.findByText(/Rate limit exceeded; please retry shortly: Mocked tutor error: rate_limited/i),
    ).toBeInTheDocument();
    expect(screen.getByTestId("tutor-send-btn")).toBeInTheDocument();
  });

  it("T2-M4-02-5: Citations inside fenced code, inline code, and math remain unlinked", async () => {
    const { chunk, nowIso } = seedTutorBase("en-US");
    const sess: MockTutorSession = {
      id: "sess-guard",
      title: "Code & Math Guards",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: "prov-ds",
      modelId: "deepseek-chat",
      createdAt: nowIso,
      updatedAt: nowIso,
    };
    const msg: MockTutorMessage = {
      id: "msg-guard-1",
      sessionId: sess.id,
      role: "assistant",
      content: [
        "Inline code `[cite:chk-inline|p.1]` stays literal.",
        "",
        "Math $x + [cite:chk-math|p.2]$ stays literal.",
        "",
        `Prose cites [cite:${chunk.chunkId}|p.5].`,
      ].join("\n"),
      citations: [chunk],
      citationsJson: JSON.stringify([chunk]),
      contextSnippet: null,
      tokenIn: 8,
      tokenOut: 12,
      createdAt: nowIso,
    };
    mockState.tutorSessions = [sess];
    mockState.tutorMessages = { [sess.id]: [msg] };

    await initI18n("en-US");
    await renderApp(`/playground?sessionId=${sess.id}`);

    const astRow = await screen.findByTestId("tutor-turn-assistant");
    expect(within(astRow).getByText("[cite:chk-inline|p.1]")).toBeInTheDocument();
    const triggers = within(astRow).getAllByTestId("citation-link-trigger");
    expect(triggers.every((el) => el.getAttribute("data-chunk-id") === chunk.chunkId)).toBe(true);
    expect(astRow.querySelector('[data-chunk-id="chk-inline"]')).toBeNull();
    expect(astRow.querySelector('[data-chunk-id="chk-math"]')).toBeNull();
  });

  it("T1-M4-03-1: MaterialReaderPage selection excerpt launches TutorDrawer with page & snippet", async () => {
    const { mat } = seedTutorBase("en-US");
    await initI18n("en-US");

    const getSelectionSpy = vi.spyOn(window, "getSelection").mockImplementation(
      () => readerSelection("Orthogonal diagonalization proof"),
    );

    try {
      await renderApp(`/reader/${mat.id}?page=3`);
      const askBtn = await screen.findByTestId("reader-ask-tutor-btn");
      fireEvent.click(askBtn);

      const drawer = await screen.findByTestId("tutor-drawer");
      expect(within(drawer).getByText("p. 3")).toBeInTheDocument();
      const snippetBox = within(drawer).getByTestId("tutor-context-snippet");
      expect(snippetBox).toHaveTextContent("Orthogonal diagonalization proof");

      fireEvent.change(within(drawer).getByPlaceholderText(/Ask the AI assistant/i), {
        target: { value: "Explain this step" },
      });
      fireEvent.click(within(drawer).getByTestId("tutor-send-btn"));

      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith(
          "tutor_send",
          expect.objectContaining({
            input: expect.objectContaining({
              materialId: mat.id,
              contextSnippet: expect.stringContaining("Orthogonal diagonalization proof"),
            }),
          }),
        ),
      );
    } finally {
      getSelectionSpy.mockRestore();
    }
  });

  it("keeps the tutor badge, section and next question on the visible PDF page while scrolling", async () => {
    const { mat } = seedTutorBase();
    mockState.details[mat.id].sections.push({
      id: "sec-4", materialId: mat.id, parentId: "sec-m4-1", ord: 1, level: 2,
      title: "Eigenvectors", pageStart: 4, pageEnd: 4,
    });
    await initI18n("en-US");
    await renderApp(`/reader/${mat.id}?page=2`);
    await screen.findByTestId("pdf-canvas");
    const scroll = screen.getByTestId("pdf-scroll-container");
    Object.defineProperty(scroll, "clientHeight", { value: 900 });
    for (let page = 1; page <= 6; page++) {
      Object.defineProperty(screen.getByTestId(`pdf-page-${page}`), "offsetTop", { value: (page - 1) * 820 });
    }
    const selection = vi.spyOn(window, "getSelection").mockReturnValue(readerSelection("Excerpt from page two"));
    fireEvent.click(screen.getByTestId("reader-ask-tutor-btn"));
    selection.mockRestore();
    const drawer = within(await screen.findByTestId("tutor-drawer"));
    expect(drawer.getByText("p. 2")).toBeInTheDocument();
    expect(drawer.getByTestId("tutor-context-snippet")).toHaveTextContent("Excerpt from page two");
    const input = drawer.getByRole("textbox");
    fireEvent.change(input, { target: { value: "Explain this step" } });

    fireEvent.scroll(scroll, { target: { scrollTop: 2460 } });
    await waitFor(() => expect(screen.getByLabelText("Jump to page")).toHaveValue(4));
    expect(drawer.getByText("p. 4")).toBeInTheDocument();
    expect(drawer.getByText(/Eigenvectors/)).toBeInTheDocument();
    expect(drawer.queryByTestId("tutor-context-snippet")).toBeNull();
    expect(drawer.getByRole("textbox")).toHaveValue("Explain this step");
    fireEvent.click(drawer.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("tutor_send", expect.objectContaining({
      input: expect.objectContaining({ materialId: mat.id, contextSnippet: "p. 4 · Eigenvectors" }),
    })));
    await drawer.findByText("Mock response ready.");
    const sessionId = mockState.tutorSessions[0].id;
    fireEvent.click(screen.getByLabelText("Next page"));
    expect(drawer.getByText("p. 5")).toBeInTheDocument();
    expect(drawer.getByTestId("tutor-session-select")).toHaveValue(sessionId);
    expect(drawer.getByText("Mock response ready.")).toBeInTheDocument();
  });

  it("opens the topbar tutor on the current slide and summarizes the new page after reopening", async () => {
    const { mat } = seedTutorBase();
    const detail = mockState.details[mat.id];
    detail.material.kind = "pptx";
    detail.material.pageCount = 3;
    detail.slideImages = [1, 2, 3].map(page => ({ page, imagePath: `${page}.png`, notes: null }));
    await initI18n("en-US");
    await renderApp(`/reader/${mat.id}`);
    await screen.findByTestId("slide-main-image");
    const toggle = screen.getByTestId("topbar-tutor-toggle");
    fireEvent.click(toggle);
    const drawer = within(await screen.findByTestId("tutor-drawer"));
    expect(drawer.getByText("p. 1")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("slide-thumb-2"));
    expect(drawer.getByText("p. 2")).toBeInTheDocument();
    fireEvent.click(toggle);
    fireEvent.keyDown(window, { key: "ArrowRight" });
    expect(screen.queryByTestId("tutor-drawer")).toBeNull();
    fireEvent.click(toggle);
    const reopened = within(await screen.findByTestId("tutor-drawer"));
    expect(reopened.getByText("p. 3")).toBeInTheDocument();
    fireEvent.click(await reopened.findByRole("button", { name: /Summarize the key ideas on this page/ }));
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("tutor_send", expect.objectContaining({
      input: expect.objectContaining({ materialId: mat.id, targetPage: 3, contextSnippet: "p. 3 · Spectral Theorem" }),
    })));
  });

  it("T1-M4-03-2: Course, Plan, and Artifact ask-tutor buttons open scoped TutorDrawer", async () => {
    const { course, plan, artifact } = seedTutorBase("en-US");
    await initI18n("en-US");

    // Course
    await renderApp(`/courses/${course.id}`);
    fireEvent.click(await screen.findByTestId("course-ask-tutor-btn"));
    let drawer = await screen.findByTestId("tutor-drawer");
    expect(within(drawer).getByText("Course")).toBeInTheDocument();
    expect(within(drawer).getByText(course.title)).toBeInTheDocument();
    fireEvent.click(within(drawer).getByLabelText("Close"));
    await waitFor(() => expect(screen.queryByTestId("tutor-drawer")).not.toBeInTheDocument());

    // Plan
    cleanup();
    await renderApp(`/plans/${plan.id}`);
    fireEvent.click(await screen.findByTestId("plan-ask-tutor-btn"));
    drawer = await screen.findByTestId("tutor-drawer");
    expect(within(drawer).getByText("Study plan")).toBeInTheDocument();
    expect(within(drawer).getByText(plan.title)).toBeInTheDocument();
    fireEvent.click(within(drawer).getByLabelText("Close"));

    // Artifact
    cleanup();
    await renderApp(`/artifacts/${artifact.summary.id}`);
    fireEvent.click(await screen.findByTestId("artifact-ask-tutor-btn"));
    drawer = await screen.findByTestId("tutor-drawer");
    expect(
      within(drawer).getByRole("button", {
        name: "Walk me through the hardest points and pitfalls in this document",
      }),
    ).toBeInTheDocument();
  });

  it("T1-M4-03-3: Mistake Ask AI Tutor reuses existing mistake session and triggers quick prompt", async () => {
    const { course, mistake, nowIso } = seedTutorBase("en-US");
    const mistakeSess: MockTutorSession = {
      id: "sess-mistake-1",
      title: "Orthogonal Matrices Remediation",
      scopeType: "course",
      scopeId: course.id,
      materialId: null,
      kpId: mistake.kpId,
      mistakeId: mistake.id,
      artifactId: null,
      providerId: "prov-ds",
      modelId: "deepseek-chat",
      createdAt: nowIso,
      updatedAt: nowIso,
    };
    mockState.tutorSessions = [mistakeSess];
    mockState.tutorMessages = {
      [mistakeSess.id]: [
        {
          id: "m-hist-1",
          sessionId: mistakeSess.id,
          role: "assistant",
          content: "Previous mistake diagnosis",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 5,
          tokenOut: 5,
          createdAt: nowIso,
        },
      ],
    };

    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=mistakes`);
    fireEvent.click(await screen.findByTestId(`mistake-ask-tutor-${mistake.id}`));

    const drawer = await screen.findByTestId("tutor-drawer");
    expect(await within(drawer).findByText("Previous mistake diagnosis")).toBeInTheDocument();
    expect((within(drawer).getByTestId("tutor-session-select") as HTMLSelectElement).value).toBe(
      mistakeSess.id,
    );

    // Switch to new chat and click quick prompt
    fireEvent.click(within(drawer).getByTestId("tutor-new-session-btn"));
    const quickBtn = await within(drawer).findByRole("button", {
      name: "Explain why I missed this problem and how to solve similar ones",
    });
    fireEvent.click(quickBtn);
    expect(await within(drawer).findByText("Mock response ready.")).toBeInTheDocument();
  });

  it("T1-M4-03-4: TutorDrawer Open in Playground navigates to /playground?sessionId=... and closes drawer", async () => {
    const { course, nowIso } = seedTutorBase("en-US");
    const sess: MockTutorSession = {
      id: "sess-handoff-1",
      title: "Carry Over Session",
      scopeType: "course",
      scopeId: course.id,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: "prov-ds",
      modelId: "deepseek-chat",
      createdAt: nowIso,
      updatedAt: nowIso,
    };
    mockState.tutorSessions = [sess];
    mockState.tutorMessages = {
      [sess.id]: [
        {
          id: "h-1",
          sessionId: sess.id,
          role: "assistant",
          content: "Carried over tutor message",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 4,
          tokenOut: 6,
          createdAt: nowIso,
        },
      ],
    };

    await initI18n("en-US");
    await renderApp(`/courses/${course.id}`);
    fireEvent.click(await screen.findByTestId("course-ask-tutor-btn"));

    const drawer = await screen.findByTestId("tutor-drawer");
    expect(await within(drawer).findByText("Carried over tutor message")).toBeInTheDocument();

    fireEvent.click(within(drawer).getByTestId("tutor-open-playground-btn"));
    await waitFor(() => expect(screen.queryByTestId("tutor-drawer")).not.toBeInTheDocument());
    expect(window.location.hash).toContain(`#/playground?sessionId=${sess.id}`);
    expect(await screen.findByText("Carried over tutor message")).toBeInTheDocument();
  });

  it("T1-M4-03-5: TutorDrawer switches between matching sessions and starts new chat", async () => {
    const { course, nowIso } = seedTutorBase("en-US");
    mockState.tutorSessions = [
      {
        id: "sess-a",
        title: "Session Alpha",
        scopeType: "course",
        scopeId: course.id,
        materialId: null,
        kpId: null,
        mistakeId: null,
        artifactId: null,
        providerId: null,
        modelId: null,
        createdAt: nowIso,
        updatedAt: "2026-12-03T10:05:00.000Z",
      },
      {
        id: "sess-b",
        title: "Session Beta",
        scopeType: "course",
        scopeId: course.id,
        materialId: null,
        kpId: null,
        mistakeId: null,
        artifactId: null,
        providerId: null,
        modelId: null,
        createdAt: nowIso,
        updatedAt: "2026-12-03T10:01:00.000Z",
      },
    ];
    mockState.tutorMessages = {
      "sess-a": [
        {
          id: "a1",
          sessionId: "sess-a",
          role: "assistant",
          content: "Alpha Answer",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 1,
          tokenOut: 1,
          createdAt: nowIso,
        },
      ],
      "sess-b": [
        {
          id: "b1",
          sessionId: "sess-b",
          role: "assistant",
          content: "Beta Answer",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 1,
          tokenOut: 1,
          createdAt: nowIso,
        },
      ],
    };

    await initI18n("en-US");
    await renderApp(`/courses/${course.id}`);
    fireEvent.click(await screen.findByTestId("course-ask-tutor-btn"));

    const drawer = await screen.findByTestId("tutor-drawer");
    expect(await within(drawer).findByText("Alpha Answer")).toBeInTheDocument();

    const select = within(drawer).getByTestId("tutor-session-select") as HTMLSelectElement;
    fireEvent.change(select, { target: { value: "sess-b" } });
    expect(await within(drawer).findByText("Beta Answer")).toBeInTheDocument();

    fireEvent.click(within(drawer).getByTestId("tutor-new-session-btn"));
    expect(select.value).toBe("");
    fireEvent.change(within(drawer).getByPlaceholderText(/Ask the AI assistant/i), {
      target: { value: "Fresh drawer question" },
    });
    fireEvent.click(within(drawer).getByTestId("tutor-send-btn"));
    expect(await within(drawer).findByText("Mock response ready.")).toBeInTheDocument();
    expect(mockState.tutorSessions.length).toBe(3);
  });

  it("T2-M4-03-1: External scope change in TutorDrawer cancels and isolates active stream", async () => {
    const { course, mat } = seedTutorBase("en-US");
    mockState.tutorAutoStream = false;
    await initI18n("en-US");

    let activeStreamId = "";
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      const res = await baseImpl(cmd, args);
      if (cmd === "tutor_send") {
        activeStreamId = (res as { streamId: string }).streamId;
      }
      return res;
    });

    try {
      await renderApp(`/courses/${course.id}`);
      fireEvent.click(await screen.findByTestId("course-ask-tutor-btn"));
      const drawer = await screen.findByTestId("tutor-drawer");

      fireEvent.change(within(drawer).getByPlaceholderText(/Ask the AI assistant/i), {
        target: { value: "Stream on course" },
      });
      fireEvent.click(within(drawer).getByTestId("tutor-send-btn"));
      await waitFor(() => expect(activeStreamId).not.toBe(""));
      expect(await within(drawer).findByTestId("tutor-stop-btn")).toBeInTheDocument();

      await act(async () => {
        useTutorDrawerStore.getState().openTutor({
          scopeType: "material",
          scopeId: mat.id,
          materialId: mat.id,
          label: mat.title,
        });
      });

      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith("tutor_cancel", { streamId: activeStreamId }),
      );
      expect(within(drawer).queryByText("Stream on course")).not.toBeInTheDocument();
      expect(within(drawer).getByTestId("tutor-send-btn")).toBeInTheDocument();
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  it("T2-M4-03-2: Clearing selection excerpt in TutorDrawer omits snippet on resend", async () => {
    const { mat } = seedTutorBase("en-US");
    await initI18n("en-US");

    const getSelectionSpy = vi.spyOn(window, "getSelection").mockImplementation(
      () => readerSelection("Transient excerpt text"),
    );

    try {
      await renderApp(`/reader/${mat.id}?page=2`);
      fireEvent.click(await screen.findByTestId("reader-ask-tutor-btn"));
      const drawer = await screen.findByTestId("tutor-drawer");
      expect(within(drawer).getByTestId("tutor-context-snippet")).toBeInTheDocument();

      fireEvent.click(within(drawer).getByLabelText("Remove excerpt"));
      expect(within(drawer).queryByTestId("tutor-context-snippet")).not.toBeInTheDocument();

      fireEvent.change(within(drawer).getByPlaceholderText(/Ask the AI assistant/i), {
        target: { value: "Summarize page 2" },
      });
      fireEvent.click(within(drawer).getByTestId("tutor-send-btn"));

      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith(
          "tutor_send",
          expect.objectContaining({
            input: expect.objectContaining({
              content: "Summarize page 2",
              contextSnippet: expect.not.stringContaining("Transient excerpt text"),
            }),
          }),
        ),
      );
    } finally {
      getSelectionSpy.mockRestore();
    }
  });

  it("T2-M4-03-3: Hiding the drawer preserves the stream until the app unmounts", async () => {
    const { course } = seedTutorBase("en-US");
    mockState.tutorAutoStream = false;
    await initI18n("en-US");

    let activeStreamId = "";
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      const res = await baseImpl(cmd, args);
      if (cmd === "tutor_send") {
        activeStreamId = (res as { streamId: string }).streamId;
      }
      return res;
    });

    try {
      const view = await renderApp(`/courses/${course.id}`);
      fireEvent.click(await screen.findByTestId("course-ask-tutor-btn"));
      const drawer = await screen.findByTestId("tutor-drawer");

      fireEvent.change(within(drawer).getByPlaceholderText(/Ask the AI assistant/i), {
        target: { value: "In-flight close test" },
      });
      fireEvent.click(within(drawer).getByTestId("tutor-send-btn"));
      await waitFor(() => expect(activeStreamId).not.toBe(""));
      expect(await within(drawer).findByTestId("tutor-stop-btn")).toBeInTheDocument();

      fireEvent.click(within(drawer).getByLabelText("Close"));
      await waitFor(() => expect(screen.queryByTestId("tutor-drawer")).not.toBeInTheDocument());

      // Hiding the panel keeps the ongoing turn alive. Only leaving the app
      // (or cancelling explicitly) should terminate this stream.
      fireEvent.click(screen.getByTestId("topbar-tutor-toggle"));
      const reopened = within(await screen.findByTestId("tutor-drawer"));
      expect(await reopened.findByTestId("tutor-stop-btn")).toBeInTheDocument();
      expect(reopened.getByText("In-flight close test")).toBeInTheDocument();
      expect(mockInvoke).not.toHaveBeenCalledWith("tutor_cancel", { streamId: activeStreamId });

      view.unmount();
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith("tutor_cancel", { streamId: activeStreamId }),
      );
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  it("T2-M4-03-4: TutorDrawer auto-creates scoped session on first send when none match", async () => {
    const { course } = seedTutorBase("en-US");
    await initI18n("en-US");

    await renderApp(`/courses/${course.id}`);
    fireEvent.click(await screen.findByTestId("course-ask-tutor-btn"));
    const drawer = await screen.findByTestId("tutor-drawer");
    expect((within(drawer).getByTestId("tutor-session-select") as HTMLSelectElement).value).toBe("");

    fireEvent.change(within(drawer).getByPlaceholderText(/Ask the AI assistant/i), {
      target: { value: "What is an eigenbasis?" },
    });
    fireEvent.click(within(drawer).getByTestId("tutor-send-btn"));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "tutor_session_create",
        expect.objectContaining({
          input: expect.objectContaining({ scopeType: "course", scopeId: course.id }),
        }),
      ),
    );
    expect(await within(drawer).findByText("Mock response ready.")).toBeInTheDocument();
  });

  it("T2-M4-03-5: Bilingual zh-CN and en-US tutor UI labels and quick prompts render cleanly", async () => {
    const { course, mistake } = seedTutorBase("zh-CN");
    await initI18n("zh-CN");

    await renderApp(`/courses/${course.id}?tab=mistakes`);
    fireEvent.click(await screen.findByTestId(`mistake-ask-tutor-${mistake.id}`));
    let drawer = await screen.findByTestId("tutor-drawer");
    expect(within(drawer).getByText("AI 助手")).toBeInTheDocument();
    expect(within(drawer).getByRole("button", { name: "在完整页面打开" })).toBeInTheDocument();
    expect(
      within(drawer).getByRole("button", {
        name: "帮我分析这道错题为什么会做错，并给出同类题解题思路",
      }),
    ).toBeInTheDocument();

    cleanup();
    seedTutorBase("en-US");
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=mistakes`);
    fireEvent.click(await screen.findByTestId(`mistake-ask-tutor-${mistake.id}`));
    drawer = await screen.findByTestId("tutor-drawer");
    expect(within(drawer).getByText("AI Assistant")).toBeInTheDocument();
    expect(within(drawer).getByRole("button", { name: "Open in full page" })).toBeInTheDocument();
    expect(
      within(drawer).getByRole("button", {
        name: "Explain why I missed this problem and how to solve similar ones",
      }),
    ).toBeInTheDocument();
  });

  it("T3-M4-03: Bilingual zh-CN <-> en-US and dark theme persist across PlaygroundPage and TutorDrawer", async () => {
    const { course, nowIso } = seedTutorBase("zh-CN");
    mockState.tutorSessions = [
      {
        id: "sess-t3-m4",
        title: "Bilingual Theme Session",
        scopeType: "course",
        scopeId: course.id,
        materialId: null,
        kpId: null,
        mistakeId: null,
        artifactId: null,
        providerId: "prov-ds",
        modelId: "deepseek-chat",
        createdAt: nowIso,
        updatedAt: nowIso,
      },
    ];
    mockState.tutorMessages = { "sess-t3-m4": [] };

    await initI18n("zh-CN");
    await renderApp("/playground");

    expect(
      await screen.findByRole("searchbox", { name: "搜索对话" }),
    ).toBeInTheDocument();

    // Switch language zh-CN -> en-US and theme light -> dark
    const langBtn = screen.getByTitle("切换语言");
    await waitFor(() => expect(langBtn).toBeEnabled());
    fireEvent.click(langBtn);
    expect(
      await screen.findByRole("searchbox", { name: "Search chats" }),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByTitle("Toggle theme"));
    await waitFor(() => expect(document.documentElement.classList.contains("dark")).toBe(true));
    expect(mockState.settings.uiLang).toBe("en-US");
    expect(mockState.settings.theme).toBe("dark");

    // Scope switch & ConfirmModal delete in dark en-US mode
    fireEvent.change(screen.getByTestId("playground-scope-type"), { target: { value: "course" } });
    expect(await screen.findByTestId("playground-scope-target")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("playground-delete-session-sess-t3-m4"));
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.queryByTestId("playground-session-item-sess-t3-m4")).not.toBeInTheDocument(),
    );
    expect(document.documentElement.classList.contains("dark")).toBe(true);

    // Navigate to course and open TutorDrawer — en-US + dark persist
    const sidebar = await screen.findByTestId("app-sidebar");
    fireEvent.pointerEnter(sidebar, { pointerType: "mouse" });
    await screen.findByTestId("nav-learning-sublinks");
    fireEvent.click(screen.getByRole("link", { name: "Courses" }));
    fireEvent.click(await screen.findByText(course.title));
    fireEvent.click(await screen.findByTestId("course-ask-tutor-btn"));
    const drawer = await screen.findByTestId("tutor-drawer");
    expect(within(drawer).getByText("AI Assistant")).toBeInTheDocument();
    expect(document.documentElement.classList.contains("dark")).toBe(true);
  });

  it("T1-M4-03-6: InteractiveStudioModal creates interactive artifact, SandboxFrame enforces isolation, and ArtifactDetailPage repairs & exports HTML", async () => {
    const { course } = seedTutorBase("en-US");
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=artifacts`);

    fireEvent.click(await screen.findByTestId("artifacts-create-interactive-btn"));
    expect(await screen.findByTestId("interactive-studio-modal")).toBeInTheDocument();

    fireEvent.change(screen.getByTestId("interactive-title-input"), {
      target: { value: "E2E Matrix Cards" },
    });
    fireEvent.change(screen.getByTestId("interactive-prompt-input"), {
      target: { value: "Generate 3 cards" },
    });
    fireEvent.click(screen.getByTestId("interactive-generate-btn"));

    const iframe = (await screen.findByTestId("sandbox-frame")) as HTMLIFrameElement;
    expect(iframe.getAttribute("sandbox")).toBe("allow-scripts");
    expect(iframe.getAttribute("sandbox")).not.toContain("allow-same-origin");
    expect(iframe.hasAttribute("srcdoc")).toBe(false);

    const frameWin = {} as Window;
    Object.defineProperty(iframe, "contentWindow", { value: frameWin, configurable: true });
    fireEvent(
      window,
      new MessageEvent("message", {
        source: frameWin,
        origin: "null",
        data: {
          source: "knowstar-sandbox",
          type: "runtime-error",
          artifactId: mockState.artifacts.at(-1)!.summary.id,
          message: "Mock runtime error",
        },
      }),
    );
    expect(await screen.findByTestId("interactive-repair-banner")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("interactive-repair-btn"));
    expect(await screen.findByTestId("interactive-repair-summary")).toHaveTextContent("1 / 2");

    fireEvent.click(screen.getByTestId("artifact-save-template-btn"));
    await screen.findByTestId("save-template-modal");
    fireEvent.click(screen.getByTestId("save-template-submit"));
    expect(await screen.findByTestId("artifact-template-saved-banner")).toBeInTheDocument();

    mockDialogSave.mockResolvedValueOnce("C:\\exports\\interactive-cards.html");
    fireEvent.click(screen.getByTestId("artifact-export-btn"));
    expect(await screen.findByTestId("export-format-html")).toBeInTheDocument();
    expect(screen.queryByTestId("export-format-markdown")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "export_artifact",
        expect.objectContaining({
          req: expect.objectContaining({
            format: "html",
            outputPath: "C:\\exports\\interactive-cards.html",
          }),
        }),
      ),
    );
  });

  it("T1-M4-03-7: TutorChatPane saves conversation to note preserving citations", async () => {
    const { mat, chunk, nowIso } = seedTutorBase("en-US");
    mockState.tutorSessions = [
      {
        id: "sess-note-e2e",
        title: "Spectral Note Chat",
        scopeType: "material",
        scopeId: mat.id,
        materialId: mat.id,
        kpId: null,
        mistakeId: null,
        artifactId: null,
        providerId: "prov-ds",
        modelId: "deepseek-chat",
        createdAt: nowIso,
        updatedAt: nowIso,
      },
    ];
    mockState.tutorMessages = {
      "sess-note-e2e": [
        {
          id: "msg-u1",
          sessionId: "sess-note-e2e",
          role: "user",
          content: "Summarize spectral theorem",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 0,
          tokenOut: 0,
          createdAt: nowIso,
        },
        {
          id: "msg-a1",
          sessionId: "sess-note-e2e",
          role: "assistant",
          content: `Key fact [[cite:${chunk.chunkId}|p.5]].`,
          citations: [chunk],
          citationsJson: JSON.stringify([chunk]),
          contextSnippet: null,
          tokenIn: 5,
          tokenOut: 10,
          createdAt: nowIso,
        },
      ],
    };

    await initI18n("en-US");
    await renderApp("/playground?sessionId=sess-note-e2e");

    fireEvent.click(await screen.findByTestId("tutor-save-to-note-btn"));
    const openBtn = await screen.findByTestId("tutor-open-saved-note-btn");
    fireEvent.click(openBtn);
    const detailPage = await screen.findByTestId("artifact-detail-page");
    expect(within(detailPage).getByText(/Key fact/)).toBeInTheDocument();
    const citeTrigger = within(detailPage).getByTestId("citation-link-trigger");
    expect(citeTrigger).toHaveAttribute("data-chunk-id", chunk.chunkId);
    expect(mockInvoke).toHaveBeenCalledWith(
      "tutor_save_to_note",
      expect.objectContaining({ input: expect.objectContaining({ sessionId: "sess-note-e2e" }) }),
    );
  });
});
