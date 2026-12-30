import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, RouterProvider } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { DocRenderer } from "@/components/DocRenderer";
import { normalizeKnowStarMarkdown } from "@/components/docPlugins";
import { initI18n } from "@/i18n";
import {
  emitMockTauriEvent,
  mockInvoke,
  mockScrollIntoView,
  mockState,
  resetMockState,
  type MockCourse,
  type MockDailyTask,
  type MockKnowledgePointView,
  type MockMaterial,
  type MockMistake,
  type MockQuestion,
  type MockResolvedChunk,
  type MockReviewCard,
  type MockStudyPlan,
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

function seedR2Course(courseId = "c-r2", uiLang: "zh-CN" | "en-US" = "en-US") {
  const now = Date.now();
  const course: MockCourse = {
    id: courseId,
    title: "R2 Optimization Course",
    description: "Course for R2 UI/UX & formula tests",
    isImplicit: false,
    materialCount: 1,
    createdAt: now,
    updatedAt: now,
  };
  const mat: MockMaterial = {
    id: "mat-r2-1",
    courseId,
    kind: "md",
    title: "R2 Calculus Notes.md",
    filePath: "C:\\fixtures\\r2_notes.md",
    sha256: "a".repeat(64),
    pageCount: 2,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: now,
    updatedAt: now,
  };
  const kps: MockKnowledgePointView[] = [
    {
      id: "kp-weak",
      courseId,
      materialId: mat.id,
      sectionId: "sec-1",
      title: "Epsilon-Delta Limits",
      summary: "Formal limit definition",
      difficulty: 4,
      importance: 5,
      tags: ["calculus"],
      chunkIds: ["chk-1"],
      prereqIds: [],
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "kp-learning",
      courseId,
      materialId: mat.id,
      sectionId: "sec-1",
      title: "Chain Rule",
      summary: "Derivative of composite functions",
      difficulty: 3,
      importance: 5,
      tags: ["calculus"],
      chunkIds: ["chk-2"],
      prereqIds: ["kp-weak"],
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "kp-mastered",
      courseId,
      materialId: mat.id,
      sectionId: "sec-1",
      title: "Power Rule",
      summary: "Derivative of x^n",
      difficulty: 1,
      importance: 4,
      tags: ["calculus"],
      chunkIds: ["chk-3"],
      prereqIds: [],
      createdAt: now,
      updatedAt: now,
    },
  ];
  const tfQuestion: MockQuestion = {
    id: "q-r2-tf",
    courseId,
    materialId: mat.id,
    sectionId: "sec-1",
    kpId: "kp-weak",
    kpIds: ["kp-weak"],
    source: "ai",
    kind: "tf",
    difficulty: "basic",
    stem: "Every differentiable function is continuous.",
    options: [],
    answerKey: "True",
    rubric: null,
    explanation: "Differentiability implies continuity.",
    tags: ["calculus"],
    sourceTaskId: null,
    createdAt: now,
    updatedAt: now,
  };
  const mistake: MockMistake = {
    id: "m-r2-1",
    courseId,
    questionId: tfQuestion.id,
    attemptId: null,
    kpId: "kp-weak",
    kpTitle: "Epsilon-Delta Limits",
    status: "open",
    errorType: "concept_missing",
    errorReason: "forgot_continuity",
    diagnosis: "Review theorem assumptions.",
    sourceImagePath: null,
    stem: tfQuestion.stem,
    notes: null,
    variantQuestionIds: [],
    variantCount: 0,
    createdAt: now,
    updatedAt: now,
  };
  const reviewCard: MockReviewCard = {
    id: "rc-r2-1",
    courseId,
    flashcardId: "fc-r2-1",
    kpId: "kp-weak",
    kpTitle: "Epsilon-Delta Limits",
    front: "State the derivative of $\\sin(x)$.",
    back: "$\\cos(x)$",
    tags: ["calculus"],
    state: "new",
    reps: 0,
    lapses: 0,
    stability: 2.5,
    difficulty: 5.0,
    dueAt: now - 60_000,
    lastReviewAt: null,
    nextIntervalsDays: { 1: 0.2, 2: 0.5, 3: 1, 4: 4 },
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
        kind: "openai_compat",
        baseUrl: "https://api.deepseek.com",
        apiKeySet: true,
        models: [
          { id: "deepseek-chat", caps: { vision: false, json: true, tools: true, reasoning: false } },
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
            id: "sec-1",
            materialId: mat.id,
            parentId: null,
            ord: 0,
            level: 1,
            title: "Formula Section",
            pageStart: 1,
            pageEnd: 2,
          },
        ],
        textContent: "## Formula Section\n\nEnergy mass equivalence \\(E = mc^2\\).",
        slideImages: [],
      },
    },
    knowledgePoints: kps,
    questions: [tfQuestion],
    mistakes: [mistake],
    reviewCards: [reviewCard],
    knowledgeGraph: {
      [courseId]: {
        nodes: [
          {
            id: "kp-weak",
            title: "Epsilon-Delta Limits",
            summary: "Formal limit definition",
            difficulty: 4,
            importance: 5,
            masteryScore: 0.2,
            tier: "weak",
            attemptCount: 2,
            accuracy: 0.2,
            openMistakeCount: 1,
            dueCardCount: 1,
            chunkIds: ["chk-1"],
          },
          {
            id: "kp-learning",
            title: "Chain Rule",
            summary: "Composite derivative",
            difficulty: 3,
            importance: 5,
            masteryScore: 0.6,
            tier: "learning",
            attemptCount: 2,
            accuracy: 0.6,
            openMistakeCount: 0,
            dueCardCount: 0,
            chunkIds: ["chk-2"],
          },
          {
            id: "kp-mastered",
            title: "Power Rule",
            summary: "Power derivative",
            difficulty: 1,
            importance: 4,
            masteryScore: 0.9,
            tier: "mastered",
            attemptCount: 4,
            accuracy: 0.9,
            openMistakeCount: 0,
            dueCardCount: 0,
            chunkIds: ["chk-3"],
          },
        ],
        edges: [{ fromId: "kp-weak", toId: "kp-learning", strength: 1 }],
      },
    },
  });

  return { course, mat, kps, tfQuestion, mistake, reviewCard };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  document.documentElement.classList.remove("dark");
});

describe("R2 Frontend Polish & UX E2E Suite", () => {
  it("T1-R2-08-2 TextReader normalizes LaTeX and survives invalid KaTeX", async () => {
    const { mat } = seedR2Course("c-r2", "zh-CN");
    mockState.details[mat.id].textContent = [
      "## Formula Section",
      "",
      "Inline math \\(E = mc^2\\) should compile.",
      "",
      "\\[",
      "\\int_0^1 x^2 dx = \\frac{1}{3}",
      "\\]",
      "",
      "Broken macro $\\invalidkatexmacroshouldnotcrash$ stays safe.",
    ].join("\n");

    await initI18n("zh-CN");
    await renderApp(`/reader/${mat.id}`);

    const reader = await screen.findByTestId("text-reader");
    expect(reader).toBeInTheDocument();

    await waitFor(() => {
      const katexEls = reader.querySelectorAll(".katex");
      expect(katexEls.length).toBeGreaterThanOrEqual(2);
    });
    expect(reader.textContent).not.toContain("\\(E = mc^2\\)");
  });

  it("T1-R2-08-3 docPlugins rescues list-indented display math and bare citation math", () => {
    const input = [
      "- Step 1:",
      "  \\[",
      "  a^2 + b^2 = c^2",
      "  \\]",
      "",
      "See theorem $[[cite:chk-r2-1|p.3]]$ and $\\left[[cite:chk-r2-2|p.5]\\right]$.",
    ].join("\n");

    const normalized = normalizeKnowStarMarkdown(input);
    expect(normalized).not.toContain("\\[");
    expect(normalized).not.toContain("\\]");
    expect(normalized).toContain("$$");
    expect(normalized).toContain("[[cite:chk-r2-1|p.3]]");
    expect(normalized).toContain("[[cite:chk-r2-2|p.5]]");
    expect(normalized).not.toContain("$[[cite:chk-r2-1|p.3]]$");

    const citations: Record<string, MockResolvedChunk> = {
      "chk-r2-1": {
        chunkId: "chk-r2-1",
        materialId: "mat-r2-1",
        materialTitle: "R2 Calculus Notes.md",
        sectionId: "sec-1",
        sectionTitle: "Formula Section",
        pageStart: 3,
        pageEnd: 3,
        snippet: "Pythagorean theorem",
      },
      "chk-r2-2": {
        chunkId: "chk-r2-2",
        materialId: "mat-r2-1",
        materialTitle: "R2 Calculus Notes.md",
        sectionId: "sec-1",
        sectionTitle: "Formula Section",
        pageStart: 5,
        pageEnd: 5,
        snippet: "Corollary",
      },
    };

    const qc = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <DocRenderer content={input} citations={citations} autoResolveCitations={false} />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const docEl = screen.getByTestId("doc-renderer");
    expect(docEl.querySelectorAll(".katex").length).toBeGreaterThanOrEqual(1);
    const triggers = screen.getAllByTestId("citation-link-trigger");
    expect(triggers.length).toBeGreaterThanOrEqual(2);
    expect(docEl.textContent).toContain("p.3");
    expect(docEl.textContent).toContain("p.5");
  });

  it("T1-R2-09-2 MistakesPanel export modal never renders raw export.outputPath key", async () => {
    const { course } = seedR2Course("c-r2", "en-US");
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=mistakes`);

    const openBtn = await screen.findByTestId("mistakes-export-btn");
    await waitFor(() => expect(openBtn).toBeEnabled());
    fireEvent.click(openBtn);

    const modal = await screen.findByTestId("mistake-export-modal");
    expect(modal).toBeInTheDocument();
    expect(within(modal).queryByText("export.outputPath")).toBeNull();
    expect(within(modal).getByText("Output path")).toBeInTheDocument();

    // Also switch to zh-CN and verify localized label and zero raw key
    await act(async () => {
      await initI18n("zh-CN");
    });
    expect(within(modal).queryByText("export.outputPath")).toBeNull();
    expect(within(modal).getByText("保存路径")).toBeInTheDocument();
  });

  it("T1-R2-09-3 QuizRunner ReviewPanel AboutSettings GenerationPanel bilingual copy", async () => {
    const { course, tfQuestion } = seedR2Course("c-r2", "zh-CN");
    await initI18n("zh-CN");

    // 1. QuizRunner TF options in zh-CN should not fall back to hardcoded English True/False
    await renderApp(`/courses/${course.id}?tab=practice`);
    fireEvent.click(await screen.findByTestId(`question-solve-${tfQuestion.id}`));
    const runner = await screen.findByTestId("practice-quiz-runner");
    await within(runner).findByText(tfQuestion.stem);
    expect(within(runner).queryByText("True")).toBeNull();
    expect(within(runner).queryByText("False")).toBeNull();
    expect(within(runner).getByText("正确")).toBeInTheDocument();
    expect(within(runner).getByText("错误")).toBeInTheDocument();

    cleanup();

    // 2. ReviewPanel FSRS interval labels in zh-CN should be localized (not hardcoded <1d / 3d / 4d)
    await renderApp(`/courses/${course.id}?tab=review`);
    fireEvent.click(await screen.findByTestId("review-show-answer-btn"));
    const rateAgain = await screen.findByTestId("review-rate-1");
    expect(within(rateAgain).queryByText("<1d")).toBeNull();
    expect(rateAgain.textContent).not.toMatch(/<1d|\b\d+d\b/);
    expect(rateAgain.textContent).toMatch(/(天|小时|分钟)/);
    const rateEasy = await screen.findByTestId("review-rate-4");
    expect(within(rateEasy).queryByText("4d")).toBeNull();
    expect(rateEasy.textContent).toMatch(/(天|小时|分钟)/);

    cleanup();

    // 3. AboutSettings license copy in zh-CN should be localized
    await renderApp("/settings?tab=about");
    expect(await screen.findByText("开源许可：AGPL-3.0")).toBeInTheDocument();
    expect(screen.queryByText("© KnowStar contributors")).toBeNull();

    cleanup();

    // 4. GenerationPanel outLang selector label should match QuestionGeneratorCard ("中文 (zh-CN)")
    await renderApp(`/courses/${course.id}?tab=generate`);
    const outLangSelect = (await screen.findByLabelText(/输出语言|Output language/i)) as HTMLSelectElement;
    const zhOption = Array.from(outLangSelect.options).find((o) => o.value === "zh-CN");
    expect(zhOption?.text).toBe("中文 (zh-CN)");
  });

  it("T1-R2-10-1 KnowledgeGraphView dark-mode SVG palette and cross-course plan support", async () => {
    const { course, mat } = seedR2Course("c-r2", "en-US");
    const secondCourse: MockCourse = {
      id: "c-r2-2",
      title: "Second Course",
      description: "Second course for cross-course plan",
      isImplicit: false,
      materialCount: 1,
      createdAt: Date.now(),
      updatedAt: Date.now(),
    };
    const mat2: MockMaterial = {
      ...mat,
      id: "mat-r2-2",
      courseId: secondCourse.id,
      title: "Linear Algebra.md",
    };
    const crossPlan: MockStudyPlan = {
      id: "plan-cross-r2",
      courseId: null,
      title: "Cross-Course Final Prep",
      goal: "Master calculus and linear algebra",
      deadline: null,
      materialIds: [mat.id, mat2.id],
      createdAt: Date.now(),
      updatedAt: Date.now(),
    };
    mockState.courses.push(secondCourse);
    mockState.materials.push(mat2);
    mockState.plans.push(crossPlan);

    mockState.settings.theme = "dark";
    await initI18n("en-US");
    document.documentElement.classList.add("dark");

    // Part A: Dark-mode SVG palette
    await renderApp(`/courses/${course.id}?tab=review`);
    fireEvent.click(await screen.findByTestId("review-subtab-graph"));
    const weakNode = await screen.findByTestId("kg-node-kp-weak");
    const rect = weakNode.querySelector("rect");
    const texts = Array.from(weakNode.querySelectorAll("text"));
    expect(rect).not.toBeNull();
    expect(rect?.getAttribute("fill")).not.toBe("#fef2f2");
    expect(rect?.getAttribute("fill")).not.toBe("#fffbeb");
    expect(rect?.getAttribute("fill")).not.toBe("#ecfdf5");
    expect(texts.length).toBeGreaterThanOrEqual(1);
    for (const txt of texts) {
      expect(txt.getAttribute("fill")).not.toBe("#0f172a");
      expect(txt.getAttribute("fill")).not.toBe("#475569");
    }

    cleanup();

    // Part B: Cross-course Study Plan support (courseId = null, planId = "plan-cross-r2")
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "knowledge_graph_get" && args?.planId === crossPlan.id) {
        return {
          courseId: null,
          planId: crossPlan.id,
          nodes: mockState.knowledgeGraph[course.id].nodes,
          edges: mockState.knowledgeGraph[course.id].edges,
        };
      }
      return baseImpl(cmd, args);
    });

    try {
      await renderApp(`/plans/${crossPlan.id}?tab=review`);
      fireEvent.click(await screen.findByTestId("review-subtab-graph"));
      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith(
          "knowledge_graph_get",
          expect.objectContaining({ planId: crossPlan.id }),
        ),
      );
      expect(await screen.findByTestId("kg-node-kp-weak")).toBeInTheDocument();
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  it("T1-R2-10-2 PlaygroundPage right-aligns questions, auto-scrolls and cancels streams on New chat", async () => {
    seedR2Course("c-r2", "en-US");
    await initI18n("en-US");

    let activeSessionId = "";
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "tutor_session_create") {
        const created = (await baseImpl(cmd, args)) as { id: string };
        activeSessionId = created.id;
        return created;
      }
      if (cmd === "tutor_send") {
        const input = (args as { input?: { sessionId?: string } } | undefined)?.input;
        activeSessionId = input?.sessionId ?? activeSessionId;
        return {
          streamId: "stream-r2-active",
          userMessageId: "u-r2-1",
          assistantMessageId: "a-r2-1",
        };
      }
      if (cmd === "tutor_cancel") {
        return undefined;
      }
      return baseImpl(cmd, args);
    });

    try {
      await renderApp("/playground");
      await screen.findByText("deepseek-chat");
      const textarea = await screen.findByPlaceholderText(/Ask something/i);
      fireEvent.change(textarea, { target: { value: "Line 1\nLine 2\nLine 3" } });
      await waitFor(() => expect(screen.getByTestId("tutor-send-btn")).not.toBeDisabled());
      fireEvent.click(screen.getByTestId("tutor-send-btn"));

      const turnRow = await screen.findByTestId("tutor-turn-user");
      expect(turnRow.firstElementChild).toHaveClass("ml-auto", "w-fit");
      expect(await screen.findByTestId("tutor-stop-btn")).toBeInTheDocument();

      const viewport = turnRow.closest<HTMLElement>("[data-quick-note-tutor-messages]")!;
      Object.defineProperties(viewport, {
        scrollHeight: { value: 950 },
        clientHeight: { value: 300 },
      });
      mockScrollIntoView.mockClear();
      await act(async () => {
        emitMockTauriEvent("llm:delta", {
          streamId: "stream-r2-active",
          sessionId: activeSessionId,
          messageId: "a-r2-1",
          delta: "Partial streaming text",
          reasoningDelta: null,
        });
      });
      expect(await screen.findByText("Partial streaming text")).toBeInTheDocument();
      await waitFor(() => expect(viewport.scrollTop).toBe(650));
      expect(mockScrollIntoView).not.toHaveBeenCalled();

      expect(screen.getByTestId("tutor-stop-btn")).toBeInTheDocument();

      const newSessionBtn = screen.getByTestId("playground-new-session-btn");
      fireEvent.click(newSessionBtn);

      await waitFor(() =>
        expect(mockInvoke).toHaveBeenCalledWith("tutor_cancel", { streamId: "stream-r2-active" }),
      );
      expect(screen.queryByText(/Line 1/)).toBeNull();
      expect(screen.queryByText("Partial streaming text")).toBeNull();
      expect(screen.getByTestId("tutor-send-btn")).toBeInTheDocument();
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  it("T2-R2-10-1 ConfirmModal replaces window.confirm across deletes and handles cancel", async () => {
    const { course, tfQuestion } = seedR2Course("c-r2", "en-US");
    await initI18n("en-US");
    const confirmSpy = vi.spyOn(window, "confirm");

    await renderApp(`/courses/${course.id}?tab=practice`);
    const card = await screen.findByTestId(`question-card-${tfQuestion.id}`);
    const deleteBtn = within(card).getByRole("button", { name: "Delete" });

    // 1. Open ConfirmModal -> Cancel aborts delete and never calls window.confirm
    fireEvent.click(deleteBtn);
    expect(confirmSpy).not.toHaveBeenCalled();
    const cancelDialog = await screen.findByRole("dialog");
    fireEvent.click(within(cancelDialog).getByRole("button", { name: /Cancel/i }));

    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(mockInvoke).not.toHaveBeenCalledWith("question_delete", expect.anything());
    expect(screen.getByTestId(`question-card-${tfQuestion.id}`)).toBeInTheDocument();

    // 2. Open ConfirmModal -> Confirm executes delete without calling window.confirm
    fireEvent.click(deleteBtn);
    expect(confirmSpy).not.toHaveBeenCalled();
    const confirmDialog = await screen.findByRole("dialog");
    fireEvent.click(within(confirmDialog).getByRole("button", { name: /Delete|Confirm/i }));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("question_delete", { questionId: tfQuestion.id }),
    );
    expect(confirmSpy).not.toHaveBeenCalled();
  });

  it("T2-R2-10-2 QuestionBank and HomePage show mutation error banners and SingleFilePage persists URL state", async () => {
    const { course, tfQuestion, mat } = seedR2Course("c-r2", "en-US");
    const implicitMat1: MockMaterial = {
      ...mat,
      id: "mat-sf-1",
      courseId: "c-implicit",
      title: "Implicit One.md",
    };
    const implicitMat2: MockMaterial = {
      ...mat,
      id: "mat-sf-2",
      courseId: "c-implicit",
      title: "Implicit Two.md",
    };
    const implicitCourse: MockCourse = {
      id: "c-implicit",
      title: "Single Files",
      description: null,
      isImplicit: true,
      materialCount: 2,
      createdAt: Date.now(),
      updatedAt: Date.now(),
    };
    const todayTask: MockDailyTask = {
      id: "dt-r2-1",
      planId: "plan-r2",
      planTitle: "R2 Plan",
      kpId: "kp-weak",
      kpTitle: "Epsilon-Delta Limits",
      scheduledDate: "2026-12-03",
      stage: "learn",
      title: "Learn Limits",
      estimatedMinutes: 25,
      completed: false,
      completedAt: null,
      sortOrder: 0,
    };

    mockState.courses.push(implicitCourse);
    mockState.materials.push(implicitMat1, implicitMat2);
    mockState.details[implicitMat1.id] = {
      material: implicitMat1,
      sections: [],
      textContent: "# One",
      slideImages: [],
    };
    mockState.details[implicitMat2.id] = {
      material: implicitMat2,
      sections: [],
      textContent: "# Two",
      slideImages: [],
    };
    mockState.todayTasks = [todayTask];

    await initI18n("en-US");

    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "question_delete") {
        throw { code: "db", message: "simulated question delete failure" };
      }
      if (cmd === "plan_daily_task_update_status") {
        throw { code: "db", message: "simulated daily task failure" };
      }
      return baseImpl(cmd, args);
    });

    try {
      // 1. QuestionBank mutation error banner
      await renderApp(`/courses/${course.id}?tab=practice`);
      const card = await screen.findByTestId(`question-card-${tfQuestion.id}`);
      fireEvent.click(within(card).getByRole("button", { name: "Delete" }));
      const dialog = screen.queryByRole("dialog");
      if (dialog) {
        fireEvent.click(within(dialog).getByRole("button", { name: /Delete|Confirm/i }));
      }
      expect(await screen.findByRole("alert")).toHaveTextContent(/Database error|simulated question delete failure/i);

      cleanup();

      // 2. HomePage toggleTaskMutation error banner
      await renderApp("/");
      const taskRow = await screen.findByTestId(`today-task-${todayTask.id}`);
      const checkbox = within(taskRow).getByRole("checkbox");
      fireEvent.click(checkbox);
      expect(await screen.findByRole("alert")).toHaveTextContent(/Database error|simulated daily task failure/i);

      cleanup();

      // 3. SingleFilePage persists materialId in URL searchParams
      await renderApp("/files");
      await screen.findByText("Implicit Two.md");
      const card2 = screen.getByTestId(`standalone-file-${implicitMat2.id}`);
      fireEvent.click(screen.getByTestId(`standalone-manage-${implicitMat2.id}`));
      fireEvent.click(within(card2).getByRole("button", { name: /AI Generate|Generate/i }));
      await waitFor(() => {
        expect(window.location.hash).toContain(`materialId=${implicitMat2.id}`);
      });

      cleanup();
      await renderApp(`/files?tab=generate&materialId=${implicitMat2.id}`);
      const select = (await screen.findByDisplayValue("Implicit Two.md")) as HTMLSelectElement;
      expect(select.value).toBe(implicitMat2.id);
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });
});
