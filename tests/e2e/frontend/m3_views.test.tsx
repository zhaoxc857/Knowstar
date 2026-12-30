import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { RouterProvider } from "react-router";
import { describe, expect, it, onTestFinished } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import type { GuideCardState, ReviewAttemptEventReq } from "@/lib/reviewIpc";
import {
  mockDialogOpen,
  mockDialogSave,
  mockInvoke,
  mockState,
  resetMockState,
  type MockArtifactDetail,
  type MockAttempt,
  type MockCourse,
  type MockDailyTask,
  type MockKnowledgePointView,
  type MockMaterial,
  type MockMistake,
  type MockQuestion,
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

function seedM3Course(courseId = "c-m3") {
  const now = Date.now();
  const course: MockCourse = {
    id: courseId,
    title: "Linear Algebra & Calculus",
    description: "M3 5-stage learning flow course",
    isImplicit: false,
    materialCount: 1,
    createdAt: now,
    updatedAt: now,
  };
  const kps: MockKnowledgePointView[] = [
    {
      id: "kp-1",
      courseId,
      materialId: "mat-1",
      sectionId: "sec-1",
      title: "Limits and Continuity",
      summary: "Epsilon-delta definition and continuity on closed intervals",
      difficulty: 3,
      importance: 5,
      tags: ["calculus"],
      chunkIds: ["chunk-1"],
      prereqIds: [],
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "kp-2",
      courseId,
      materialId: "mat-1",
      sectionId: "sec-1",
      title: "Eigenvalues and Eigenvectors",
      summary: "Characteristic polynomial det(A - lambda I) = 0",
      difficulty: 4,
      importance: 5,
      tags: ["linear-algebra"],
      chunkIds: ["chunk-2"],
      prereqIds: ["kp-1"],
      createdAt: now,
      updatedAt: now,
    },
  ];
  const questions: MockQuestion[] = [
    {
      id: "q-mcq-1",
      courseId,
      materialId: "mat-1",
      sectionId: "sec-1",
      kpId: "kp-1",
      kpIds: ["kp-1"],
      source: "diagnostic",
      kind: "mcq",
      difficulty: "basic",
      stem: "What is the derivative of sin(2x)?",
      options: ["2cos(2x)", "cos(2x)", "-2cos(2x)", "2sin(2x)"],
      answerKey: "2cos(2x)",
      rubric: null,
      explanation: "Apply the chain rule.",
      tags: ["calculus"],
      sourceTaskId: null,
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "q-subj-1",
      courseId,
      materialId: "mat-1",
      sectionId: "sec-1",
      kpId: "kp-2",
      kpIds: ["kp-2"],
      source: "ai",
      kind: "short_answer",
      difficulty: "challenge",
      stem: "Explain why symmetric real matrices have orthogonal eigenvectors for distinct eigenvalues.",
      options: [],
      answerKey: "(lambda1 - lambda2)(v1^T v2) = 0",
      rubric: "Show v1^T A v2 symmetry and deduce v1^T v2 = 0",
      explanation: null,
      tags: ["linear-algebra"],
      sourceTaskId: null,
      createdAt: now,
      updatedAt: now,
    },
  ];
  const mistakes: MockMistake[] = [
    {
      id: "m-1",
      courseId,
      questionId: "q-mcq-1",
      attemptId: null,
      kpId: "kp-1",
      kpTitle: "Limits and Continuity",
      status: "open",
      errorType: "method_unknown",
      errorReason: "chain_rule_factor_omitted",
      diagnosis: "Omitted inner derivative factor 2.",
      sourceImagePath: null,
      stem: "What is the derivative of sin(2x)?",
      notes: null,
      variantQuestionIds: [],
      variantCount: 0,
      createdAt: now,
      updatedAt: now,
    },
    {
      id: "m-2",
      courseId,
      questionId: null,
      attemptId: null,
      kpId: "kp-2",
      kpTitle: "Eigenvalues and Eigenvectors",
      status: "reviewed",
      errorType: "calculation_error",
      errorReason: "sign_error_in_det",
      diagnosis: null,
      sourceImagePath: "C:\\fixtures\\mistake_photo.png",
      stem: "Solve 2x + 5 = 17",
      notes: null,
      variantQuestionIds: [],
      variantCount: 0,
      createdAt: now,
      updatedAt: now,
    },
  ];
  const reviewCards: MockReviewCard[] = [
    {
      id: "rc-1",
      courseId,
      flashcardId: "fc-1",
      kpId: "kp-2",
      kpTitle: "Eigenvalues and Eigenvectors",
      front: "Characteristic polynomial of square matrix A",
      back: "det(A - lambda I) = 0",
      tags: ["linear-algebra"],
      state: "new",
      reps: 0,
      lapses: 0,
      stability: 2.5,
      difficulty: 5.0,
      dueAt: now - 60_000,
      lastReviewAt: null,
      nextIntervalsDays: { 1: 0.01, 2: 0.5, 3: 1, 4: 4 },
      createdAt: now,
      updatedAt: now,
    },
  ];
  const artifacts: MockArtifactDetail[] = [
    {
      summary: {
        id: "art-preview-1",
        courseId,
        materialId: "mat-1",
        planId: null,
        taskId: null,
        skillId: "ks.preview.guide",
        stage: "preview",
        outputType: "document",
        title: "Preview Study Guide",
        outLang: "en-US",
        detailTier: "standard",
        createdAt: now,
        updatedAt: now,
      },
      contentMd: "# Preview Guide\n\nFocus on Limits and Eigenvalues [[cite:chunk-1|p.1]].",
      sectionIds: ["sec-1"],
      citations: {
        "chunk-1": {
          chunkId: "chunk-1",
          materialId: "mat-1",
          materialTitle: "Calculus.pdf",
          sectionId: "sec-1",
          sectionTitle: "Chapter 1",
          pageStart: 1,
          pageEnd: 1,
          bboxJson: null,
          snippet: "Limits and Continuity",
        },
      },
      metadataJson: "{}",
    },
    {
      summary: {
        id: "art-cram-1",
        courseId,
        materialId: null,
        planId: null,
        taskId: null,
        skillId: "ks.review.cram-sheet",
        stage: "review",
        outputType: "document",
        title: "Final Exam Cram Sheet",
        outLang: "en-US",
        detailTier: "brief",
        createdAt: now,
        updatedAt: now,
      },
      contentMd: "# Cram Sheet\n\n- $\\det(A - \\lambda I) = 0$\n- Chain rule: $(f(g(x)))' = f'(g(x))g'(x)$",
      sectionIds: [],
      citations: {},
      metadataJson: "{}",
    },
  ];
  const plan: MockStudyPlan = {
    id: "plan-m3",
    title: "Midterm 5-Stage Prep",
    goal: "Master Calculus & Eigenvalues",
    deadline: now + 7 * 86_400_000,
    courseId,
    materialIds: ["mat-1"],
    createdAt: now,
    updatedAt: now,
  };
  const todayTasks: MockDailyTask[] = [
    {
      id: "dt-1",
      planId: plan.id,
      planTitle: plan.title,
      courseId,
      kpId: "kp-1",
      kpTitle: "Limits and Continuity",
      stage: "preview",
      title: "Preview: Chapter 1 Limits",
      scheduledDate: new Date(now).toISOString().slice(0, 10),
      ord: 0,
      completed: false,
      createdAt: now,
      updatedAt: now,
    },
  ];

  resetMockState({
    settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
    courses: [course],
    materials: [
      {
        id: "mat-1",
        courseId,
        kind: "pdf",
        title: "Calculus.pdf",
        filePath: "C:\\data\\Calculus.pdf",
        sha256: "a".repeat(64),
        pageCount: 5,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: now,
        updatedAt: now,
      },
    ],
    plans: [plan],
    knowledgePoints: kps,
    questions,
    mistakes,
    reviewCards,
    artifacts,
    knowledgeGraph: {
      [courseId]: {
        nodes: [
          {
            id: "kp-1",
            title: "Limits and Continuity",
            summary: "Epsilon-delta definition",
            difficulty: 3,
            importance: 5,
            masteryScore: 0.72,
            tier: "learning",
            attemptCount: 4,
            accuracy: 0.75,
            openMistakeCount: 1,
            dueCardCount: 0,
            chunkIds: ["chunk-1"],
          },
          {
            id: "kp-2",
            title: "Eigenvalues and Eigenvectors",
            summary: "Characteristic polynomial",
            difficulty: 4,
            importance: 5,
            masteryScore: 0.38,
            tier: "weak",
            attemptCount: 2,
            accuracy: 0.5,
            openMistakeCount: 1,
            dueCardCount: 1,
            chunkIds: ["chunk-2"],
          },
        ],
        edges: [{ fromId: "kp-1", toId: "kp-2", strength: 1.0 }],
      },
    },
    todayTasks,
    skills: [
      {
        id: "ks.preview.guide",
        version: "1.0.0",
        source: "builtin",
        stage: "preview",
        scope: ["course"],
        name: { "en-US": "Preview Guide", "zh-CN": "预习导读" },
        description: { "en-US": "Generate preview guide", "zh-CN": "生成预习导读" },
        params: {},
        enabled: true,
        outputType: "document",
      },
      {
        id: "ks.preview.prereq-check",
        version: "1.0.0",
        source: "builtin",
        stage: "preview",
        scope: ["course"],
        name: { "en-US": "Prerequisite Check", "zh-CN": "前置知识检查" },
        description: { "en-US": "Check prerequisites", "zh-CN": "检查前置知识" },
        params: {},
        enabled: true,
        outputType: "document",
      },
    ],
  });
  return { course, kps, questions, mistakes, reviewCards, artifacts, plan, todayTasks };
}

// Keep state across the single-question and group refetches after each event.
function installQuizEvents({ failAppeal = false } = {}) {
  const base = mockInvoke.getMockImplementation()!;
  const cards = new Map<string, GuideCardState>();
  const state = (questionId: string): GuideCardState => cards.get(questionId) ?? {
    questionId, cardKey: questionId, status: "new", assisted: false,
    sessionId: null, attemptId: null, answerJson: null, answerKey: null, rubric: null,
    score: null, source: null, feedback: null,
  };
  onTestFinished(() => { mockInvoke.mockImplementation(base); });
  mockInvoke.mockImplementation(async (cmd, args) => {
    if (cmd === "review_guide_state") {
      const { req } = args as { req: { questionIds: string[] } };
      return req.questionIds.map(state);
    }
    if (cmd === "review_attempt_event") {
      const { req } = args as { req: ReviewAttemptEventReq };
      const q = mockState.questions.find((item) => item.id === req.questionId)!;
      const previous = state(q.id);
      let next: GuideCardState;
      if (req.kind === "submit" && previous.status === "new" && req.answerJson) {
        const objective = q.kind === "mcq";
        const correct = objective && JSON.parse(req.answerJson).selected === q.answerKey;
        next = {
          ...previous, status: objective ? "graded" : "submitted",
          sessionId: req.sessionId, attemptId: `att-${q.id}`,
          answerJson: req.answerJson, answerKey: q.answerKey, rubric: q.rubric,
          source: objective ? "objective" : null, score: objective ? Number(correct) : null,
          feedback: objective ? (correct ? "Correct." : "Incorrect.") : null,
        };
      } else if (req.kind === "selfGrade" && previous.status === "submitted"
          && req.sessionId === previous.sessionId && req.score !== undefined) {
        next = { ...previous, status: "graded", source: "self", score: req.score };
      } else {
        throw new Error(`Unexpected quiz event: ${req.kind} for ${q.id}`);
      }
      cards.set(q.id, next);
      return next;
    }
    if (cmd === "attempt_appeal" && failAppeal) {
      throw { code: "invalid_input", message: "Appeal reason is required" };
    }
    return base(cmd, args);
  });
}

function legacyAttempt(id: string, questionId: string): MockAttempt {
  return {
    id, questionId, answerJson: JSON.stringify({ text: "incomplete" }),
    isCorrect: false, score: 0.2, maxScore: 1, feedback: "Missing orthogonality step",
    gradingMode: "rubric", rubricBreakdown: [], mistakeId: null,
    originalScore: 0.2, originalFeedback: "Missing orthogonality step",
    appealed: false, appealReason: null, appealedScore: null, appealedFeedback: null,
    appealedAt: null, createdAt: Date.now(), updatedAt: Date.now(),
  };
}

function quizEvents() {
  return mockInvoke.mock.calls.filter(([cmd]) => cmd === "review_attempt_event")
    .map(([, args]) => (args as { req: ReviewAttemptEventReq }).req);
}

function expectLocalOnly() {
  const forbidden = ["question_submit_attempt", "review_grade_quote", "review_grade_apply", "task_start_skill"];
  expect(mockInvoke.mock.calls.filter(([cmd]) => forbidden.includes(cmd))).toEqual([]);
}

function expectSubmission(questionId: string, answerJson: string) {
  expect(mockInvoke).toHaveBeenCalledWith("review_guide_state", {
    req: { artifactId: null, questionIds: [questionId] },
  });
  const events = quizEvents();
  expect(events).toEqual([{
    questionId, answerJson, kind: "submit", artifactId: null, cardKey: null,
    eventId: expect.stringMatching(/\S/), sessionId: expect.stringMatching(/\S/),
  }]);
  expectLocalOnly();
  expect(mockInvoke.mock.calls.some(([cmd]) => cmd === "attempt_appeal")).toBe(false);
  return events[0];
}

async function expectObjectiveResult() {
  const result = await screen.findByTestId("quiz-latest-result");
  expectSubmission("q-mcq-1", JSON.stringify({ selected: "2cos(2x)" }));
  expect(result).toHaveTextContent(/^Correct\s*Score: 1 \/ 1/);
  expect(result).not.toHaveTextContent("Needs review");
  expect(result).toHaveTextContent("Local objective grader");
  expect(result).toHaveTextContent(/Grading feedback\s*Correct/);
  expect(result).toHaveTextContent("Apply the chain rule.");
  expect(screen.queryByTestId("quiz-self-grade")).not.toBeInTheDocument();
}

describe("M3 Learning Flow & 5-Stage Frontend Views E2E", () => {
  // -------------------------------------------------------------------------
  // M3-02: Stage 1 Preview Flow (Tier 1 & Tier 2)
  // -------------------------------------------------------------------------

  it("T1-M3-02-4: Preview UI triggers ks.preview.guide and ks.preview.prereq-check and renders preview doc", async () => {
    const { course } = seedM3Course();
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=preview`);

    expect(await screen.findByText(/Limits and Eigenvalues/i)).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("preview-generate-guide-btn"));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "task_start_skill",
        expect.objectContaining({
          req: expect.objectContaining({ skillId: "ks.preview.guide" }),
        }),
      ),
    );

    fireEvent.click(screen.getByTestId("prereq-generate-report-btn"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "task_start_skill",
        expect.objectContaining({
          req: expect.objectContaining({ skillId: "ks.preview.prereq-check" }),
        }),
      ),
    );
  });

  it("T1-M3-02-5: Preview UI records the diagnostic answer and shows local objective grading", async () => {
    const { course } = seedM3Course();
    installQuizEvents();
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=preview`);

    const startDiagBtn = await screen.findByTestId("preview-start-diagnostic-btn");
    fireEvent.click(startDiagBtn);

    expect(await screen.findByText(/What is the derivative of sin\(2x\)\?/i)).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("question-solve-q-mcq-1"));

    const option = await screen.findByText("2cos(2x)");
    fireEvent.click(option);
    fireEvent.click(screen.getByTestId("quiz-submit-btn"));

    await expectObjectiveResult();
  });

  it("T2-M3-02-4: Preview UI renders empty state when no preview artifacts or diagnostic questions exist", async () => {
    const { course } = seedM3Course();
    mockState.artifacts = [];
    mockState.questions = [];
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=preview`);

    expect(await screen.findByText(/No preview guides yet/i)).toBeInTheDocument();
    expect(screen.queryByTestId("preview-start-diagnostic-btn")).not.toBeInTheDocument();
  });

  it("T2-M3-02-5: Preview UI renders localized error banner when preview skill execution fails", async () => {
    const { course } = seedM3Course();
    mockState.taskErrorCode = "role_not_configured";
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=preview`);

    const trigger = await screen.findByTestId("preview-generate-guide-btn");
    fireEvent.click(trigger);

    await waitFor(() =>
      expect(screen.getByTestId("preview-action-error")).toHaveTextContent(/No model is assigned/i),
    );
  });

  // -------------------------------------------------------------------------
  // M3-03: Stage 3 Practice Flow (Tier 1 & Tier 2)
  // -------------------------------------------------------------------------

  it("T1-M3-03-4: Practice UI filters by difficulty, submits objective answer, and renders score/feedback", async () => {
    const { course } = seedM3Course();
    installQuizEvents();
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=practice`);

    expect(await screen.findByText(/What is the derivative of sin\(2x\)\?/i)).toBeInTheDocument();
    const difficultySelect = screen.getByLabelText(/All difficulties/i);
    fireEvent.change(difficultySelect, { target: { value: "basic" } });
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "questions_list",
        expect.objectContaining({ courseId: course.id, difficulty: "basic" }),
      ),
    );

    fireEvent.click(await screen.findByTestId("question-solve-q-mcq-1"));
    fireEvent.click(await screen.findByText("2cos(2x)"));
    fireEvent.click(screen.getByTestId("quiz-submit-btn"));
    await expectObjectiveResult();
  });

  it("T1-M3-03-5: Practice UI records a subjective answer, self-grades and appeals a separate legacy attempt", async () => {
    const { course, questions } = seedM3Course();
    installQuizEvents();
    mockState.questions.push({ ...questions[1], id: "q-legacy", stem: "Prove orthogonality using the spectral theorem." });
    mockState.attempts = [legacyAttempt("att-old", "q-legacy"), legacyAttempt("att-prior", "q-subj-1")];
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=practice`);

    await screen.findByText(/symmetric real matrices/i);
    fireEvent.click(screen.getByTestId("question-solve-q-subj-1"));

    const textarea = await screen.findByPlaceholderText(/Type your answer/i);
    fireEvent.change(textarea, { target: { value: "My proof uses A = A^T" } });
    fireEvent.click(screen.getByTestId("quiz-submit-btn"));

    const pending = await screen.findByTestId("quiz-self-grade");
    const submit = expectSubmission("q-subj-1", JSON.stringify({ text: "My proof uses A = A^T" }));
    expect(pending).toHaveTextContent("Awaiting self-assessment");
    expect(pending).toHaveTextContent("My proof uses A = A^T");
    expect(pending).toHaveTextContent(questions[1].answerKey);
    expect(pending).toHaveTextContent(questions[1].rubric!);
    expect(screen.queryByTestId("quiz-submit-btn")).not.toBeInTheDocument();
    expect(screen.queryByPlaceholderText(/Type your answer/i)).not.toBeInTheDocument();
    expect(screen.queryByTestId("quiz-latest-result")).not.toBeInTheDocument();
    expect(screen.queryByTestId("attempt-appeal-btn-att-prior")).not.toBeInTheDocument();
    expect(screen.getByTestId("legacy-disabled-att-prior")).toHaveTextContent("Earlier attempts can no longer be regraded.");
    fireEvent.change(screen.getByTestId("quiz-self-score"), { target: { value: "0.75" } });
    fireEvent.click(screen.getByTestId("quiz-self-submit"));
    const result = await screen.findByTestId("quiz-latest-result");
    expect(result).toHaveTextContent("Self-assessment");
    expect(result).toHaveTextContent("Score: 0.75 / 1");
    expect(screen.queryByTestId("quiz-self-grade")).not.toBeInTheDocument();
    expect(quizEvents()).toEqual([submit, {
      questionId: "q-subj-1", artifactId: null, cardKey: null, kind: "selfGrade",
      sessionId: submit.sessionId, score: 0.75, eventId: expect.stringMatching(/\S/),
    }]);
    expect(quizEvents()[1].eventId).not.toEqual(submit.eventId);
    expectLocalOnly();
    expect(mockInvoke.mock.calls.some(([cmd]) => cmd === "attempt_appeal")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: /Back to Bank/i }));
    fireEvent.click(await screen.findByTestId("question-solve-q-legacy"));
    const appealToggleBtn = await screen.findByRole("button", { name: /Appeal Grading/i });
    expect(mockInvoke).toHaveBeenCalledWith("review_guide_state", {
      req: { artifactId: null, questionIds: ["q-legacy"] },
    });
    fireEvent.click(appealToggleBtn);
    const appealInput = await screen.findByPlaceholderText(/Explain why your derivation/i);
    fireEvent.change(appealInput, { target: { value: "Equivalent spectral proof" } });
    fireEvent.click(screen.getByRole("button", { name: /Submit Appeal/i }));

    const appeal = await screen.findByTestId("attempt-appeal-result-att-old");
    expect(mockInvoke.mock.calls.filter(([cmd]) => cmd === "attempt_appeal")).toEqual([
      ["attempt_appeal", { attemptId: "att-old", reason: "Equivalent spectral proof" }],
    ]);
    expect(appeal).toHaveTextContent("Equivalent spectral proof");
    expect(appeal).toHaveTextContent("Appealed score: 1 / 1");
    expect(appeal).toHaveTextContent(/Re-graded after appeal/i);
    const history = screen.getByTestId("attempt-card-att-old");
    expect(history).toHaveTextContent("Original score: 0.2 / 1");
    expect(history).toHaveTextContent("Missing orthogonality step");
    expect(quizEvents()).toHaveLength(2);
    expectLocalOnly();
  });

  it("T2-M3-03-4: Practice UI disables empty submission and handles empty question bank state", async () => {
    const { course } = seedM3Course();
    installQuizEvents();
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=practice`);

    await screen.findByText(/symmetric real matrices/i);
    fireEvent.click(screen.getByTestId("question-solve-q-subj-1"));

    const submitBtn = await screen.findByTestId("quiz-submit-btn");
    expect(submitBtn).toBeDisabled();
    fireEvent.click(submitBtn);
    fireEvent.change(screen.getByPlaceholderText(/Type your answer/i), { target: { value: "   " } });
    expect(submitBtn).toBeDisabled();
    fireEvent.click(submitBtn);
    await act(async () => {});
    expect(quizEvents()).toEqual([]);
    expectLocalOnly();
    expect(mockInvoke.mock.calls.some(([cmd]) => cmd === "attempt_appeal")).toBe(false);

    cleanup();
    mockState.questions = [];
    await renderApp(`/courses/${course.id}?tab=practice`);
    expect(await screen.findByText(/No practice questions yet/i)).toBeInTheDocument();
  });

  it("T2-M3-03-5: Practice UI surfaces localized error on failed attempt_appeal", async () => {
    const { course } = seedM3Course();
    mockState.attempts = [legacyAttempt("att-err", "q-subj-1")];
    installQuizEvents({ failAppeal: true });
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=practice`);
    await screen.findByText(/symmetric real matrices/i);
    fireEvent.click(screen.getByTestId("question-solve-q-subj-1"));

    fireEvent.click(await screen.findByTestId("attempt-appeal-btn-att-err"));
    const appealInput = await screen.findByPlaceholderText(/Explain why your derivation/i);
    fireEvent.change(appealInput, { target: { value: "Please recheck" } });
    fireEvent.click(screen.getByTestId("attempt-appeal-submit-att-err"));

    expect(await screen.findByText(/Invalid input|Appeal reason is required/i)).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith("review_guide_state", {
      req: { artifactId: null, questionIds: ["q-subj-1"] },
    });
    expect(mockInvoke.mock.calls.filter(([cmd]) => cmd === "attempt_appeal")).toEqual([
      ["attempt_appeal", { attemptId: "att-err", reason: "Please recheck" }],
    ]);
    expect(appealInput).toHaveValue("Please recheck");
    expect(screen.queryByTestId("attempt-appeal-result-att-err")).not.toBeInTheDocument();
    const history = screen.getByTestId("attempt-card-att-err");
    expect(history).toHaveTextContent("Original score: 0.2 / 1");
    expect(history).toHaveTextContent("Missing orthogonality step");
    expect(quizEvents()).toEqual([]);
    expectLocalOnly();
  });

  // -------------------------------------------------------------------------
  // M3-04: Stage 4 Mistakes Notebook & Photo/OCR (Tier 1 & Tier 2)
  // -------------------------------------------------------------------------

  it("T1-M3-04-4: Mistakes Notebook UI lists/filters mistakes by status and transitions open -> reviewed -> resolved", async () => {
    const { course } = seedM3Course();
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=mistakes`);

    expect(await screen.findByText(/What is the derivative of sin\(2x\)\?/i)).toBeInTheDocument();
    fireEvent.change(screen.getByTestId("mistakes-filter-status"), { target: { value: "open" } });
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "mistakes_list",
        expect.objectContaining({ courseId: course.id, status: "open" }),
      ),
    );

    const statusSelect = await screen.findByTestId("mistake-status-select-m-1");
    fireEvent.change(statusSelect, { target: { value: "resolved" } });
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "mistake_update_status",
        expect.objectContaining({
          req: expect.objectContaining({ mistakeId: "m-1", status: "resolved" }),
        }),
      ),
    );
  });

  it("T1-M3-04-5: Mistakes UI photo upload triggers mistake_create_from_image and mistake export", async () => {
    const { course } = seedM3Course();
    mockDialogOpen.mockResolvedValueOnce("C:\\fixtures\\mistake_photo.png");
    mockDialogSave.mockResolvedValueOnce("C:\\exports\\mistakes.md");
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=mistakes`);

    fireEvent.click(await screen.findByTestId("mistake-photo-toggle"));
    const browseBtn = await screen.findByTestId("mistake-photo-browse-btn");
    fireEvent.click(browseBtn);
    await waitFor(() =>
      expect(screen.getByTestId("mistake-photo-path-input")).toHaveValue("C:\\fixtures\\mistake_photo.png"),
    );
    fireEvent.click(screen.getByTestId("mistake-photo-submit-btn"));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "mistake_create_from_image",
        expect.objectContaining({
          req: expect.objectContaining({
            courseId: course.id,
            imagePath: "C:\\fixtures\\mistake_photo.png",
          }),
        }),
      ),
    );

    fireEvent.click(screen.getByTestId("mistakes-export-btn"));
    expect(await screen.findByTestId("mistake-export-modal")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("mistake-export-submit-btn"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "mistake_export",
        expect.objectContaining({
          req: expect.objectContaining({ courseId: course.id, format: "markdown" }),
        }),
      ),
    );
  });

  it("T2-M3-04-4: Mistakes UI renders empty state when zero mistakes match filter", async () => {
    const { course } = seedM3Course();
    mockState.mistakes = [];
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=mistakes`);

    expect(await screen.findByText(/No mistakes recorded yet/i)).toBeInTheDocument();
  });

  it("T2-M3-04-5: Mistakes UI shows localized error when photo OCR import fails", async () => {
    const { course } = seedM3Course();
    mockDialogOpen.mockResolvedValueOnce("C:\\fixtures\\corrupt.png");
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "mistake_create_from_image") {
        throw { code: "ocr_failed", message: "Unreadable image" };
      }
      return baseImpl(cmd, args);
    });
    try {
      await initI18n("en-US");
      await renderApp(`/courses/${course.id}?tab=mistakes`);

      fireEvent.click(await screen.findByTestId("mistake-photo-toggle"));
      fireEvent.click(await screen.findByTestId("mistake-photo-browse-btn"));
      await waitFor(() =>
        expect(screen.getByTestId("mistake-photo-path-input")).toHaveValue("C:\\fixtures\\corrupt.png"),
      );
      fireEvent.click(screen.getByTestId("mistake-photo-submit-btn"));
      expect(await screen.findByText(/OCR recognition failed|Unreadable image/i)).toBeInTheDocument();
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  // -------------------------------------------------------------------------
  // M3-05: Stage 5 Review: Knowledge Graph, Cram Sheet, Flashcards & FSRS
  // -------------------------------------------------------------------------

  it("T1-M3-05-4: Review UI renders Knowledge Graph nodes colored by mastery and Cram Sheet preview", async () => {
    const { course } = seedM3Course();
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=review`);

    fireEvent.click(await screen.findByTestId("review-subtab-graph"));
    expect(await screen.findByTestId("kg-node-kp-1")).toBeInTheDocument();
    expect(screen.getByTestId("kg-node-kp-2")).toHaveAttribute("data-tier", "weak");
    expect(mockInvoke).toHaveBeenCalledWith("knowledge_graph_get", { courseId: course.id });

    fireEvent.click(screen.getByTestId("review-subtab-cram"));
    expect(await screen.findByText(/Final Exam Cram Sheet/i)).toBeInTheDocument();
    expect(await screen.findByText(/Chain rule:/i)).toBeInTheDocument();
  });

  it("T1-M3-05-5: Review UI flashcard deck flips front/back and submits FSRS ratings 1..4", async () => {
    const { course } = seedM3Course();
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=review`);

    expect(await screen.findByText("Characteristic polynomial of square matrix A")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("review-show-answer-btn"));
    expect(await screen.findByText("det(A - lambda I) = 0")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("review-rate-3"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "review_submit_rating",
        expect.objectContaining({ cardId: "rc-1", rating: 3 }),
      ),
    );
  });

  it("T2-M3-05-4: Review UI shows all caught up empty state when review_due_cards is []", async () => {
    const { course } = seedM3Course();
    mockState.reviewCards = [];
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=review`);

    expect(await screen.findByText(/All due flashcards reviewed|No flashcards yet/i)).toBeInTheDocument();
  });

  it("T2-M3-05-5: Knowledge Graph UI handles 0-node graph cleanly", async () => {
    const { course } = seedM3Course();
    mockState.knowledgePoints = [];
    mockState.knowledgeGraph[course.id] = { nodes: [], edges: [] };
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=review`);

    fireEvent.click(await screen.findByTestId("review-subtab-graph"));
    expect(await screen.findByText(/No knowledge graph nodes yet/i)).toBeInTheDocument();
  });

  // -------------------------------------------------------------------------
  // M3-06: Daily Learning Plan Scheduler & HomePage Today's Tasks
  // -------------------------------------------------------------------------

  it("T1-M3-06-4: HomePage renders Today's Tasks widget from home_today_tasks", async () => {
    seedM3Course();
    await initI18n("en-US");
    await renderApp("/");

    expect(await screen.findByText("Preview: Chapter 1 Limits")).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith("home_today_tasks", expect.anything());
  });

  it("T1-M3-06-5: Study Plan detail UI triggers plan_generate_schedule and displays generated daily tasks", async () => {
    const { plan } = seedM3Course();
    mockState.todayTasks = [];
    await initI18n("en-US");
    await renderApp(`/plans/${plan.id}?tab=schedule`);

    const genBtn = await screen.findByTestId("plan-generate-schedule-btn");
    fireEvent.click(genBtn);

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("plan_generate_schedule", { planId: plan.id }),
    );
    expect(await screen.findByText(`Preview: ${plan.title}`)).toBeInTheDocument();
  });

  it("T2-M3-06-4: HomePage renders empty Today's Tasks state cleanly when home_today_tasks returns []", async () => {
    seedM3Course();
    mockState.todayTasks = [];
    await initI18n("en-US");
    await renderApp("/");

    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("home_today_tasks", expect.anything()));
    expect(await screen.findByText(/No daily tasks scheduled for today yet/i)).toBeInTheDocument();
  });

  it("T2-M3-06-5: Study Plan UI surfaces localized error if plan_generate_schedule fails", async () => {
    const { plan } = seedM3Course();
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "plan_generate_schedule") {
        throw { code: "plan_not_found", message: plan.id };
      }
      return baseImpl(cmd, args);
    });
    try {
      await initI18n("en-US");
      await renderApp(`/plans/${plan.id}?tab=schedule`);

      fireEvent.click(await screen.findByTestId("plan-generate-schedule-btn"));
      expect(await screen.findByText(/Study plan not found/i)).toBeInTheDocument();
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  // -------------------------------------------------------------------------
  // M3-07: Anki & Mindmap Export UI (Tier 1 & Tier 2)
  // -------------------------------------------------------------------------

  it("T1-M3-07-6: Review/Graph UI triggers export_anki (.apkg/.csv) and export_mindmap (Markmap/XMind/OPML)", async () => {
    const { course } = seedM3Course();
    mockDialogSave
      .mockResolvedValueOnce("C:\\exports\\deck.apkg")
      .mockResolvedValueOnce("C:\\exports\\graph.opml");
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=review`);

    fireEvent.click(await screen.findByTestId("review-card-tools-toggle"));
    const ankiBtn = await screen.findByTestId("review-export-anki-btn");
    expect(ankiBtn).toBeVisible();
    await waitFor(() => expect(ankiBtn).toBeEnabled());
    fireEvent.click(ankiBtn);
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("export_anki", expect.anything()));

    fireEvent.click(screen.getByTestId("review-subtab-graph"));
    fireEvent.click(await screen.findByTestId("kg-mindmap-export-btn"));
    await waitFor(() => expect(mockInvoke).toHaveBeenCalledWith("export_mindmap", expect.anything()));
  });

  it("T2-M3-07-6: Export Anki/Mindmap UI handles save cancellation and localized export error", async () => {
    const { course } = seedM3Course();
    mockDialogSave.mockResolvedValueOnce(null);
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=review`);

    fireEvent.click(await screen.findByTestId("review-card-tools-toggle"));
    const ankiBtn = await screen.findByTestId("review-export-anki-btn");
    expect(ankiBtn).toBeVisible();
    await waitFor(() => expect(ankiBtn).toBeEnabled());
    const callsBefore = mockInvoke.mock.calls.filter(([c]) => c === "export_anki").length;
    fireEvent.click(ankiBtn);
    await act(async () => {});
    const callsAfterCancel = mockInvoke.mock.calls.filter(([c]) => c === "export_anki").length;
    expect(callsAfterCancel).toBe(callsBefore);

    mockDialogSave.mockResolvedValueOnce("C:\\exports\\fail.opml");
    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "export_mindmap") {
        throw { code: "invalid_input", message: "Unsupported mindmap format" };
      }
      return baseImpl(cmd, args);
    });
    try {
      fireEvent.click(screen.getByTestId("review-subtab-graph"));
      fireEvent.click(await screen.findByTestId("kg-mindmap-export-btn"));
      expect(await screen.findByText(/Invalid input|Unsupported mindmap format/i)).toBeInTheDocument();
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  // -------------------------------------------------------------------------
  // Tier 3 Cross-View Localization & Theme Persistence (T3-M3-10)
  // -------------------------------------------------------------------------

  it("T3-M3-10: Bilingual zh-CN <-> en-US and light <-> dark theme switching across M3 learning views", async () => {
    const { course } = seedM3Course();
    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=review`);

    const langBtn = await screen.findByTitle("Switch language");
    fireEvent.click(langBtn);
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "settings_set",
        expect.objectContaining({ settings: expect.objectContaining({ uiLang: "zh-CN" }) }),
      ),
    );

    const themeBtn = screen.getByTitle(/Toggle theme|切换主题/i);
    fireEvent.click(themeBtn);
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "settings_set",
        expect.objectContaining({ settings: expect.objectContaining({ theme: "dark" }) }),
      ),
    );
    expect(document.documentElement.classList.contains("dark")).toBe(true);
  });

  it("Tier5-R10: cross-course Study Plan renders C2 practice/diagnostic questions and null-course plan preview artifacts via setup.ts", async () => {
    const now = Date.now();
    const c1: MockCourse = {
      id: "c1-plan",
      title: "Calculus I",
      description: null,
      isImplicit: false,
      materialCount: 1,
      createdAt: now,
      updatedAt: now,
    };
    const c2: MockCourse = {
      id: "c2-plan",
      title: "Probability",
      description: null,
      isImplicit: false,
      materialCount: 1,
      createdAt: now,
      updatedAt: now,
    };
    const m1: MockMaterial = {
      id: "m1-plan",
      courseId: c1.id,
      kind: "pdf",
      title: "Calc.pdf",
      filePath: "/docs/calc.pdf",
      sha256: "h1",
      pageCount: 10,
      parseStatus: "ready",
      lang: "en",
      visionUsed: false,
      visionSkippedReason: null,
      warnings: [],
      createdAt: now,
      updatedAt: now,
    };
    const m2: MockMaterial = {
      id: "m2-plan",
      courseId: c2.id,
      kind: "pdf",
      title: "Markov.pdf",
      filePath: "/docs/markov.pdf",
      sha256: "h2",
      pageCount: 10,
      parseStatus: "ready",
      lang: "en",
      visionUsed: false,
      visionSkippedReason: null,
      warnings: [],
      createdAt: now,
      updatedAt: now,
    };
    const plan: MockStudyPlan = {
      id: "plan-cross-e2e",
      title: "Cross-Course Exam Plan",
      goal: null,
      deadline: null,
      courseId: c1.id,
      materialIds: [m1.id, m2.id],
      createdAt: now,
      updatedAt: now,
    };
    const qC2: MockQuestion = {
      id: "q-c2-cross",
      courseId: c2.id,
      materialId: m2.id,
      sectionId: null,
      kpId: null,
      kpIds: [],
      source: "ai",
      kind: "single_choice",
      difficulty: "basic",
      stem: "C2 Cross-Course Markov Question",
      options: ["A", "B"],
      answerKey: "A",
      rubric: null,
      explanation: null,
      tags: [],
      sourceTaskId: null,
      createdAt: now,
      updatedAt: now,
    };
    const qDiagC2: MockQuestion = {
      id: "q-diag-c2-cross",
      courseId: c2.id,
      materialId: m2.id,
      sectionId: null,
      kpId: null,
      kpIds: [],
      source: "diagnostic",
      kind: "single_choice",
      difficulty: "basic",
      stem: "C2 Diagnostic Readiness Question",
      options: ["True", "False"],
      answerKey: "True",
      rubric: null,
      explanation: null,
      tags: [],
      sourceTaskId: null,
      createdAt: now,
      updatedAt: now,
    };
    const qUnrelatedC1: MockQuestion = {
      id: "q-unrelated-c1",
      courseId: c1.id,
      materialId: "m-unrelated",
      sectionId: null,
      kpId: null,
      kpIds: [],
      source: "ai",
      kind: "single_choice",
      difficulty: "basic",
      stem: "Unrelated C1 Question Should Not Leak",
      options: ["A", "B"],
      answerKey: "A",
      rubric: null,
      explanation: null,
      tags: [],
      sourceTaskId: null,
      createdAt: now,
      updatedAt: now,
    };
    const previewArt: MockArtifactDetail = {
      summary: {
        id: "art-plan-null-course",
        courseId: null,
        materialId: null,
        planId: plan.id,
        taskId: null,
        skillId: "ks.preview.guide",
        stage: "preview",
        outputType: "document",
        title: "Previous Plan Preview Guide",
        outLang: "en-US",
        detailTier: null,
        createdAt: now,
        updatedAt: now,
      },
      contentMd: "# Plan Preview Guide\n\nCross-course material summary.",
      sectionIds: [],
      citations: {},
      metadataJson: "{}",
    };

    resetMockState({
      settings: { uiLang: "en-US", outputLang: null, theme: "light", roles: {} },
      courses: [c1, c2],
      materials: [m1, m2],
      plans: [plan],
      questions: [qC2, qDiagC2, qUnrelatedC1],
      artifacts: [previewArt],
    });
    await initI18n("en-US");

    await renderApp(`/plans/${plan.id}?tab=practice`);
    expect(await screen.findByText("C2 Cross-Course Markov Question")).toBeInTheDocument();
    expect(screen.getByText("C2 Diagnostic Readiness Question")).toBeInTheDocument();
    expect(screen.queryByText("Unrelated C1 Question Should Not Leak")).not.toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith(
      "questions_list",
      expect.objectContaining({ courseId: null, planId: plan.id }),
    );

    cleanup();
    await renderApp(`/plans/${plan.id}?tab=preview`);
    expect(await screen.findByText("Previous Plan Preview Guide")).toBeInTheDocument();
    expect(await screen.findByTestId("preview-start-diagnostic-btn")).toBeInTheDocument();
    expect(mockInvoke).toHaveBeenCalledWith(
      "artifacts_list",
      expect.objectContaining({ courseId: null, planId: plan.id, stage: "preview" }),
    );
  });
});
