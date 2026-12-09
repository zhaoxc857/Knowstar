import { useRef } from "react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { KnowledgePointsPanel } from "@/components/KnowledgePointsPanel";
import { SelectionActionMenu } from "@/components/SelectionActionMenu";
import { QuizRunner } from "@/features/practice/QuizRunner";
import type {
  AgentSessionSendInput,
  AgentSessionSnapshot,
  AgentSessionStartInput,
} from "@/lib/agentIpc";
import type { KnowledgePointView, QuestionView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { SpecializedAgentModal } from "./SpecializedAgentModal";

function makeSnapshot(
  overrides: Partial<AgentSessionSnapshot> = {},
): AgentSessionSnapshot {
  return {
    session: {
      id: "sess_agent_1",
      title: "Socratic Coach: Eigenvalues",
      scopeType: "course",
      scopeId: "c1",
      materialId: "m1",
      kpId: "kp_1",
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-01-01T00:00:00.000Z",
      updatedAt: "2026-01-01T00:00:00.000Z",
    },
    agentId: "socratic-coach",
    agentName: "苏格拉底引导教练",
    messages: [
      {
        id: "m_open",
        sessionId: "sess_agent_1",
        role: "assistant",
        content: "先别急着看答案：对于 $Av = \\lambda v$，为什么要求特征向量 $v \\ne 0$？",
        citations: [],
        citationsJson: "[]",
        contextSnippet: null,
        tokenIn: 20,
        tokenOut: 15,
        createdAt: "2026-01-01T00:00:01.000Z",
      },
    ],
    phase: "diagnose",
    phaseTitle: "诊断卡点与前置知识",
    hintLevel: 0,
    maxHintLevel: 4,
    turnCount: 0,
    completed: false,
    revealUnlocked: false,
    canUnlockReveal: false,
    toolEvents: [],
    summary: null,
    ...overrides,
  };
}

describe("SpecializedAgentModal & Learning Agent Contextual Triggers", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
  });

  it("renders Socratic Coach 4-tier hint ladder, gates reveal until L3, and displays tool pills & completion debrief", async () => {
    const startInputs: AgentSessionStartInput[] = [];
    const sendInputs: AgentSessionSendInput[] = [];
    const onCompleted = vi.fn();

    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startInputs.push(input);
        return makeSnapshot();
      }
      if (cmd === "agent_session_send") {
        const input = (args as { input: AgentSessionSendInput }).input;
        sendInputs.push(input);
        if (input.requestReveal) {
          return makeSnapshot({
            phase: "verify_transfer",
            phaseTitle: "迁移验证与脚手架记录",
            hintLevel: 4,
            turnCount: 4,
            revealUnlocked: true,
            canUnlockReveal: false,
            completed: true,
            toolEvents: [
              {
                toolName: "log_scaffolding_session",
                summary: "已记录脚手架学习证据（最新掌握度 68%）",
                isError: false,
              },
              {
                toolName: "queue_variant_drill",
                summary: "已安排变式迁移巩固练习",
                isError: false,
              },
            ],
            summary: "已记录脚手架学习证据（最新掌握度 68%） · 已安排变式迁移巩固练习",
            messages: [
              ...makeSnapshot().messages,
              {
                id: "m_u_reveal",
                sessionId: "sess_agent_1",
                role: "user",
                content: input.content,
                citations: [],
                citationsJson: null,
                contextSnippet: null,
                tokenIn: 0,
                tokenOut: 0,
                createdAt: "2026-01-01T00:00:02.000Z",
              },
              {
                id: "m_a_reveal",
                sessionId: "sess_agent_1",
                role: "assistant",
                content: "定点揭示：因为 $(A - \\lambda I)v = 0$ 有非零解当且仅当 $\\det(A - \\lambda I) = 0$。",
                citations: [],
                citationsJson: "[]",
                contextSnippet: null,
                tokenIn: 30,
                tokenOut: 25,
                createdAt: "2026-01-01T00:00:03.000Z",
              },
            ],
          });
        }
        return makeSnapshot({
          phase: "hint_tier_3",
          phaseTitle: "三阶提示：类比微例与骨架",
          hintLevel: 3,
          turnCount: 3,
          revealUnlocked: false,
          canUnlockReveal: true,
          messages: [
            ...makeSnapshot().messages,
            {
              id: "m_u1",
              sessionId: "sess_agent_1",
              role: "user",
              content: input.content,
              citations: [],
              citationsJson: null,
              contextSnippet: null,
              tokenIn: 0,
              tokenOut: 0,
              createdAt: "2026-01-01T00:00:02.000Z",
            },
            {
              id: "m_a1",
              sessionId: "sess_agent_1",
              role: "assistant",
              content: "如果 $v = 0$，那么任何标量 $\\lambda$ 都满足 $A\\cdot 0 = \\lambda\\cdot 0$。",
              citations: [],
              citationsJson: "[]",
              contextSnippet: null,
              tokenIn: 25,
              tokenOut: 20,
              createdAt: "2026-01-01T00:00:03.000Z",
            },
          ],
        });
      }
      return undefined;
    });

    renderWithProviders(
      <SpecializedAgentModal
        isOpen
        onClose={vi.fn()}
        agentId="socratic-coach"
        questionId="q_1"
        kpId="kp_1"
        learnerDraft="因为零向量没有方向？"
        onCompleted={onCompleted}
      />,
    );

    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    await waitFor(() => expect(startInputs).toHaveLength(1));
    expect(startInputs[0].agentId).toBe("socratic-coach");
    expect(startInputs[0].questionId).toBe("q_1");
    expect(startInputs[0].learnerDraft).toBe("因为零向量没有方向？");

    // Hint ladder rendered & reveal button initially locked (disabled)
    expect(screen.getByTestId("socratic-hint-ladder")).toBeInTheDocument();
    const unlockBtn = screen.getByTestId("socratic-unlock-reveal-btn");
    expect(unlockBtn).toBeDisabled();

    // Send a learner reasoning turn -> backend returns L3 with canUnlockReveal=true
    fireEvent.change(screen.getByTestId("agent-modal-input"), {
      target: { value: "我觉得零向量的话方程总是成立" },
    });
    fireEvent.click(screen.getByTestId("agent-modal-send-btn"));

    await waitFor(() => expect(sendInputs).toHaveLength(1));
    await waitFor(() => expect(screen.getByTestId("socratic-unlock-reveal-btn")).toBeEnabled());
    expect(screen.getByTestId("hint-tier-step-3")).toHaveAttribute("data-active", "true");

    // Click explicit "Unlock Final Answer" -> passes requestReveal=true -> completes with tool pills
    fireEvent.click(screen.getByTestId("socratic-unlock-reveal-btn"));
    await waitFor(() => expect(sendInputs).toHaveLength(2));
    expect(sendInputs[1].requestReveal).toBe(true);

    expect(await screen.findByTestId("agent-completed-banner")).toBeInTheDocument();
    expect(screen.getByTestId("agent-tool-pill-log_scaffolding_session")).toBeInTheDocument();
    expect(screen.getByTestId("agent-tool-pill-queue_variant_drill")).toBeInTheDocument();
    expect(onCompleted).toHaveBeenCalledTimes(1);
  });

  it("opens Socratic Coach from QuizRunner before submission with questionId and learner draft", async () => {
    const q: QuestionView = {
      id: "q_socratic",
      courseId: "c1",
      materialId: "m1",
      sectionId: "s1",
      kpId: "kp_1",
      kpIds: ["kp_1"],
      source: "ai",
      kind: "short_answer",
      difficulty: "intermediate",
      stem: "Explain why $A^T A$ is positive semidefinite.",
      options: [],
      answerKey: "Because x^T A^T A x = ||Ax||^2 >= 0",
      rubric: null,
      explanation: null,
      tags: [],
      sourceTaskId: null,
      createdAt: 1000,
      updatedAt: 1000,
    };
    const startCalls: AgentSessionStartInput[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "question_get") return q;
      if (cmd === "attempts_list") return [];
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startCalls.push(input);
        return makeSnapshot({
          session: { ...makeSnapshot().session, id: "sess_quiz" },
        });
      }
      return undefined;
    });

    renderWithProviders(
      <QuizRunner questionIds={["q_socratic"]} kpById={new Map()} onBackToBank={vi.fn()} />,
    );

    expect(await screen.findByTestId("quiz-question-q_socratic")).toBeInTheDocument();
    const textarea = screen.getByPlaceholderText(/输入你的答案|Enter your answer/);
    fireEvent.change(textarea, { target: { value: "Maybe eigenvalues are real?" } });

    fireEvent.click(screen.getByTestId("quiz-socratic-hint-btn"));
    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    await waitFor(() => expect(startCalls).toHaveLength(1));
    expect(startCalls[0].agentId).toBe("socratic-coach");
    expect(startCalls[0].questionId).toBe("q_socratic");
    expect(startCalls[0].learnerDraft).toBe("Maybe eigenvalues are real?");
  });

  it("opens Feynman Examiner from KnowledgePointsPanel and invokes onRefresh on completion", async () => {
    const kp: KnowledgePointView = {
      id: "kp_svd",
      courseId: "c1",
      materialId: "m1",
      sectionId: "s1",
      title: "Singular Value Decomposition",
      summary: "Factorization A = U Sigma V^T.",
      difficulty: 3,
      importance: 5,
      tags: ["svd"],
      chunkIds: ["ck_1"],
      prereqIds: [],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const onRefresh = vi.fn();
    const startCalls: AgentSessionStartInput[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return [kp];
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startCalls.push(input);
        return makeSnapshot({
          agentId: "feynman-examiner",
          agentName: "费曼互教考官",
          phase: "elicit_explanation",
          phaseTitle: "引导费曼复述",
          hintLevel: 0,
          maxHintLevel: 0,
          turnCount: 1,
        });
      }
      if (cmd === "agent_session_send") {
        return makeSnapshot({
          agentId: "feynman-examiner",
          agentName: "费曼互教考官",
          phase: "debrief",
          phaseTitle: "结构化反馈与补盲总结",
          hintLevel: 0,
          maxHintLevel: 0,
          turnCount: 2,
          completed: true,
          toolEvents: [
            {
              toolName: "record_teachback_evidence",
              summary: "已记录费曼互教证据（最新掌握度 82%）",
              isError: false,
            },
            {
              toolName: "create_gap_flashcards",
              summary: "已生成 2 张补盲闪卡",
              isError: false,
            },
          ],
          summary: "已记录费曼互教证据（最新掌握度 82%） · 已生成 2 张补盲闪卡",
        });
      }
      return undefined;
    });

    renderWithProviders(<KnowledgePointsPanel courseId="c1" onRefresh={onRefresh} />);

    expect(await screen.findByText("Singular Value Decomposition")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("kp-feynman-btn-kp_svd"));

    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    await waitFor(() => expect(startCalls).toHaveLength(1));
    expect(startCalls[0].agentId).toBe("feynman-examiner");
    expect(startCalls[0].kpId).toBe("kp_svd");

    // Click Finish & Grade Teach-Back
    fireEvent.click(await screen.findByTestId("feynman-finish-audit-btn"));
    expect(await screen.findByTestId("agent-completed-banner")).toBeInTheDocument();
    expect(screen.getByTestId("agent-tool-pill-record_teachback_evidence")).toBeInTheDocument();
    expect(screen.getByTestId("agent-tool-pill-create_gap_flashcards")).toBeInTheDocument();
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it("opens Socratic Coach no-spoiler walkthrough from SelectionActionMenu", async () => {
    const startCalls: AgentSessionStartInput[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        startCalls.push((args as { input: AgentSessionStartInput }).input);
        return makeSnapshot();
      }
      return undefined;
    });

    function Harness() {
      const ref = useRef<HTMLDivElement | null>(null);
      return (
        <div>
          <div ref={ref} data-testid="sel-region">
            Cayley-Hamilton theorem states every square matrix satisfies its own characteristic equation.
          </div>
          <SelectionActionMenu containerRef={ref} onAction={vi.fn()} />
        </div>
      );
    }

    renderWithProviders(<Harness />);
    const region = screen.getByTestId("sel-region");
    const textNode = region.firstChild!;
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, 23);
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
    fireEvent.click(screen.getByTestId("selection-action-socratic-walkthrough"));

    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    await waitFor(() => expect(startCalls).toHaveLength(1));
    expect(startCalls[0].agentId).toBe("socratic-coach");
    expect(startCalls[0].selectedText).toBe("Cayley-Hamilton theorem");
  });
});
