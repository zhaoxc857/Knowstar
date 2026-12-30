import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { FlashcardQuickModal } from "@/components/FlashcardQuickModal";
import { ArtifactsPanel } from "@/components/ArtifactsPanel";
import { ArtifactDetailPage } from "@/features/artifacts/ArtifactDetailPage";
import { PracticePanel } from "@/features/practice/PracticePanel";
import { TransferChallengeCard } from "@/features/practice/TransferChallengeCard";
import i18n from "@/i18n";
import type {
  ArtifactDetail,
  ArtifactSummary,
  ExamImportResult,
  FlashcardView,
  Material,
  PracticeImportExamRequest,
  QuestionView,
  RunSkillRequest,
  SkillView,
  TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { createTestQueryClient } from "@/test/testUtils";

const READY_MATERIAL: Material = {
  id: "mat-tc-1",
  courseId: "c1",
  kind: "pdf",
  title: "SpectralTheory.pdf",
  filePath: "/docs/spectral.pdf",
  sha256: "sha-tc-1",
  pageCount: 28,
  parseStatus: "ready",
  lang: "en",
  visionUsed: false,
  visionSkippedReason: null,
  warnings: [],
  createdAt: 1000,
  updatedAt: 1000,
};

const PARSING_MATERIAL: Material = {
  ...READY_MATERIAL,
  id: "mat-parsing",
  parseStatus: "parsing",
};

const CUSTOM_PRACTICE_ADDON: SkillView = {
  id: "custom.practice-rubric",
  version: "1.0.0",
  source: "custom",
  stage: "practice",
  scope: ["course", "plan", "material"],
  name: {
    "zh-CN": "严谨证明陷阱强化",
    "en-US": "Rigorous Proof Trap Addon",
  },
  description: {
    "zh-CN": "强化正交与谱分解边界条件考查",
    "en-US": "Emphasize orthogonality boundary traps",
  },
  params: {},
  enabled: true,
  outputType: "document",
  attribution: null,
};

const TRANSFER_ARTIFACT_SUMMARY: ArtifactSummary = {
  id: "art-tc-1",
  courseId: "c1",
  materialId: null,
  planId: null,
  taskId: "task-tc-1",
  skillId: "ks.practice.transfer-challenge",
  stage: "practice",
  outputType: "document",
  title: "特征值与奇异值跨节迁移挑战",
  outLang: "zh-CN",
  detailTier: "deep",
  createdAt: 1_700_000_000_000,
  updatedAt: 1_700_000_000_000,
};

const OTHER_PRACTICE_ARTIFACT: ArtifactSummary = {
  ...TRANSFER_ARTIFACT_SUMMARY,
  id: "art-other-1",
  skillId: "ks.practice.generate",
  title: "普通题库生成记录",
};

function makeTransferTask(id = "task-tc-new"): TaskView {
  return {
    id,
    kind: "skill",
    skillId: "ks.practice.transfer-challenge",
    scopeKind: "course",
    scopeId: "c1",
    title: "跨知识点迁移与找错挑战",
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
    createdAt: 2000,
    updatedAt: 2000,
  };
}

function makeAgentSessionSnapshot(agentId = "feynman-examiner") {
  return {
    session: {
      id: "sess-feynman-def-1",
      title: "迁移答辩：特征值与奇异值",
      scopeType: "course",
      scopeId: "c1",
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-01-01T00:00:00.000Z",
      updatedAt: "2026-01-01T00:00:00.000Z",
    },
    agentId,
    agentName: "费曼口头答辩考官",
    messages: [
      {
        id: "msg-def-1",
        sessionId: "sess-feynman-def-1",
        role: "assistant",
        content: "请指出第 3 步推导中隐含的正交假设漏洞。",
        citations: [],
        citationsJson: "[]",
        contextSnippet: null,
        tokenIn: 40,
        tokenOut: 24,
        createdAt: "2026-01-01T00:00:01.000Z",
      },
    ],
    phase: "elicit_explanation",
    phaseTitle: "迁移找错阐述",
    hintLevel: 0,
    maxHintLevel: 0,
    turnCount: 1,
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
    defenseMode: true,
  };
}

describe("TransferChallengeCard, ArtifactDetailPage Defense & Workspace Cache/Keyboard Loop", () => {
  afterEach(async () => {
    cleanup();
    clearMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    vi.restoreAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("disables generation and renders readiness hint when 0 ready materials exist", async () => {
    mockIPC((cmd) => {
      if (cmd === "artifacts_list") return [];
      if (cmd === "skill_list") return [];
      return undefined;
    });

    const qc = createTestQueryClient();
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <TransferChallengeCard
            scopeKind="course"
            scopeId="c1"
            courseId="c1"
            materials={[PARSING_MATERIAL]}
          />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    expect(await screen.findByTestId("transfer-challenge-no-ready-materials")).toBeInTheDocument();
    expect(screen.getByTestId("practice-transfer-challenge-btn")).toBeDisabled();
    expect(await screen.findByTestId("transfer-challenge-empty")).toBeInTheDocument();
  });

  it("invokes task_start_skill with detail, customPrompt, and addonSkillIds, upserts tasks, invalidates Home, and opens TaskDrawer", async () => {
    const startedReqs: RunSkillRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "artifacts_list") return [];
      if (cmd === "skill_list") return [CUSTOM_PRACTICE_ADDON];
      if (cmd === "task_start_skill") {
        const { req } = args as { req: RunSkillRequest };
        startedReqs.push(req);
        return makeTransferTask("task-tc-deep-1");
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    qc.setDefaultOptions({ queries: { retry: false, gcTime: 60_000 } });
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <TransferChallengeCard
            scopeKind="course"
            scopeId="c1"
            courseId="c1"
            materials={[READY_MATERIAL]}
          />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    // Select addon skill chip
    const addonChip = await screen.findByTestId("skill-addon-chip-custom.practice-rubric");
    fireEvent.click(addonChip);
    expect(addonChip).toHaveAttribute("aria-pressed", "true");

    // Select "deep" detail tier and enter custom prompt
    fireEvent.click(screen.getByTestId("transfer-challenge-detail-deep"));
    fireEvent.change(screen.getByTestId("transfer-challenge-prompt-input"), {
      target: { value: "  串联特征值与 SVD，埋入非对称矩阵正交对角化陷阱  " },
    });

    const startBtn = screen.getByTestId("practice-transfer-challenge-btn");
    expect(startBtn).toBeEnabled();
    fireEvent.click(startBtn);

    await waitFor(() => expect(startedReqs).toHaveLength(1));
    expect(startedReqs[0]).toMatchObject({
      skillId: "ks.practice.transfer-challenge",
      scopeKind: "course",
      scopeId: "c1",
      detail: "deep",
      outLang: "zh-CN",
      customPrompt: "串联特征值与 SVD，埋入非对称矩阵正交对角化陷阱",
      addonSkillIds: ["custom.practice-rubric"],
    });

    await waitFor(() => {
      expect(useTaskDrawerStore.getState().isOpen).toBe(true);
      expect(useTaskDrawerStore.getState().selectedTaskId).toBe("task-tc-deep-1");
    });

    const cachedTasks = qc.getQueryData<TaskView[]>(["tasks"]);
    expect(cachedTasks?.some((item) => item.id === "task-tc-deep-1")).toBe(true);

    const invalidatedKeys = invalidateSpy.mock.calls.map((c) => c[0]?.queryKey);
    expect(invalidatedKeys).toContainEqual(["tasks"]);
    expect(invalidatedKeys).toContainEqual(["homeDashboardSummary"]);
  });

  it.each([
    ["# Challenge\nCheck step 3.", "\n:::question\nstem: Explain\nanswer: SECRET\n:::"],
    ["# Challenge\nCompare two cases.", "\n> ~~~ks-question\n> answer: SECRET\n> ~~~"],
    ["# Spot the Flaw Challenge\nStep 3 assumes A^T A = A A^T. ".repeat(80), ""],
  ])("opens a transfer defense with only the challenge and links to the full artifact (%#)", async (visible, card) => {
    const longContent = visible + card;
    const agentStarts: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "artifacts_list") {
        return [TRANSFER_ARTIFACT_SUMMARY, OTHER_PRACTICE_ARTIFACT];
      }
      if (cmd === "skill_list") return [];
      if (cmd === "artifact_get") {
        const detail: ArtifactDetail = {
          summary: TRANSFER_ARTIFACT_SUMMARY,
          contentMd: longContent,
          sectionIds: [],
          citations: {},
          metadataJson: "{}",
        };
        return detail;
      }
      if (cmd === "agent_session_start") {
        const { input } = args as { input: Record<string, unknown> };
        agentStarts.push(input);
        return makeAgentSessionSnapshot();
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/courses/c1?tab=practice"]}>
          <Routes>
            <Route
              path="/courses/:courseId"
              element={
                <TransferChallengeCard
                  scopeKind="course"
                  scopeId="c1"
                  courseId="c1"
                  materials={[READY_MATERIAL]}
                />
              }
            />
            <Route
              path="/artifacts/:artifactId"
              element={<div data-testid="artifact-dest-page">Artifact View</div>}
            />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const item = await screen.findByTestId("transfer-challenge-item-art-tc-1");
    expect(item).toHaveTextContent("特征值与奇异值跨节迁移挑战");
    expect(item).toHaveTextContent("深入");
    expect(screen.queryByTestId("transfer-challenge-item-art-other-1")).not.toBeInTheDocument();

    const openLink = screen.getByTestId("transfer-challenge-open-art-tc-1");
    expect(openLink).toHaveAttribute("href", "/artifacts/art-tc-1");

    // Launch Feynman Transfer Defense directly from the inline card
    fireEvent.click(screen.getByTestId("transfer-challenge-defend-art-tc-1"));

    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    expect(await screen.findByTestId("feynman-defense-mode-badge")).toBeInTheDocument();
    await waitFor(() => expect(agentStarts).toHaveLength(1));
    expect(agentStarts[0]).toMatchObject({
      agentId: "feynman-examiner",
      defenseMode: true,
      scopeKind: "course",
      scopeId: "c1",
      transferContext: visible.slice(0, 2400).trim(),
    });
    expect(screen.getByTestId("specialized-agent-modal")).not.toHaveTextContent("SECRET");

    // Close modal and verify Open Challenge link navigates cleanly
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByTestId("specialized-agent-modal")).not.toBeInTheDocument(),
    );
    fireEvent.click(openLink);
    expect(await screen.findByTestId("artifact-dest-page")).toBeInTheDocument();
  });

  it("renders artifact-transfer-defense-btn on ArtifactDetailPage for transfer-challenge artifacts and invalidates Home on delete", async () => {
    const longContent = `${"## Transfer Case & Flawed Proof\nNon-normal matrix trap. ".repeat(70)}`;
    const agentStarts: Array<Record<string, unknown>> = [];
    let deletedId: string | null = null;

    mockIPC((cmd, args) => {
      if (cmd === "artifact_get") {
        const detail: ArtifactDetail = {
          summary: TRANSFER_ARTIFACT_SUMMARY,
          contentMd: longContent,
          sectionIds: [],
          citations: {},
          metadataJson: "{}",
        };
        return detail;
      }
      if (cmd === "agent_session_start") {
        const { input } = args as { input: Record<string, unknown> };
        agentStarts.push(input);
        return makeAgentSessionSnapshot();
      }
      if (cmd === "artifact_delete") {
        const { artifactId } = args as { artifactId: string };
        deletedId = artifactId;
        return undefined;
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    qc.setDefaultOptions({ queries: { retry: false, gcTime: 60_000 } });
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/artifacts/art-tc-1"]}>
          <Routes>
            <Route path="/artifacts/:artifactId" element={<ArtifactDetailPage />} />
            <Route path="/courses/:courseId" element={<div data-testid="course-fallback" />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const defendBtn = await screen.findByTestId("artifact-transfer-defense-btn");
    fireEvent.click(defendBtn);

    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    await waitFor(() => expect(agentStarts).toHaveLength(1));
    expect(agentStarts[0]).toMatchObject({
      agentId: "feynman-examiner",
      defenseMode: true,
      scopeKind: "course",
      scopeId: "c1",
      transferContext: longContent.slice(0, 2400),
    });
    expect((agentStarts[0].transferContext as string).length).toBe(2400);

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(screen.queryByTestId("specialized-agent-modal")).not.toBeInTheDocument(),
    );

    // Delete artifact and verify closed-loop invalidation includes homeDashboardSummary
    invalidateSpy.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));

    await waitFor(() => expect(deletedId).toBe("art-tc-1"));
    const keys = invalidateSpy.mock.calls.map((c) => c[0]?.queryKey);
    expect(keys).toContainEqual(["artifacts"]);
    expect(keys).toContainEqual(["homeDashboardSummary"]);
  });

  it("wires closed-loop cache invalidations on PracticePanel exam import and question deletion", async () => {
    const question: QuestionView = {
      id: "q-bank-1",
      courseId: "c1",
      materialId: "mat-tc-1",
      sectionId: null,
      kpId: null,
      kpIds: [],
      source: "exam_import",
      kind: "single_choice",
      difficulty: "basic",
      stem: "Rank of identity matrix I_3?",
      options: ["3", "2", "1", "0"],
      answerKey: "3",
      rubric: null,
      explanation: null,
      tags: [],
      sourceTaskId: null,
      createdAt: 1000,
      updatedAt: 1000,
    };
    let bank = [question];

    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return [];
      if (cmd === "questions_list") return bank;
      if (cmd === "practice_import_exam") {
        const { req } = args as { req: PracticeImportExamRequest };
        expect(req.planId).toBe("plan-1");
        const res: ExamImportResult = {
          material: READY_MATERIAL,
          task: makeTransferTask("task-imp-plan"),
          importedCount: 1,
          questions: [question],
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

    const qc = createTestQueryClient();
    qc.setDefaultOptions({ queries: { retry: false, gcTime: 60_000 } });
    qc.setQueryData(["question", "q-bank-1"], question);
    qc.setQueryData(["attempts", "q-bank-1"], []);
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");
    const removeSpy = vi.spyOn(qc, "removeQueries");

    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/plans/plan-1?tab=practice"]}>
          <PracticePanel
            scopeKind="plan"
            scopeId="plan-1"
            planId="plan-1"
            materials={[READY_MATERIAL]}
          />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    fireEvent.click(screen.getByTestId("practice-tool-transfer"));
    expect(await screen.findByTestId("practice-transfer-challenge-card")).toBeVisible();
    fireEvent.click(screen.getByTestId("practice-tool-exam"));
    expect(await screen.findByTestId("question-card-q-bank-1")).toBeInTheDocument();

    // 1. Exam import invalidates questions, materials, tasks, plans, and homeDashboardSummary
    const fileInput = within(screen.getByTestId("practice-exam-import-card")).getByRole("textbox");
    fireEvent.change(fileInput, { target: { value: "C:\\exams\\final.pdf" } });
    invalidateSpy.mockClear();
    fireEvent.click(screen.getByTestId("practice-import-exam-btn"));

    await screen.findByText(/已成功解析入库 1 道题目/);
    const importKeys = invalidateSpy.mock.calls.map((c) => c[0]?.queryKey);
    expect(importKeys).toContainEqual(["questions"]);
    expect(importKeys).toContainEqual(["materials"]);
    expect(importKeys).toContainEqual(["tasks"]);
    expect(importKeys).toContainEqual(["plans"]);
    expect(importKeys).toContainEqual(["homeDashboardSummary"]);

    // 2. Question delete removes stale detail/attempts and invalidates questions, knowledgeGraph, prereqCheck, mistakes, homeDashboardSummary
    invalidateSpy.mockClear();
    removeSpy.mockClear();
    const card = screen.getByTestId("question-card-q-bank-1");
    fireEvent.click(within(card).getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));

    await waitFor(() =>
      expect(screen.queryByTestId("question-card-q-bank-1")).not.toBeInTheDocument(),
    );
    const removedKeys = removeSpy.mock.calls.map((c) => c[0]?.queryKey);
    expect(removedKeys).toContainEqual(["question", "q-bank-1"]);
    expect(removedKeys).toContainEqual(["attempts", "q-bank-1"]);

    const deleteKeys = invalidateSpy.mock.calls.map((c) => c[0]?.queryKey);
    expect(deleteKeys).toContainEqual(["questions"]);
    expect(deleteKeys).toContainEqual(["knowledgeGraph"]);
    expect(deleteKeys).toContainEqual(["prereqCheck"]);
    expect(deleteKeys).toContainEqual(["mistakes"]);
    expect(deleteKeys).toContainEqual(["homeDashboardSummary"]);
  });

  it("supports Ctrl+Enter and Cmd+Enter quick-save in FlashcardQuickModal with IME guard, <kbd> hint, and Home cache sync", async () => {
    const createdPayloads: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "flashcard_create") {
        const { input } = args as { input: Record<string, unknown> };
        createdPayloads.push(input);
        const card: FlashcardView = {
          id: `fc-${createdPayloads.length}`,
          courseId: "c1",
          kpId: null,
          kpTitle: null,
          front: String(input.front ?? ""),
          back: String(input.back ?? ""),
          tags: [],
          sourceTaskId: null,
          createdAt: 1000,
          updatedAt: 1000,
        };
        return card;
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    qc.setDefaultOptions({ queries: { retry: false, gcTime: 60_000 } });
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <FlashcardQuickModal
            isOpen
            onClose={vi.fn()}
            courseId="c1"
            initialFront="Spectral Theorem"
            initialBack=""
          />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const saveBtn = await screen.findByTestId("flashcard-save-btn");
    const kbd = within(saveBtn).getByTestId("flashcard-quick-save-kbd");
    expect(kbd).toHaveAttribute("aria-hidden", "true");
    expect(kbd).toHaveTextContent("Ctrl+Enter");

    const frontInput = screen.getByTestId("flashcard-front-input");
    const backInput = screen.getByTestId("flashcard-back-input");

    // Disabled when back is empty -> Ctrl+Enter must NOT fire mutation
    fireEvent.keyDown(frontInput, { key: "Enter", ctrlKey: true });
    expect(createdPayloads).toHaveLength(0);

    // Fill back, test IME composition guard (keyCode 229 / isComposing) -> must NOT submit
    fireEvent.change(backInput, {
      target: { value: "Real symmetric matrices are orthogonally diagonalizable." },
    });
    fireEvent.keyDown(backInput, { key: "Enter", ctrlKey: true, isComposing: true, keyCode: 229 });
    expect(createdPayloads).toHaveLength(0);

    // Ctrl+Enter in Front textarea submits cleanly and invalidates homeDashboardSummary
    invalidateSpy.mockClear();
    fireEvent.keyDown(frontInput, { key: "Enter", ctrlKey: true });
    await waitFor(() => expect(createdPayloads).toHaveLength(1));
    expect(await screen.findByTestId("flashcard-quick-success")).toBeInTheDocument();

    const fcKeys = invalidateSpy.mock.calls.map((c) => c[0]?.queryKey);
    expect(fcKeys).toContainEqual(["flashcards"]);
    expect(fcKeys).toContainEqual(["reviewDueCards"]);
    expect(fcKeys).toContainEqual(["knowledgeGraph"]);
    expect(fcKeys).toContainEqual(["homeDashboardSummary"]);

    // Edit back text (resets savedCard) and press Cmd+Enter (metaKey) in Back textarea
    fireEvent.change(backInput, {
      target: { value: "A = Q Lambda Q^T with orthogonal Q." },
    });
    fireEvent.keyDown(backInput, { key: "Enter", metaKey: true });
    await waitFor(() => expect(createdPayloads).toHaveLength(2));
    expect(createdPayloads[1].back).toBe("A = Q Lambda Q^T with orthogonal Q.");
  });

  it("invalidates homeDashboardSummary when deleting an artifact from ArtifactsPanel", async () => {
    let items: ArtifactSummary[] = [TRANSFER_ARTIFACT_SUMMARY];

    mockIPC((cmd, args) => {
      if (cmd === "artifacts_list") return [...items];
      if (cmd === "artifact_delete") {
        const { artifactId } = args as { artifactId: string };
        items = items.filter((a) => a.id !== artifactId);
        return undefined;
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter>
          <ArtifactsPanel courseId="c1" />
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const card = await screen.findByTestId("artifact-card-art-tc-1");
    invalidateSpy.mockClear();
    fireEvent.click(within(card).getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));

    await waitFor(() =>
      expect(screen.queryByTestId("artifact-card-art-tc-1")).not.toBeInTheDocument(),
    );

    const keys = invalidateSpy.mock.calls.map((c) => c[0]?.queryKey);
    expect(keys).toContainEqual(["artifacts"]);
    expect(keys).toContainEqual(["homeDashboardSummary"]);
  });
});
