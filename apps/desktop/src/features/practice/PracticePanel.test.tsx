import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { open } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type {
  AttemptView,
  ExamImportResult,
  KnowledgePointView,
  Material,
  PracticeGenerateRequest,
  PracticeImportExamRequest,
  QuestionView,
  TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import {
  isEditableTarget,
  isInteractiveControlTarget,
  isShortcutBlocked,
} from "@/lib/learningShortcuts";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";
import { PracticePanel } from "./PracticePanel";
import { QuizRunner, stripRedundantOptionPrefix } from "./QuizRunner";

const MATERIAL: Material = {
  id: "mat-1",
  courseId: "c1",
  kind: "pdf",
  title: "LinearAlgebra.pdf",
  filePath: "/docs/la.pdf",
  sha256: "abc",
  pageCount: 40,
  parseStatus: "ready",
  lang: "en",
  visionUsed: false,
  visionSkippedReason: null,
  warnings: [],
  createdAt: 1000,
  updatedAt: 1000,
};

const KPS: KnowledgePointView[] = [
  {
    id: "kp-1",
    courseId: "c1",
    materialId: "mat-1",
    sectionId: "sec-1",
    title: "Eigenvalues",
    summary: "Characteristic polynomial",
    difficulty: 3,
    importance: 5,
    tags: ["linalg"],
    chunkIds: ["ck-1"],
    prereqIds: [],
    createdAt: 1000,
    updatedAt: 1000,
  },
];

const Q_OBJ: QuestionView = {
  id: "q-obj",
  courseId: "c1",
  materialId: "mat-1",
  sectionId: "sec-1",
  kpId: "kp-1",
  kpIds: ["kp-1"],
  source: "ai",
  kind: "single_choice",
  difficulty: "basic",
  stem: "Trace of [[4,1],[2,3]]?",
  options: ["7", "10", "5", "2"],
  answerKey: "7",
  rubric: null,
  explanation: "4 + 3 = 7",
  tags: [],
  sourceTaskId: null,
  createdAt: 1000,
  updatedAt: 1000,
};

const Q_SUBJ: QuestionView = {
  id: "q-subj",
  courseId: "c1",
  materialId: "mat-1",
  sectionId: "sec-1",
  kpId: "kp-1",
  kpIds: ["kp-1"],
  source: "exam_import",
  kind: "proof",
  difficulty: "challenge",
  stem: "Prove symmetric matrices have real eigenvalues.",
  options: [],
  answerKey: "Use conjugate transpose.",
  rubric: "Conjugate inner product step (1.0)",
  explanation: null,
  tags: [],
  sourceTaskId: null,
  createdAt: 1000,
  updatedAt: 1000,
};

function makeTask(id: string): TaskView {
  return {
    id,
    kind: "skill",
    skillId: "ks.practice.generate",
    scopeKind: "course",
    scopeId: "c1",
    title: "Practice Generate",
    status: "running",
    totalSteps: 2,
    completedSteps: 0,
    progressPct: 0,
    actualPromptTokens: 0,
    actualCompletionTokens: 0,
    actualCostCny: 0,
    errorCode: null,
    errorMessage: null,
    artifactId: null,
    createdAt: 1000,
    updatedAt: 1000,
  };
}

describe("PracticePanel", () => {
  afterEach(async () => {
    clearMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    vi.restoreAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  const cold = {
    priority: 5, guidance: { action: "diagnose" }, distinctQuestions: 0,
    firstTryCorrect: 0, latestCorrect: 0, recommendation: null, strategy: null,
  };
  const repair = {
    priority: 0, guidance: { action: "contrast", missed: 2, sampled: 3 },
    distinctQuestions: 8, firstTryCorrect: 3, latestCorrect: 5,
    recommendation: { goal: "repair", difficulty: "basic", count: 3 },
    strategy: { method: "teachback", level: "basic", correct: 4, total: 4, windowDays: 14 },
  };
  const graph = {
    courseId: "c1", edges: [],
    nodes: [
      { id: "kp-2", title: "Determinants", importance: 5, masteryScore: 0, practiceInsight: cold },
      { id: "kp-1", title: "Eigenvalues", importance: 4, masteryScore: 0.5, practiceInsight: repair },
    ],
  };
  const topics = [...KPS, { ...KPS[0], id: "kp-2", title: "Determinants" }];
  const panel = <PracticePanel scopeKind="course" scopeId="c1" courseId="c1" materials={[MATERIAL]} />;

  it("visualizes strategy evidence and starts only matching bank questions, including secondary topics", async () => {
    const bank = [
      { ...Q_OBJ, id: "other", kpId: "kp-2", kpIds: ["kp-2"] },
      Q_SUBJ,
      { ...Q_OBJ, kpId: "kp-2", kpIds: ["kp-2", "kp-1"] },
    ];
    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return topics;
      if (cmd === "knowledge_graph_get") return graph;
      if (cmd === "questions_list") return bank;
      if (cmd === "question_get") return bank.find((q) => q.id === (args as { questionId: string }).questionId);
      if (cmd === "attempts_list") return [];
    });
    renderWithProviders(panel);
    const card = within(await screen.findByRole("region", { name: "学习策略" }));
    expect(card.getByText("Eigenvalues")).toBeVisible();
    expect(card.getByText(/最近 3 道不同题目中，有 2 道/)).toBeVisible();
    const first = card.getByRole("progressbar", { name: "首答正确" });
    expect(first).toHaveAttribute("aria-valuenow", "3");
    expect(first).toHaveAttribute("aria-valuemax", "8");
    expect(first.firstElementChild).toHaveStyle({ width: "37.5%" });
    expect(card.getByRole("progressbar", { name: "最近一次正确" })).toHaveAttribute("aria-valuenow", "5");
    expect(card.getByText(/近 14 天.*复述.*4\/4/)).toBeVisible();
    fireEvent.click(card.getByRole("button", { name: /练习题库中的 1 道题/ }));
    expect(await screen.findByTestId("quiz-question-q-obj")).toBeVisible();
    expect(screen.getByTestId("quiz-next-btn")).toBeDisabled();
  });

  it("applies a strategy only on request and keeps the manual settings available", async () => {
    const generated: PracticeGenerateRequest[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return topics;
      if (cmd === "knowledge_graph_get") return graph;
      if (cmd === "questions_list") return [];
      if (cmd === "practice_generate") {
        generated.push((args as { req: PracticeGenerateRequest }).req);
        return makeTask("strategy");
      }
    });
    renderWithProviders(panel);
    await screen.findByRole("region", { name: "学习策略" });
    fireEvent.click(screen.getByTestId("practice-tool-generate"));
    fireEvent.click(screen.getByTestId("practice-difficulty-challenge"));
    fireEvent.change(screen.getByLabelText("题目数量"), { target: { value: "9" } });
    fireEvent.click(screen.getByTestId("practice-tool-generate"));
    fireEvent.click(await screen.findByRole("button", { name: "填入出题建议" }));
    expect(screen.getByLabelText("题目数量")).toHaveValue(3);
    expect(screen.getByTestId("practice-difficulty-basic")).toHaveAttribute("aria-pressed", "true");
    expect(generated).toHaveLength(0);
    fireEvent.click(screen.getByTestId("practice-generate-btn"));
    await waitFor(() => expect(generated).toHaveLength(1));
    expect(generated[0]).toMatchObject({
      scopeKind: "course", scopeId: "c1", kpIds: ["kp-1"], difficulty: "basic", count: 3,
    });
    fireEvent.click(screen.getByRole("button", { name: "恢复手动设置" }));
    expect(screen.getByLabelText("题目数量")).toHaveValue(9);
    expect(screen.getByTestId("practice-difficulty-challenge")).toHaveAttribute("aria-pressed", "true");
  });

  it("refreshes the strategy after a graded quiz without replacing manual generation settings", async () => {
    let graded = false;
    const qc = createTestQueryClient();
    qc.setDefaultOptions({ queries: { staleTime: Infinity, retry: false } });
    mockIPC((cmd) => {
      if (cmd === "knowledge_points_list") return KPS;
      if (cmd === "questions_list") return [Q_OBJ];
      if (cmd === "knowledge_graph_get") {
        const insight = graded
          ? { ...cold, guidance: { action: "practice" }, distinctQuestions: 1, firstTryCorrect: 1, latestCorrect: 1 }
          : cold;
        return { ...graph, nodes: [{ ...graph.nodes[1], practiceInsight: insight }] };
      }
      if (cmd === "question_get") return Q_OBJ;
      if (cmd === "attempts_list") return [];
      if (cmd === "question_submit_attempt") {
        graded = true;
        return {
          id: "attempt", questionId: Q_OBJ.id, isCorrect: true, score: 1, maxScore: 1,
          feedback: "OK", gradingMode: "objective", rubricBreakdown: [],
        };
      }
    });
    render(<QueryClientProvider client={qc}><MemoryRouter>{panel}</MemoryRouter></QueryClientProvider>);
    await screen.findByRole("region", { name: "学习策略" });
    fireEvent.click(screen.getByTestId("practice-tool-generate"));
    fireEvent.change(screen.getByLabelText("题目数量"), { target: { value: "8" } });
    fireEvent.click(screen.getByTestId("practice-tool-generate"));
    fireEvent.click(await screen.findByRole("button", { name: "练习题库中的 1 道题" }));
    fireEvent.click((await screen.findAllByRole("radio"))[0]);
    fireEvent.click(screen.getByTestId("quiz-submit-btn"));
    expect(await screen.findByTestId("quiz-latest-result")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "返回题库" }));
    expect(await screen.findByRole("progressbar", { name: "首答正确" })).toHaveAttribute("aria-valuenow", "1");
    fireEvent.click(screen.getByRole("button", { name: "设为出题知识点" }));
    expect(screen.getByLabelText("题目数量")).toHaveValue(8);
  });

  it("blocks a stale strategy draft if the selected topic is removed before generation", async () => {
    const qc = createTestQueryClient();
    mockIPC((cmd) => {
      if (cmd === "knowledge_points_list") return topics;
      if (cmd === "knowledge_graph_get") return graph;
      if (cmd === "questions_list") return [];
    });
    render(<QueryClientProvider client={qc}><MemoryRouter>{panel}</MemoryRouter></QueryClientProvider>);
    fireEvent.click(await screen.findByRole("button", { name: "填入出题建议" }));
    await act(async () => {
      qc.setQueryData(["knowledgePoints", { courseId: "c1", materialId: null }], [topics[1]]);
    });
    await waitFor(() => expect(screen.getByTestId("practice-generate-btn")).toBeDisabled());
    expect(screen.getByText(/所选知识点已不可用/)).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "恢复手动设置" }));
    expect(screen.getByTestId("practice-generate-btn")).toBeEnabled();
  });

  it("scopes strategy to the selected topic and clears it on a scope switch without claiming a cold-start score", async () => {
    await i18n.changeLanguage("en-US");
    const queries: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return topics;
      if (cmd === "knowledge_graph_get") {
        queries.push(args);
        if ((args as { planId?: string }).planId) return { courseId: "", nodes: [], edges: [] };
        return graph;
      }
      if (cmd === "questions_list") return [];
    });
    const { rerender } = renderWithProviders(
      <PracticePanel scopeKind="material" scopeId="mat-1" materialId="mat-1"
        courseId="c1" materials={[MATERIAL]} initialKpId="kp-2" />,
    );
    const card = within(await screen.findByRole("region", { name: "Study strategy" }));
    expect(card.getByText("Determinants")).toBeVisible();
    expect(card.getByText(/Try one short question/)).toBeVisible();
    expect(card.queryByRole("progressbar")).toBeNull();
    expect(card.queryByText(/0%|4\/4|weak/i)).toBeNull();
    expect(queries).toEqual([{ materialId: "mat-1" }]);
    rerender(<PracticePanel scopeKind="plan" scopeId="p2" planId="p2" materials={[MATERIAL]} />);
    expect(screen.queryByRole("region", { name: "Study strategy" })).toBeNull();
    await waitFor(() => expect(queries).toEqual([{ materialId: "mat-1" }, { planId: "p2" }]));
  });

  it("generates tiered questions, imports exams via file/material, filters bank, and deletes questions", async () => {
    let bank = [Q_OBJ, Q_SUBJ];
    const genReqs: PracticeGenerateRequest[] = [];
    const importReqs: PracticeImportExamRequest[] = [];
    vi.mocked(open).mockResolvedValueOnce("C:\\exams\\midterm.pdf");

    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return KPS;
      if (cmd === "questions_list") {
        const f = args as { difficulty?: string | null; source?: string | null };
        return bank.filter((q) => {
          if (f.difficulty && q.difficulty !== f.difficulty) return false;
          if (f.source && q.source !== f.source) return false;
          return true;
        });
      }
      if (cmd === "practice_generate") {
        const { req } = args as { req: PracticeGenerateRequest };
        genReqs.push(req);
        return makeTask("t-gen-1");
      }
      if (cmd === "practice_import_exam") {
        const { req } = args as { req: PracticeImportExamRequest };
        importReqs.push(req);
        const res: ExamImportResult = {
          material: MATERIAL,
          task: makeTask("t-imp-1"),
          importedCount: 1,
          questions: [Q_SUBJ],
        };
        return res;
      }
      if (cmd === "question_delete") {
        const { questionId } = args as { questionId: string };
        bank = bank.filter((q) => q.id !== questionId);
        return undefined;
      }
      return undefined;
    });

    renderWithProviders(
      <PracticePanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[MATERIAL]}
      />,
      { route: "/courses/c1?tab=practice", path: "/courses/:courseId" },
    );

    expect(await screen.findByText("Trace of [[4,1],[2,3]]?")).toBeInTheDocument();
    expect(screen.getByText("Prove symmetric matrices have real eigenvalues.")).toBeInTheDocument();

    expect(screen.getByTestId("practice-generator-card")).not.toBeVisible();
    expect(screen.getByTestId("practice-start-quiz-btn")).toBeVisible();
    fireEvent.click(screen.getByTestId("practice-tool-generate"));
    expect(screen.getByTestId("practice-generator-card")).toBeVisible();
    // Generate challenge questions
    fireEvent.click(screen.getByTestId("practice-difficulty-challenge"));
    fireEvent.click(screen.getByTestId("practice-generate-btn"));
    await waitFor(() => expect(genReqs).toHaveLength(1));
    expect(genReqs[0].difficulty).toBe("challenge");
    expect(useTaskDrawerStore.getState().isOpen).toBe(true);

    fireEvent.click(screen.getByTestId("practice-tool-exam"));
    expect(screen.getByTestId("practice-generator-card")).not.toBeVisible();
    // Import exam via file picker
    fireEvent.click(screen.getByRole("button", { name: "选择文件" }));
    await waitFor(() =>
      expect(screen.getByDisplayValue("C:\\exams\\midterm.pdf")).toBeInTheDocument(),
    );
    fireEvent.click(screen.getByTestId("practice-import-exam-btn"));
    await waitFor(() => expect(importReqs).toHaveLength(1));
    expect(importReqs[0].filePath).toBe("C:\\exams\\midterm.pdf");
    expect(await screen.findByText(/已成功解析入库 1 道题目/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("practice-tool-generate"));
    expect(screen.getByTestId("practice-difficulty-challenge")).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByTestId("practice-tool-generate"));
    fireEvent.click(screen.getByTestId("practice-filters-toggle"));
    // Filter bank by difficulty=challenge
    fireEvent.change(screen.getByLabelText("全部难度"), { target: { value: "challenge" } });
    await waitFor(() =>
      expect(screen.queryByText("Trace of [[4,1],[2,3]]?")).not.toBeInTheDocument(),
    );

    // Delete Q_SUBJ
    const subjCard = await screen.findByTestId("question-card-q-subj");
    fireEvent.click(within(subjCard).getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.queryByTestId("question-card-q-subj")).not.toBeInTheDocument(),
    );
  });

  it("submits subjective answer with rubric breakdown and appeals grading preserving audit fields", async () => {
    const attemptsByQ: Record<string, AttemptView[]> = {
      "q-subj": [],
    };

    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return KPS;
      if (cmd === "questions_list") return [Q_SUBJ];
      if (cmd === "question_get") return Q_SUBJ;
      if (cmd === "attempts_list") {
        const { questionId } = args as { questionId: string };
        return attemptsByQ[questionId] ?? [];
      }
      if (cmd === "question_submit_attempt") {
        const { questionId, answerJson } = args as { questionId: string; answerJson: string };
        const att: AttemptView = {
          id: "att-1",
          questionId,
          answerJson,
          isCorrect: false,
          score: 0.4,
          maxScore: 1.0,
          feedback: "Missing Hermitian step.",
          gradingMode: "rubric",
          rubricBreakdown: [
            {
              criterion: "Conjugate inner product",
              maxPoints: 1.0,
              awardedPoints: 0.4,
              comment: "Incomplete",
            },
          ],
          mistakeId: "m-1",
          originalScore: null,
          originalFeedback: null,
          appealed: false,
          appealReason: null,
          appealedScore: null,
          appealedFeedback: null,
          appealedAt: null,
          createdAt: 1000,
          updatedAt: 1000,
        };
        attemptsByQ[questionId] = [att];
        return att;
      }
      if (cmd === "attempt_appeal") {
        const { attemptId, reason } = args as { attemptId: string; reason: string };
        const cur = attemptsByQ["q-subj"].find((a) => a.id === attemptId)!;
        const updated: AttemptView = {
          ...cur,
          originalScore: 0.4,
          originalFeedback: "Missing Hermitian step.",
          appealed: true,
          appealReason: reason,
          appealedScore: 1.0,
          appealedFeedback: "Equivalent real matrix proof accepted.",
          appealedAt: 2000,
          score: 1.0,
          feedback: "Equivalent real matrix proof accepted.",
          isCorrect: true,
          updatedAt: 2000,
        };
        attemptsByQ["q-subj"] = [updated];
        return updated;
      }
      return undefined;
    });

    renderWithProviders(
      <PracticePanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[MATERIAL]}
      />,
      { route: "/courses/c1?tab=practice", path: "/courses/:courseId" },
    );

    fireEvent.click(await screen.findByTestId("question-solve-q-subj"));
    expect(await screen.findByTestId("practice-quiz-runner")).toBeInTheDocument();

    const textarea = await screen.findByPlaceholderText(/请输入你的答案/);
    fireEvent.change(textarea, { target: { value: "By inner product symmetry..." } });
    fireEvent.click(screen.getByTestId("quiz-submit-btn"));

    const result = await screen.findByTestId("quiz-latest-result");
    expect(result).toHaveTextContent("已自动记入错题集");
    expect(result).toHaveTextContent("Conjugate inner product");
    expect(result).toHaveTextContent("Missing Hermitian step.");

    // Appeal grading
    fireEvent.click(await screen.findByTestId("attempt-appeal-btn-att-1"));
    const appealBox = screen.getByPlaceholderText(/说明你的等价推导过程/);
    fireEvent.change(appealBox, { target: { value: "Real symmetric matrix satisfies A^T = A." } });
    fireEvent.click(screen.getByTestId("attempt-appeal-submit-att-1"));

    const appealPanel = await screen.findByTestId("attempt-appeal-result-att-1");
    expect(appealPanel).toHaveTextContent("复评得分：1 / 1");
    expect(appealPanel).toHaveTextContent("Equivalent real matrix proof accepted.");
    expect(screen.getByTestId("attempt-card-att-1")).toHaveTextContent("初始得分: 0.4 / 1");
  });

  it("navigates Next and Previous freely after clicking Solve on a middle question", async () => {
    const Q1: QuestionView = {
      ...Q_OBJ,
      id: "q1",
      stem: "Question One Stem",
    };
    const Q2: QuestionView = {
      ...Q_OBJ,
      id: "q2",
      stem: "Question Two Stem",
    };
    const Q3: QuestionView = {
      ...Q_OBJ,
      id: "q3",
      stem: "Question Three Stem",
    };
    const all = [Q1, Q2, Q3];

    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return KPS;
      if (cmd === "questions_list") return all;
      if (cmd === "question_get") {
        const { questionId } = args as { questionId: string };
        return all.find((q) => q.id === questionId) ?? null;
      }
      if (cmd === "attempts_list") return [];
      return undefined;
    });

    renderWithProviders(
      <PracticePanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[MATERIAL]}
      />,
      { route: "/courses/c1?tab=practice", path: "/courses/:courseId" },
    );

    fireEvent.click(await screen.findByTestId("question-solve-q2"));
    expect(await screen.findByTestId("quiz-question-q2")).toBeInTheDocument();
    expect(screen.getByText("Question Two Stem")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "下一题" }));
    expect(await screen.findByTestId("quiz-question-q3")).toBeInTheDocument();
    expect(screen.getByText("Question Three Stem")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "上一题" }));
    expect(await screen.findByTestId("quiz-question-q2")).toBeInTheDocument();
    expect(screen.getByText("Question Two Stem")).toBeInTheDocument();
  });

  it("reconciles stale activeQuizIds and initialQuestionId after Back-to-Bank and deletion", async () => {
    const Q1: QuestionView = { ...Q_OBJ, id: "q1", stem: "Question One Stem" };
    const Q2: QuestionView = { ...Q_OBJ, id: "q2", stem: "Question Two Stem" };
    const Q3: QuestionView = { ...Q_OBJ, id: "q3", stem: "Question Three Stem" };
    let bank = [Q1, Q2, Q3];

    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return KPS;
      if (cmd === "questions_list") return bank;
      if (cmd === "question_get") {
        const { questionId } = args as { questionId: string };
        const found = bank.find((q) => q.id === questionId);
        if (!found) throw new Error(`Question not found: ${questionId}`);
        return found;
      }
      if (cmd === "question_delete") {
        const { questionId } = args as { questionId: string };
        bank = bank.filter((q) => q.id !== questionId);
        return undefined;
      }
      if (cmd === "attempts_list") return [];
      return undefined;
    });

    renderWithProviders(
      <PracticePanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[MATERIAL]}
      />,
      { route: "/courses/c1?tab=practice", path: "/courses/:courseId" },
    );

    // Solve q2 -> back to bank -> delete q2 -> click practice-start-quiz-btn
    fireEvent.click(await screen.findByTestId("question-solve-q2"));
    expect(await screen.findByTestId("quiz-question-q2")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "返回题库" }));
    const q2Card = await screen.findByTestId("question-card-q2");
    fireEvent.click(within(q2Card).getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.queryByTestId("question-card-q2")).not.toBeInTheDocument(),
    );

    fireEvent.click(screen.getByTestId("practice-start-quiz-btn"));
    expect(await screen.findByTestId("quiz-question-q1")).toBeInTheDocument();
    expect(screen.queryByText(/Question not found/i)).not.toBeInTheDocument();

    // Return to bank and delete remaining questions -> practice-start-quiz-btn must disable
    fireEvent.click(screen.getByRole("button", { name: "返回题库" }));
    fireEvent.click(within(await screen.findByTestId("question-card-q1")).getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.queryByTestId("question-card-q1")).not.toBeInTheDocument(),
    );
    fireEvent.click(within(await screen.findByTestId("question-card-q3")).getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.queryByTestId("question-card-q3")).not.toBeInTheDocument(),
    );
    expect(screen.getByTestId("practice-start-quiz-btn")).toBeDisabled();
  });

  it("keeps current question on questionIds reference update without snapping back to initialQuestionId", async () => {
    const Q1: QuestionView = { ...Q_OBJ, id: "q1", stem: "Question One Stem" };
    const Q2: QuestionView = { ...Q_OBJ, id: "q2", stem: "Question Two Stem" };
    const Q3: QuestionView = { ...Q_OBJ, id: "q3", stem: "Question Three Stem" };
    const Q4: QuestionView = { ...Q_OBJ, id: "q4", stem: "Question Four Stem" };
    const all = [Q1, Q2, Q3, Q4];

    mockIPC((cmd, args) => {
      if (cmd === "question_get") {
        const { questionId } = args as { questionId: string };
        return all.find((q) => q.id === questionId) ?? null;
      }
      if (cmd === "attempts_list") return [];
      return undefined;
    });

    const kpById = new Map(KPS.map((kp) => [kp.id, kp]));
    const qc = createTestQueryClient();
    const { rerender } = render(
      <QuizRunner
        questionIds={["q1", "q2", "q3", "q4"]}
        initialQuestionId="q2"
        kpById={kpById}
        onBackToBank={() => {}}
      />,
      {
        wrapper: ({ children }) => (
          <QueryClientProvider client={qc}>
            <MemoryRouter>{children}</MemoryRouter>
          </QueryClientProvider>
        ),
      },
    );

    expect(await screen.findByTestId("quiz-question-q2")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "下一题" }));
    expect(await screen.findByTestId("quiz-question-q3")).toBeInTheDocument();

    // Rerender with a new questionIds reference dropping q4 -> must stay on q3
    rerender(
      <QuizRunner
        questionIds={["q1", "q2", "q3"]}
        initialQuestionId="q2"
        kpById={kpById}
        onBackToBank={() => {}}
      />,
    );

    expect(await screen.findByTestId("quiz-question-q3")).toBeInTheDocument();
    expect(screen.queryByTestId("quiz-question-q2")).not.toBeInTheDocument();
    expect(screen.getByText("第 3 / 3 题")).toBeInTheDocument();

    // Shrink again dropping q3 -> must clamp cleanly to q1
    rerender(
      <QuizRunner
        questionIds={["q1", "q2"]}
        initialQuestionId="q2"
        kpById={kpById}
        onBackToBank={() => {}}
      />,
    );

    expect(await screen.findByTestId("quiz-question-q1")).toBeInTheDocument();
    expect(screen.getByText("第 1 / 2 题")).toBeInTheDocument();
  });

  it("renders KaTeX formulas in choice options without duplicate A. A. prefixes and passes subjectProfile", async () => {
    const mathQ: QuestionView = {
      ...Q_OBJ,
      id: "q-math-opt",
      kind: "single_choice",
      stem: "基2 FFT要求点数 $N$ 满足什么条件？",
      options: ["A. $N$ 为任意正整数", "B. $N$ 为2的整数次幂"],
      answerKey: "B",
      explanation: "因为 $N=2^M$。",
    };
    const genReqs: PracticeGenerateRequest[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return KPS;
      if (cmd === "questions_list") return [mathQ];
      if (cmd === "question_get") return mathQ;
      if (cmd === "attempts_list") return [];
      if (cmd === "practice_generate") {
        genReqs.push((args as { req: PracticeGenerateRequest }).req);
        return makeTask("t-subj");
      }
      return undefined;
    });

    const { container } = renderWithProviders(
      <PracticePanel scopeKind="course" scopeId="c1" courseId="c1" materials={[MATERIAL]} />,
      { route: "/courses/c1?tab=practice", path: "/courses/:courseId" },
    );

    fireEvent.click(screen.getByTestId("practice-tool-generate"));
    fireEvent.click(screen.getByText(/高级设置/));
    fireEvent.change(await screen.findByTestId("practice-subject-profile-select"), {
      target: { value: "humanities" },
    });
    fireEvent.click(screen.getByTestId("practice-generate-btn"));
    await waitFor(() => expect(genReqs).toHaveLength(1));
    expect(genReqs[0].subjectProfile).toBe("humanities");

    fireEvent.click(await screen.findByTestId("question-solve-q-math-opt"));
    const qCard = await screen.findByTestId("quiz-question-q-math-opt");
    expect(qCard.textContent).not.toContain("A. A.");
    expect(qCard.textContent).not.toContain("$N$");
    expect(container.querySelectorAll(".katex").length).toBeGreaterThanOrEqual(3);
  });

  it("localizes True/False options while submitting canonical values and displays QuestionBank delete errors", async () => {
    const tfQuestion: QuestionView = {
      ...Q_OBJ,
      id: "q-tf",
      kind: "tf",
      stem: "Is every orthogonal matrix invertible?",
      options: [],
      answerKey: "True",
    };
    const submittedAnswers: string[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return KPS;
      if (cmd === "questions_list") return [tfQuestion];
      if (cmd === "question_get") return tfQuestion;
      if (cmd === "attempts_list") return [];
      if (cmd === "question_submit_attempt") {
        const { answerJson } = args as { answerJson: string };
        submittedAnswers.push(answerJson);
        return {
          id: "att-tf",
          questionId: "q-tf",
          answerJson,
          isCorrect: true,
          score: 1,
          maxScore: 1,
          feedback: "Correct",
          gradingMode: "objective",
          rubricBreakdown: [],
          mistakeId: null,
          originalScore: null,
          originalFeedback: null,
          appealed: false,
          appealReason: null,
          appealedScore: null,
          appealedFeedback: null,
          appealedAt: null,
          createdAt: 1000,
          updatedAt: 1000,
        };
      }
      if (cmd === "question_delete") {
        throw { code: "db", message: "cannot delete question" };
      }
      return undefined;
    });

    renderWithProviders(
      <PracticePanel scopeKind="course" scopeId="c1" courseId="c1" materials={[MATERIAL]} />,
      { route: "/courses/c1?tab=practice", path: "/courses/:courseId" },
    );

    const card = await screen.findByTestId("question-card-q-tf");
    fireEvent.click(within(card).getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    expect(await screen.findByRole("alert")).toHaveTextContent("cannot delete question");

    fireEvent.click(screen.getByTestId("question-solve-q-tf"));
    const runner = await screen.findByTestId("practice-quiz-runner");
    expect(await within(runner).findByText("正确")).toBeInTheDocument();
    expect(within(runner).getByText("错误")).toBeInTheDocument();
    expect(within(runner).queryByText("True")).toBeNull();

    fireEvent.click(within(runner).getByText("正确"));
    fireEvent.click(screen.getByTestId("quiz-submit-btn"));
    await waitFor(() => expect(submittedAnswers).toHaveLength(1));
    expect(JSON.parse(submittedAnswers[0])).toEqual({ selected: "True" });
  });

  it("ignores stale submitMutation and appealMutation completions after navigating to next question", async () => {
    const Q1: QuestionView = {
      ...Q_SUBJ,
      id: "q-race-1",
      stem: "Race Question 1",
      answerKey: "Q1 Reference Answer",
    };
    const Q2: QuestionView = {
      ...Q_SUBJ,
      id: "q-race-2",
      stem: "Race Question 2",
      answerKey: "Q2 Reference Answer",
    };
    const all = [Q1, Q2];
    const attemptsByQ: Record<string, AttemptView[]> = {
      "q-race-1": [
        {
          id: "att-existing-1",
          questionId: "q-race-1",
          answerJson: JSON.stringify({ text: "prior" }),
          isCorrect: false,
          score: 0.2,
          maxScore: 1.0,
          feedback: "Prior feedback",
          gradingMode: "rubric",
          rubricBreakdown: [],
          mistakeId: null,
          originalScore: null,
          originalFeedback: null,
          appealed: false,
          appealReason: null,
          appealedScore: null,
          appealedFeedback: null,
          appealedAt: null,
          createdAt: 900,
          updatedAt: 900,
        },
      ],
      "q-race-2": [],
    };

    let resolveSubmit!: (att: AttemptView) => void;
    let resolveAppeal!: (att: AttemptView) => void;

    mockIPC((cmd, args) => {
      if (cmd === "question_get") {
        const { questionId } = args as { questionId: string };
        return all.find((q) => q.id === questionId) ?? null;
      }
      if (cmd === "attempts_list") {
        const { questionId } = args as { questionId: string };
        return attemptsByQ[questionId] ?? [];
      }
      if (cmd === "question_submit_attempt") {
        return new Promise<AttemptView>((res) => {
          resolveSubmit = res;
        });
      }
      if (cmd === "attempt_appeal") {
        return new Promise<AttemptView>((res) => {
          resolveAppeal = res;
        });
      }
      return undefined;
    });

    const kpById = new Map(KPS.map((kp) => [kp.id, kp]));
    renderWithProviders(
      <QuizRunner questionIds={["q-race-1", "q-race-2"]} kpById={kpById} onBackToBank={() => {}} />,
    );

    expect(await screen.findByTestId("quiz-question-q-race-1")).toBeInTheDocument();
    const textarea = await screen.findByPlaceholderText(/请输入你的答案/);
    fireEvent.change(textarea, { target: { value: "Slow Q1 answer" } });
    fireEvent.click(screen.getByTestId("quiz-submit-btn"));

    // Start slow appeal on existing Q1 attempt too
    fireEvent.click(await screen.findByTestId("attempt-appeal-btn-att-existing-1"));
    const appealBox = screen.getByPlaceholderText(/说明你的等价推导过程/);
    fireEvent.change(appealBox, { target: { value: "Slow Q1 appeal" } });
    fireEvent.click(screen.getByTestId("attempt-appeal-submit-att-existing-1"));

    // Navigate to Q2 before either mutation resolves
    fireEvent.click(screen.getByRole("button", { name: "下一题" }));
    expect(await screen.findByTestId("quiz-question-q-race-2")).toBeInTheDocument();
    expect(screen.getByTestId("quiz-submit-btn")).toBeDisabled();

    // Resolve both Q1 mutations while user is on Q2
    await act(async () => {
      resolveSubmit({
        id: "att-stale-1",
        questionId: "q-race-1",
        answerJson: JSON.stringify({ text: "Slow Q1 answer" }),
        isCorrect: false,
        score: 0.3,
        maxScore: 1.0,
        feedback: "STALE_Q1_FEEDBACK_ON_Q2",
        gradingMode: "rubric",
        rubricBreakdown: [],
        mistakeId: null,
        originalScore: null,
        originalFeedback: null,
        appealed: false,
        appealReason: null,
        appealedScore: null,
        appealedFeedback: null,
        appealedAt: null,
        createdAt: 1000,
        updatedAt: 1000,
      });
      resolveAppeal({
        ...attemptsByQ["q-race-1"][0],
        appealed: true,
        appealReason: "Slow Q1 appeal",
        appealedScore: 1.0,
        appealedFeedback: "STALE_Q1_APPEAL_ON_Q2",
        score: 1.0,
        isCorrect: true,
        updatedAt: 1100,
      });
    });

    expect(screen.queryByTestId("quiz-latest-result")).not.toBeInTheDocument();
    expect(screen.queryByText("STALE_Q1_FEEDBACK_ON_Q2")).not.toBeInTheDocument();
    expect(screen.queryByText("STALE_Q1_APPEAL_ON_Q2")).not.toBeInTheDocument();
  });

  it("preserves E. coli, C. elegans, e.g., H.264, and A.I. options without false prefix truncation", async () => {
    const academicOptions = [
      "E. coli",
      "e.g. bacteriophage lambda",
      "C. elegans",
      "H.264",
      "A.I.",
    ];
    expect(stripRedundantOptionPrefix("E. coli", "A", academicOptions)).toBe("E. coli");
    expect(stripRedundantOptionPrefix("e.g. bacteriophage lambda", "B", academicOptions)).toBe(
      "e.g. bacteriophage lambda",
    );
    expect(stripRedundantOptionPrefix("C. elegans", "C", academicOptions)).toBe("C. elegans");
    expect(stripRedundantOptionPrefix("H.264", "D", academicOptions)).toBe("H.264");
    expect(stripRedundantOptionPrefix("A.I.", "E", academicOptions)).toBe("A.I.");
    expect(stripRedundantOptionPrefix("e.g. model", "E")).toBe("e.g. model");
    expect(stripRedundantOptionPrefix("A.I. agent", "A")).toBe("A.I. agent");
    expect(stripRedundantOptionPrefix("H.264 codec", "H")).toBe("H.264 codec");

    const prefixedAcademic = [
      "A. E. coli",
      "B. C. elegans",
      "C. e.g. yeast",
      "D. H.264",
      "E. A.I.",
    ];
    expect(stripRedundantOptionPrefix(prefixedAcademic[0], "A", prefixedAcademic)).toBe("E. coli");
    expect(stripRedundantOptionPrefix(prefixedAcademic[1], "B", prefixedAcademic)).toBe(
      "C. elegans",
    );
    expect(stripRedundantOptionPrefix(prefixedAcademic[2], "C", prefixedAcademic)).toBe(
      "e.g. yeast",
    );
    expect(stripRedundantOptionPrefix(prefixedAcademic[3], "D", prefixedAcademic)).toBe("H.264");
    expect(stripRedundantOptionPrefix(prefixedAcademic[4], "E", prefixedAcademic)).toBe("A.I.");

    const bioQ: QuestionView = {
      ...Q_OBJ,
      id: "q-bio-course",
      kind: "single_choice",
      stem: "Which model organism or standard fits?",
      options: academicOptions,
      answerKey: "E. coli",
    };

    mockIPC((cmd) => {
      if (cmd === "question_get") return bioQ;
      if (cmd === "attempts_list") return [];
      return undefined;
    });

    renderWithProviders(
      <QuizRunner questionIds={["q-bio-course"]} kpById={new Map()} onBackToBank={() => {}} />,
    );

    const card = await screen.findByTestId("quiz-question-q-bio-course");
    expect(within(card).getByText("E. coli")).toBeInTheDocument();
    expect(within(card).getByText("e.g. bacteriophage lambda")).toBeInTheDocument();
    expect(within(card).getByText("C. elegans")).toBeInTheDocument();
    expect(within(card).getByText("H.264")).toBeInTheDocument();
    expect(within(card).getByText("A.I.")).toBeInTheDocument();
  });

  it("enforces conflict-free learningShortcuts guardrails for modifiers, IME, editable elements, interactive controls, and open modals", () => {
    const plainEvent = new KeyboardEvent("keydown", { key: "1", bubbles: true, cancelable: true });
    expect(isShortcutBlocked(plainEvent)).toBe(false);

    const prevented = new KeyboardEvent("keydown", { key: "1", cancelable: true });
    prevented.preventDefault();
    expect(isShortcutBlocked(prevented)).toBe(true);

    expect(isShortcutBlocked(new KeyboardEvent("keydown", { key: "1", ctrlKey: true }))).toBe(true);
    expect(isShortcutBlocked(new KeyboardEvent("keydown", { key: "1", metaKey: true }))).toBe(true);
    expect(isShortcutBlocked(new KeyboardEvent("keydown", { key: "1", altKey: true }))).toBe(true);
    expect(
      isShortcutBlocked(new KeyboardEvent("keydown", { key: "Enter", isComposing: true })),
    ).toBe(true);
    const ime229 = new KeyboardEvent("keydown", { key: "Process" });
    Object.defineProperty(ime229, "keyCode", { value: 229 });
    expect(isShortcutBlocked(ime229)).toBe(true);

    const selectEl = document.createElement("select");
    const editableDiv = document.createElement("div");
    editableDiv.setAttribute("contenteditable", "true");
    document.body.append(selectEl, editableDiv);
    expect(isEditableTarget(selectEl)).toBe(true);
    expect(isEditableTarget(editableDiv)).toBe(true);

    const summaryEl = document.createElement("summary");
    const roleBtn = document.createElement("div");
    roleBtn.setAttribute("role", "button");
    document.body.append(summaryEl, roleBtn);
    expect(isInteractiveControlTarget(summaryEl)).toBe(true);
    expect(isInteractiveControlTarget(roleBtn)).toBe(true);
    expect(isInteractiveControlTarget(document.createElement("div"))).toBe(false);

    const modal = document.createElement("div");
    modal.setAttribute("role", "dialog");
    modal.setAttribute("aria-modal", "true");
    document.body.appendChild(modal);
    expect(isShortcutBlocked(new KeyboardEvent("keydown", { key: "1" }))).toBe(true);
    expect(
      isShortcutBlocked(new KeyboardEvent("keydown", { key: "1" }), { allowInModal: true }),
    ).toBe(false);

    selectEl.remove();
    editableDiv.remove();
    summaryEl.remove();
    roleBtn.remove();
    modal.remove();
  });

  it("supports single-choice, multi-choice, and TF keyboard selection, Enter submit-then-advance, bracket/arrow navigation, and <kbd> hints", async () => {
    const qSingle: QuestionView = {
      ...Q_OBJ,
      id: "q-kb-single",
      kind: "single_choice",
      stem: "Single choice shortcut stem",
      options: ["Alpha", "Beta", "Gamma", "Delta"],
      answerKey: "Beta",
    };
    const qMulti: QuestionView = {
      ...Q_OBJ,
      id: "q-kb-multi",
      kind: "multi_choice",
      stem: "Multi choice shortcut stem",
      options: ["OptOne", "OptTwo", "OptThree"],
      answerKey: "OptOne,OptThree",
    };
    const qTf: QuestionView = {
      ...Q_OBJ,
      id: "q-kb-tf",
      kind: "tf",
      stem: "True/False shortcut stem",
      options: [],
      answerKey: "False",
    };
    const allQuestions = [qSingle, qMulti, qTf];
    const submissions: Array<{ questionId: string; parsed: unknown }> = [];

    mockIPC((cmd, args) => {
      if (cmd === "question_get") {
        const { questionId } = args as { questionId: string };
        return allQuestions.find((q) => q.id === questionId) ?? null;
      }
      if (cmd === "attempts_list") return [];
      if (cmd === "question_submit_attempt") {
        const { questionId, answerJson } = args as { questionId: string; answerJson: string };
        submissions.push({ questionId, parsed: JSON.parse(answerJson) });
        return {
          id: `att-${submissions.length}`,
          questionId,
          answerJson,
          isCorrect: true,
          score: 1,
          maxScore: 1,
          feedback: "Correct",
          gradingMode: "objective",
          rubricBreakdown: [],
          mistakeId: null,
          originalScore: null,
          originalFeedback: null,
          appealed: false,
          appealReason: null,
          appealedScore: null,
          appealedFeedback: null,
          appealedAt: null,
          createdAt: 1000,
          updatedAt: 1000,
        } satisfies AttemptView;
      }
      return undefined;
    });

    renderWithProviders(
      <QuizRunner
        questionIds={["q-kb-single", "q-kb-multi", "q-kb-tf"]}
        kpById={new Map()}
        onBackToBank={() => {}}
      />,
    );

    const singleCard = await screen.findByTestId("quiz-question-q-kb-single");
    // Verify <kbd aria-hidden="true"> keycaps on prev, next, submit, and options
    const prevBtn = screen.getByTestId("quiz-prev-btn");
    const nextBtn = screen.getByTestId("quiz-next-btn");
    const submitBtn = screen.getByTestId("quiz-submit-btn");
    expect(within(prevBtn).getByText("←")).toHaveAttribute("aria-hidden", "true");
    expect(within(nextBtn).getByText("→")).toHaveAttribute("aria-hidden", "true");
    expect(within(submitBtn).getByText("Enter")).toHaveAttribute("aria-hidden", "true");
    expect(singleCard.querySelectorAll('kbd[aria-hidden="true"]').length).toBeGreaterThanOrEqual(4);

    // Enter before selecting an answer does nothing
    fireEvent.keyDown(window, { key: "Enter" });
    expect(submissions).toHaveLength(0);

    // Press "1" -> selects Alpha, then "b" -> switches to Beta; out-of-range "9" is ignored
    fireEvent.keyDown(window, { key: "1" });
    const radios = within(singleCard).getAllByRole("radio") as HTMLInputElement[];
    expect(radios[0].checked).toBe(true);
    fireEvent.keyDown(window, { key: "b" });
    expect(radios[1].checked).toBe(true);
    fireEvent.keyDown(window, { key: "9" });
    expect(radios[1].checked).toBe(true);

    // First Enter submits Beta; second Enter advances to q-kb-multi without re-submitting
    fireEvent.keyDown(window, { key: "Enter" });
    await screen.findByTestId("quiz-latest-result");
    expect(submissions).toEqual([{ questionId: "q-kb-single", parsed: { selected: "Beta" } }]);

    fireEvent.keyDown(window, { key: "Enter" });
    const multiCard = await screen.findByTestId("quiz-question-q-kb-multi");
    expect(submissions).toHaveLength(1);

    // Multi-choice toggle via "1", "2", "C", then untoggle "2" via "B"
    fireEvent.keyDown(window, { key: "1" });
    fireEvent.keyDown(window, { key: "2" });
    fireEvent.keyDown(window, { key: "C" });
    fireEvent.keyDown(window, { key: "B" });
    const checkboxes = within(multiCard).getAllByRole("checkbox") as HTMLInputElement[];
    expect(checkboxes[0].checked).toBe(true);
    expect(checkboxes[1].checked).toBe(false);
    expect(checkboxes[2].checked).toBe(true);

    // Submit multi-choice via Enter, then advance via "]" (and test "[" / ArrowLeft / ArrowRight)
    fireEvent.keyDown(window, { key: "Enter" });
    await screen.findByTestId("quiz-latest-result");
    expect(submissions[1]).toEqual({
      questionId: "q-kb-multi",
      parsed: { selected: ["OptOne", "OptThree"] },
    });

    fireEvent.keyDown(window, { key: "[" });
    await screen.findByTestId("quiz-question-q-kb-single");
    fireEvent.keyDown(window, { key: "ArrowRight" });
    await screen.findByTestId("quiz-question-q-kb-multi");
    fireEvent.keyDown(window, { key: "]" });
    const tfCard = await screen.findByTestId("quiz-question-q-kb-tf");

    // TF shortcuts: "t" selects True, "F" selects False (not option index 5!)
    const tfRadios = within(tfCard).getAllByRole("radio") as HTMLInputElement[];
    fireEvent.keyDown(window, { key: "t" });
    expect(tfRadios[0].checked).toBe(true);
    fireEvent.keyDown(window, { key: "F" });
    expect(tfRadios[1].checked).toBe(true);

    fireEvent.keyDown(window, { key: "Enter" });
    await screen.findByTestId("quiz-latest-result");
    expect(submissions[2]).toEqual({ questionId: "q-kb-tf", parsed: { selected: "False" } });

    // ArrowLeft returns to q-kb-multi
    fireEvent.keyDown(window, { key: "ArrowLeft" });
    await screen.findByTestId("quiz-question-q-kb-multi");
  });

  it("supports Ctrl/Cmd+Enter on subjective & fill-blank inputs, blocks appeal textarea & modal focus, and invalidates planSchedule + homeDashboardSummary", async () => {
    const qFill: QuestionView = {
      ...Q_OBJ,
      id: "q-kb-fill",
      kind: "fill_blank",
      stem: "Rank of identity matrix I_4 is ___.",
      options: [],
      answerKey: "4",
    };
    const qSubj: QuestionView = {
      ...Q_SUBJ,
      id: "q-kb-subj",
    };
    const allQuestions = [qFill, qSubj];
    const attemptsByQ: Record<string, AttemptView[]> = { "q-kb-fill": [], "q-kb-subj": [] };
    const submittedPayloads: Array<{ questionId: string; answerJson: string }> = [];
    const appealedPayloads: Array<{ attemptId: string; reason: string }> = [];

    mockIPC((cmd, args) => {
      if (cmd === "question_get") {
        const { questionId } = args as { questionId: string };
        return allQuestions.find((q) => q.id === questionId) ?? null;
      }
      if (cmd === "attempts_list") {
        const { questionId } = args as { questionId: string };
        return attemptsByQ[questionId] ?? [];
      }
      if (cmd === "question_submit_attempt") {
        const payload = args as { questionId: string; answerJson: string };
        submittedPayloads.push(payload);
        const att: AttemptView = {
          id: `att-${submittedPayloads.length}`,
          questionId: payload.questionId,
          answerJson: payload.answerJson,
          isCorrect: false,
          score: 0.5,
          maxScore: 1,
          feedback: "Partial credit",
          gradingMode: payload.questionId === "q-kb-fill" ? "objective" : "rubric",
          rubricBreakdown: [],
          mistakeId: "m-kb-1",
          originalScore: null,
          originalFeedback: null,
          appealed: false,
          appealReason: null,
          appealedScore: null,
          appealedFeedback: null,
          appealedAt: null,
          createdAt: 1000,
          updatedAt: 1000,
        };
        attemptsByQ[payload.questionId] = [att];
        return att;
      }
      if (cmd === "attempt_appeal") {
        const payload = args as { attemptId: string; reason: string };
        appealedPayloads.push(payload);
        const existing = attemptsByQ["q-kb-subj"][0]!;
        const updated: AttemptView = {
          ...existing,
          appealed: true,
          appealReason: payload.reason,
          appealedScore: 1,
          appealedFeedback: "Accepted",
          score: 1,
          isCorrect: true,
          updatedAt: 2000,
        };
        attemptsByQ["q-kb-subj"] = [updated];
        return updated;
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    const { rerender } = render(
      <div>
        <QuizRunner
          key="runner"
          questionIds={["q-kb-fill", "q-kb-subj"]}
          kpById={new Map()}
          onBackToBank={() => {}}
        />
      </div>,
      {
        wrapper: ({ children }) => (
          <QueryClientProvider client={qc}>
            <MemoryRouter>{children}</MemoryRouter>
          </QueryClientProvider>
        ),
      },
    );

    await screen.findByTestId("quiz-question-q-kb-fill");
    expect(within(screen.getByTestId("quiz-submit-btn")).getByText("Ctrl+Enter")).toHaveAttribute(
      "aria-hidden",
      "true",
    );

    const fillInput = screen.getByPlaceholderText(/请输入你的答案/);
    fillInput.focus();
    fireEvent.change(fillInput, { target: { value: "4" } });

    // Bracket/arrow navigation must NOT fire while fill_blank input is focused
    fireEvent.keyDown(fillInput, { key: "]" });
    fireEvent.keyDown(fillInput, { key: "ArrowRight" });
    expect(screen.getByTestId("quiz-question-q-kb-fill")).toBeInTheDocument();

    // IME composition Enter must NOT submit fill_blank
    fireEvent.keyDown(fillInput, { key: "Enter", isComposing: true });
    expect(submittedPayloads).toHaveLength(0);

    // Non-IME plain Enter submits fill_blank and invalidates closed-loop caches
    invalidateSpy.mockClear();
    fireEvent.keyDown(fillInput, { key: "Enter" });
    await screen.findByTestId("quiz-latest-result");
    expect(submittedPayloads).toHaveLength(1);
    expect(JSON.parse(submittedPayloads[0].answerJson)).toEqual({ text: "4" });

    let invalidatedRoots = invalidateSpy.mock.calls.map(
      ([opts]) => (opts as { queryKey?: unknown[] })?.queryKey?.[0],
    );
    expect(invalidatedRoots).toEqual(
      expect.arrayContaining([
        "attempts",
        "prereqCheck",
        "mistakes",
        "knowledgeGraph",
        "todayTasks",
        "planSchedule",
        "homeDashboardSummary",
      ]),
    );

    // Blur input and advance to subjective question via "]"
    fillInput.blur();
    fireEvent.keyDown(window, { key: "]" });
    await screen.findByTestId("quiz-question-q-kb-subj");

    const subjTextarea = screen.getByPlaceholderText(/请输入你的答案/);
    subjTextarea.focus();
    fireEvent.change(subjTextarea, { target: { value: "Spectral theorem proof" } });

    // Plain Enter inside subjective Textarea must NOT submit
    fireEvent.keyDown(subjTextarea, { key: "Enter" });
    expect(submittedPayloads).toHaveLength(1);

    // Open modal blocks Ctrl+Enter & global navigation
    rerender(
      <div>
        <div role="dialog" aria-modal="true" data-testid="quiz-blocking-modal" />
        <QuizRunner
          key="runner"
          questionIds={["q-kb-fill", "q-kb-subj"]}
          kpById={new Map()}
          onBackToBank={() => {}}
        />
      </div>,
    );
    fireEvent.keyDown(subjTextarea, { key: "Enter", ctrlKey: true });
    subjTextarea.blur();
    fireEvent.keyDown(window, { key: "[" });
    expect(submittedPayloads).toHaveLength(1);
    expect(screen.getByTestId("quiz-question-q-kb-subj")).toBeInTheDocument();

    // Close modal -> Ctrl+Enter inside subjective Textarea submits!
    rerender(
      <div>
        <QuizRunner
          key="runner"
          questionIds={["q-kb-fill", "q-kb-subj"]}
          kpById={new Map()}
          onBackToBank={() => {}}
        />
      </div>,
    );
    const activeSubjTextarea = screen.getByPlaceholderText(/请输入你的答案/);
    fireEvent.keyDown(activeSubjTextarea, { key: "Enter", ctrlKey: true });
    await screen.findByTestId("quiz-latest-result");
    expect(submittedPayloads).toHaveLength(2);
    expect(JSON.parse(submittedPayloads[1].answerJson)).toEqual({
      text: "Spectral theorem proof",
    });

    // Open appeal box -> pressing Enter or Ctrl+Enter inside appeal Textarea must NOT submit a 3rd quiz attempt!
    fireEvent.click(await screen.findByTestId("attempt-appeal-btn-att-2"));
    const appealTextarea = screen.getByPlaceholderText(/说明你的等价推导过程/);
    appealTextarea.focus();
    fireEvent.change(appealTextarea, { target: { value: "Appeal via conjugate transpose" } });
    fireEvent.keyDown(appealTextarea, { key: "Enter" });
    fireEvent.keyDown(appealTextarea, { key: "Enter", ctrlKey: true });
    fireEvent.keyDown(appealTextarea, { key: "[" });
    expect(submittedPayloads).toHaveLength(2);
    expect(screen.getByTestId("quiz-question-q-kb-subj")).toBeInTheDocument();

    // Submitting appeal invalidates planSchedule + homeDashboardSummary as well
    invalidateSpy.mockClear();
    fireEvent.click(screen.getByTestId("attempt-appeal-submit-att-2"));
    await waitFor(() => expect(appealedPayloads).toHaveLength(1));
    await screen.findByTestId("attempt-appeal-result-att-2");

    invalidatedRoots = invalidateSpy.mock.calls.map(
      ([opts]) => (opts as { queryKey?: unknown[] })?.queryKey?.[0],
    );
    expect(invalidatedRoots).toEqual(
      expect.arrayContaining([
        "attempts",
        "prereqCheck",
        "mistakes",
        "knowledgeGraph",
        "todayTasks",
        "planSchedule",
        "homeDashboardSummary",
      ]),
    );
  });
});
