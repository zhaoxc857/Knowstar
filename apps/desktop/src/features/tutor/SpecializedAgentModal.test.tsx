import { StrictMode, useRef, useState } from "react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route, useLocation } from "react-router";
import { KnowledgePointsPanel } from "@/components/KnowledgePointsPanel";
import { SelectionActionMenu } from "@/components/SelectionActionMenu";
import { QuizRunner } from "@/features/practice/QuizRunner";
import {
  dispatchAgentStreamEvent,
  type AgentSessionSendInput,
  type AgentSessionSnapshot,
  type AgentSessionStartInput,
} from "@/lib/agentIpc";
import { api, type KnowledgePointView, type QuestionView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { SpecializedAgentModal } from "./SpecializedAgentModal";
import { TutorCoach } from "./TutorCoach";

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

  it("opens exactly once, freezes the model and target, and can start fresh after resuming", async () => {
    const calls: AgentSessionStartInput[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        calls.push((args as { input: AgentSessionStartInput }).input);
        return makeSnapshot({ turnCount: calls.length === 1 ? 2 : 0 });
      }
    });
    const coach = (id: string) => <StrictMode>
      <TutorCoach agentId="socratic-coach" selectedText={id} scopeKind="material" scopeId={id}
        model={{ providerId: "test", model: id }} onClose={vi.fn()} />
    </StrictMode>;
    const { rerender } = renderWithProviders(coach("before"));
    const restart = await screen.findByTestId("agent-fresh-start");
    rerender(coach("after"));
    expect(calls).toHaveLength(1);
    expect(calls[0]).toMatchObject({ selectedText: "before", modelId: "before", resumeExisting: true });
    fireEvent.click(restart);
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(calls[1]).toMatchObject({ selectedText: "before", modelId: "before", scopeId: "before" });
    expect(calls[1].resumeExisting).toBeFalsy();
    expect(screen.queryByTestId("agent-fresh-start")).toBeNull();
  });

  it("filters a plan through its graph before starting, and never widens an empty scope", async () => {
    const calls: AgentSessionStartInput[] = [];
    const graph = vi.fn(() => ({ nodes: [{ id: "p1", title: "Amplifier" }, { id: "p2", title: "Transistor" }] }));
    mockIPC((cmd, args) => {
      if (cmd === "knowledge_graph_get") {
        expect(args).toMatchObject({ planId: "test-plan" });
        return graph();
      }
      if (cmd === "agent_session_start") {
        calls.push((args as { input: AgentSessionStartInput }).input);
        return makeSnapshot();
      }
    });
    const { unmount } = renderWithProviders(
      <TutorCoach agentId="feynman-examiner" scopeKind="plan" scopeId="test-plan" onClose={vi.fn()} />,
    );
    await screen.findByText("Amplifier");
    const search = screen.getByRole("searchbox");
    fireEvent.change(search, { target: { value: "unknown" } });
    expect(screen.queryByText("Amplifier")).toBeNull();
    expect(screen.getByRole("status")).toHaveTextContent("没有匹配");
    fireEvent.change(search, { target: { value: "trans" } });
    fireEvent.keyDown(search, { key: "Enter", isComposing: true });
    expect(calls).toHaveLength(0);
    fireEvent.keyDown(search, { key: "Enter" });
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toMatchObject({ scopeId: "test-plan", kpId: "p2", resumeExisting: true });
    unmount();
    renderWithProviders(<TutorCoach agentId="feynman-examiner" scopeKind="kp" scopeId={null} onClose={vi.fn()} />);
    expect(await screen.findByText(/当前范围还没有知识点/)).toBeVisible();
    expect(graph).toHaveBeenCalledTimes(1);
    expect(calls).toHaveLength(1);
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
    expect(unlockBtn).toHaveTextContent(/解锁这一步|Reveal This Step/);

    const entry = screen.getByTestId("agent-modal-input");
    fireEvent.change(entry, { target: { value: "求 $x_1^2$" } });
    await waitFor(() => expect(entry.parentElement?.parentElement?.querySelector("msubsup")).not.toBeNull());
    expect(entry).toHaveValue("求 $x_1^2$");

    // Send a learner reasoning turn -> backend returns L3 with canUnlockReveal=true
    fireEvent.change(screen.getByTestId("agent-modal-input"), {
      target: { value: "我觉得零向量的话方程总是成立" },
    });
    fireEvent.click(screen.getByTestId("agent-modal-send-btn"));

    await waitFor(() => expect(sendInputs).toHaveLength(1));
    await waitFor(() => expect(screen.getByTestId("socratic-unlock-reveal-btn")).toBeEnabled());
    expect(screen.getByTestId("hint-tier-step-3")).toHaveAttribute("data-active", "true");

    expect(startInputs[0].epistemicMode).toBe("exploration");
    expect(sendInputs[0].epistemicMode).toBe("exploration");
    // Explicitly unlock one blocked step and verify the recorded actions.
    fireEvent.click(screen.getByTestId("socratic-unlock-reveal-btn"));
    await waitFor(() => expect(sendInputs).toHaveLength(2));
    expect(sendInputs[1].requestReveal).toBe(true);
    expect(sendInputs[1].content).not.toMatch(/最终解析|final explanation/i);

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

    vi.spyOn(api, "reviewGuideState").mockResolvedValue([]);
    const hint = vi.spyOn(api, "reviewAttemptEvent")
      .mockRejectedValueOnce(new Error("recording failed"))
      .mockImplementation(async (req) => ({
        questionId: q.id, cardKey: q.id, sessionId: req.sessionId, status: "started",
        assisted: true, attemptId: null, score: null, source: null, feedback: null,
        answerJson: null, answerKey: null, rubric: null,
      }));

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
    expect(await screen.findByRole("alert")).toHaveTextContent("recording failed");
    expect(screen.queryByTestId("specialized-agent-modal")).toBeNull();
    expect(startCalls).toHaveLength(0);
    expect(hint).toHaveBeenCalledWith(expect.objectContaining({ questionId: q.id, kind: "hint" }));

    fireEvent.click(screen.getByTestId("quiz-socratic-hint-btn"));
    expect(hint.mock.calls[1][0]).toEqual(hint.mock.calls[0][0]);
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

  it("renders Misconception Diagnostician 6-phase bar, flawed-vs-invariant repair card, and locked-then-verified variant gate", async () => {
    const startInputs: AgentSessionStartInput[] = [];
    const sendInputs: AgentSessionSendInput[] = [];
    const onStartVariantPractice = vi.fn();
    let sendCount = 0;

    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startInputs.push(input);
        return makeSnapshot({
          agentId: "misconception-diagnostician",
          agentName: "错因深度诊治师",
          phase: "elicit_reasoning",
          phaseTitle: "还原错误推理路径",
          maxHintLevel: 0,
          mistakeId: input.mistakeId ?? "mis_42",
          mistakeResolved: false,
          messages: [
            {
              id: "m_diag_open",
              sessionId: "sess_agent_1",
              role: "assistant",
              content: "请先说说你当时计算 $\\frac{d}{dx}\\sin(x^2)$ 时是怎么拆分的？",
              citations: [],
              citationsJson: "[]",
              contextSnippet: null,
              tokenIn: 20,
              tokenOut: 15,
              createdAt: "2026-01-01T00:00:01.000Z",
            },
          ],
        });
      }
      if (cmd === "agent_session_send") {
        const input = (args as { input: AgentSessionSendInput }).input;
        sendInputs.push(input);
        sendCount += 1;
        if (sendCount === 1) {
          return makeSnapshot({
            agentId: "misconception-diagnostician",
            agentName: "错因深度诊治师",
            phase: "gate_with_variant",
            phaseTitle: "变式验证门控",
            turnCount: 1,
            maxHintLevel: 0,
            mistakeId: "mis_42",
            flawedRule: "复合函数求导只对外层函数求导",
            invariantRule: "链式法则必须乘以内层导数 $g'(x)$",
            mistakeResolved: false,
            completed: false,
            toolEvents: [
              {
                toolName: "update_mistake_root_cause",
                summary: "已更新错因根因与不变规律",
                isError: false,
              },
              {
                toolName: "resolve_mistake_guarded",
                summary: "变式验证门控拦截：需先通过关联变式题作答才允许结案",
                isError: true,
              },
            ],
            messages: [
              ...makeSnapshot().messages,
              {
                id: "m_diag_u1",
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
                id: "m_diag_a1",
                sessionId: "sess_agent_1",
                role: "assistant",
                content: "已定位你的错误规则。结案前请先完成一道变式验证题。",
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
          agentId: "misconception-diagnostician",
          agentName: "错因深度诊治师",
          phase: "conclude",
          phaseTitle: "诊治复盘与结案",
          turnCount: 2,
          maxHintLevel: 0,
          mistakeId: "mis_42",
          flawedRule: "复合函数求导只对外层函数求导",
          invariantRule: "链式法则必须乘以内层导数 $g'(x)$",
          mistakeResolved: true,
          verifiedByAttemptId: "att_variant_pass_9",
          completed: true,
          toolEvents: [
            {
              toolName: "resolve_mistake_guarded",
              summary: "变式验证通过：错题已受保护结案",
              isError: false,
            },
          ],
          summary: "变式验证通过：错题已受保护结案",
        });
      }
      return undefined;
    });

    renderWithProviders(
      <SpecializedAgentModal
        isOpen
        onClose={vi.fn()}
        agentId="misconception-diagnostician"
        mistakeId="mis_42"
        kpId="kp_1"
        onStartVariantPractice={onStartVariantPractice}
      />,
    );

    expect(await screen.findByTestId("diagnostician-phase-bar")).toBeInTheDocument();
    await waitFor(() => expect(startInputs).toHaveLength(1));
    expect(startInputs[0].agentId).toBe("misconception-diagnostician");
    expect(startInputs[0].mistakeId).toBe("mis_42");
    expect(screen.getByTestId("diagnostician-phase-step-elicit_reasoning")).toHaveAttribute(
      "data-active",
      "true",
    );

    // Turn 1: shows Flawed -> Invariant repair card & locked variant gate
    fireEvent.change(screen.getByTestId("agent-modal-input"), {
      target: { value: "我直接把 sin 变成 cos 就结束了" },
    });
    fireEvent.click(screen.getByTestId("agent-modal-send-btn"));

    const repairCard = await screen.findByTestId("diagnostician-rule-repair-card");
    expect(repairCard).toHaveTextContent("复合函数求导只对外层函数求导");
    expect(repairCard).toHaveTextContent("链式法则必须乘以内层导数 $g'(x)$");

    const lockedGate = screen.getByTestId("diagnostician-variant-gate");
    expect(lockedGate).toHaveAttribute("data-verified", "false");
    fireEvent.click(screen.getByTestId("diagnostician-practice-variant-btn"));
    expect(onStartVariantPractice).toHaveBeenCalledTimes(1);

    // Turn 2: check gate button -> resolves after passing variant attempt
    fireEvent.click(screen.getByTestId("diagnostician-check-gate-btn"));
    await waitFor(() =>
      expect(screen.getByTestId("diagnostician-variant-gate")).toHaveAttribute(
        "data-verified",
        "true",
      ),
    );
    expect(screen.getByTestId("diagnostician-variant-gate")).toHaveTextContent(
      "att_variant_pass_9",
    );
    expect(screen.getByTestId("agent-completed-banner")).toBeInTheDocument();
    expect(sendInputs[1].finishAudit).toBe(true);
  });

  it("supports Feynman Examiner Transfer Defense mode with transferContext", async () => {
    const startInputs: AgentSessionStartInput[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startInputs.push(input);
        return makeSnapshot({
          agentId: "feynman-examiner",
          agentName: "费曼互教考官",
          phase: "elicit_explanation",
          phaseTitle: "引导费曼复述",
          defenseMode: true,
        });
      }
      return undefined;
    });

    renderWithProviders(
      <SpecializedAgentModal
        isOpen
        onClose={vi.fn()}
        agentId="feynman-examiner"
        kpId="kp_svd"
        defenseMode
        transferContext="Spot the Flaw Step 3 applied eigendecomposition to a rectangular matrix."
      />,
    );

    expect(await screen.findByTestId("feynman-defense-mode-badge")).toBeInTheDocument();
    expect(screen.getByTestId("feynman-transfer-context-banner")).toHaveTextContent(
      "Spot the Flaw Step 3 applied eigendecomposition to a rectangular matrix.",
    );
    await waitFor(() => expect(startInputs).toHaveLength(1));
    expect(startInputs[0].defenseMode).toBe(true);
    expect(startInputs[0].transferContext).toContain("Spot the Flaw Step 3");
  });

  it("displays transferContext banner only in defenseMode and resets modal state cleanly on close", async () => {
    const startInputs: AgentSessionStartInput[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startInputs.push(input);
        return makeSnapshot({
          session: {
            ...makeSnapshot().session,
            id: `sess_${startInputs.length}`,
          },
          agentId: "feynman-examiner",
          agentName: "费曼互教考官",
          phase: "elicit_explanation",
          phaseTitle: "引导费曼复述",
          defenseMode: Boolean(input.defenseMode),
        });
      }
      return undefined;
    });

    function ModalHarness() {
      const [isOpen, setIsOpen] = useState(true);
      const [defenseMode, setDefenseMode] = useState(true);
      const [transferContext, setTransferContext] = useState(
        "Cross-KP transfer check: connect SVD to PCA covariance.",
      );
      return (
        <div>
          <button
            type="button"
            data-testid="harness-close"
            onClick={() => {
              setIsOpen(false);
              setDefenseMode(false);
              setTransferContext("Should not show when defenseMode=false");
            }}
          >
            Close
          </button>
          <button
            type="button"
            data-testid="harness-reopen"
            onClick={() => setIsOpen(true)}
          >
            Reopen
          </button>
          <SpecializedAgentModal
            isOpen={isOpen}
            onClose={() => setIsOpen(false)}
            agentId="feynman-examiner"
            kpId="kp_svd"
            defenseMode={defenseMode}
            transferContext={transferContext}
          />
        </div>
      );
    }

    renderWithProviders(<ModalHarness />);

    const banner = await screen.findByTestId("feynman-transfer-context-banner");
    expect(banner).toHaveTextContent("Cross-KP transfer check: connect SVD to PCA covariance.");
    const inputBox = await screen.findByTestId("agent-modal-input");
    fireEvent.change(inputBox, { target: { value: "unsent draft text" } });
    expect(inputBox).toHaveValue("unsent draft text");

    // Close modal -> resets unsent input and unmounts modal
    fireEvent.click(screen.getByTestId("harness-close"));
    expect(screen.queryByTestId("specialized-agent-modal")).not.toBeInTheDocument();

    // Reopen with defenseMode=false -> input cleared, transfer banner hidden, fresh session started
    fireEvent.click(screen.getByTestId("harness-reopen"));
    await waitFor(() => expect(startInputs).toHaveLength(2));
    expect(await screen.findByTestId("agent-modal-input")).toHaveValue("");
    expect(screen.queryByTestId("feynman-transfer-context-banner")).not.toBeInTheDocument();
  });

  it("blocks Enter during IME composition, shows optimistic user bubble while sending, and closes modal on citation jump", async () => {
    const sendInputs: AgentSessionSendInput[] = [];
    let resolveSend!: (snap: AgentSessionSnapshot) => void;
    const onClose = vi.fn();

    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        return makeSnapshot({
          messages: [
            {
              id: "m_cited",
              sessionId: "sess_agent_1",
              role: "assistant",
              content: "See theorem in [[cite:ck_1|p.5]].",
              citations: [
                {
                  chunkId: "ck_1",
                  materialId: "mat_42",
                  materialTitle: "Linear Algebra",
                  sectionId: "s1",
                  sectionTitle: "Eigenvalues",
                  pageStart: 5,
                  pageEnd: 5,
                  bboxJson: null,
                  snippet: "Av = lambda v",
                },
              ],
              citationsJson: null,
              contextSnippet: null,
              tokenIn: 10,
              tokenOut: 10,
              createdAt: "2026-01-01T00:00:01.000Z",
            },
          ],
        });
      }
      if (cmd === "agent_session_send") {
        sendInputs.push((args as { input: AgentSessionSendInput }).input);
        return new Promise<AgentSessionSnapshot>((res) => {
          resolveSend = res;
        });
      }
      return undefined;
    });

    function LocProbe() {
      const loc = useLocation();
      return <div data-testid="agent-loc-probe">{`${loc.pathname}${loc.search}`}</div>;
    }

    renderWithProviders(
      <>
        <LocProbe />
        <SpecializedAgentModal isOpen onClose={onClose} agentId="socratic-coach" kpId="kp_1" />
      </>,
      {
        route: "/courses/c1",
        path: "/courses/:courseId",
        extraRoutes: [
          <Route key="reader" path="/reader/:materialId" element={<LocProbe />} />,
        ],
      },
    );

    const input = await screen.findByTestId("agent-modal-input");
    fireEvent.change(input, { target: { value: "特征值非零推导" } });

    // IME composition Enter must NOT send
    fireEvent.keyDown(input, { key: "Enter", isComposing: true, keyCode: 229 });
    expect(sendInputs).toHaveLength(0);

    // Normal Enter sends and immediately shows optimistic user bubble
    fireEvent.keyDown(input, { key: "Enter", isComposing: false });
    await waitFor(() => expect(sendInputs).toHaveLength(1));
    expect(await screen.findByTestId("agent-msg-user")).toHaveTextContent("特征值非零推导");

    resolveSend(
      makeSnapshot({
        turnCount: 1,
        messages: [
          ...makeSnapshot().messages,
          {
            id: "m_u_done",
            sessionId: "sess_agent_1",
            role: "user",
            content: "特征值非零推导",
            citations: [],
            citationsJson: null,
            contextSnippet: null,
            tokenIn: 0,
            tokenOut: 0,
            createdAt: "2026-01-01T00:00:02.000Z",
          },
        ],
      }),
    );
    await waitFor(() =>
      expect(screen.queryByTestId("agent-modal-sending")).not.toBeInTheDocument(),
    );

    // Re-start to inspect citation jump closing modal
    fireEvent.click(screen.getByTestId("agent-modal-close"));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("navigates to reader and invokes onClose when clicking a citation inside SpecializedAgentModal", async () => {
    const onClose = vi.fn();
    mockIPC((cmd) => {
      if (cmd === "agent_session_start") {
        return makeSnapshot({
          messages: [
            {
              id: "m_cite_jump",
              sessionId: "sess_agent_1",
              role: "assistant",
              content: "Refer to [[cite:ck_jump|p.9]].",
              citations: [
                {
                  chunkId: "ck_jump",
                  materialId: "mat_99",
                  materialTitle: "Matrix Analysis",
                  sectionId: "s9",
                  sectionTitle: "SVD",
                  pageStart: 9,
                  pageEnd: 9,
                  bboxJson: null,
                  snippet: "U Sigma V^T",
                },
              ],
              citationsJson: null,
              contextSnippet: null,
              tokenIn: 10,
              tokenOut: 10,
              createdAt: "2026-01-01T00:00:01.000Z",
            },
          ],
        });
      }
      return undefined;
    });

    function ReaderProbe() {
      const loc = useLocation();
      return <div data-testid="reader-jump-probe">{`${loc.pathname}${loc.search}`}</div>;
    }

    renderWithProviders(
      <SpecializedAgentModal isOpen onClose={onClose} agentId="socratic-coach" kpId="kp_1" />,
      {
        route: "/courses/c1",
        path: "/courses/:courseId",
        extraRoutes: [
          <Route key="reader" path="/reader/:materialId" element={<ReaderProbe />} />,
        ],
      },
    );

    const triggers = await screen.findAllByTestId("citation-link-trigger");
    fireEvent.click(triggers[0]);
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(await screen.findByTestId("reader-jump-probe")).toHaveTextContent(
      "/reader/mat_99?page=9&chunkId=ck_jump",
    );
  });

  it("keeps keyboard focus in the coach and returns to the launcher on close", async () => {
    mockIPC(cmd => cmd === "agent_session_start" ? makeSnapshot() : undefined);
    const view = (open: boolean) => <>
      <button data-testid="launcher">Coach</button>
      <SpecializedAgentModal isOpen={open} onClose={vi.fn()} agentId="socratic-coach" kpId="kp_1" />
    </>;
    const { rerender } = renderWithProviders(view(false));
    const launcher = screen.getByTestId("launcher");
    launcher.focus();
    rerender(view(true));
    const field = await screen.findByTestId("agent-modal-input");
    await waitFor(() => expect(field).toHaveFocus());
    const first = screen.getByTestId("epistemic-mode-exploration");
    fireEvent.keyDown(field, { key: "Tab" });
    expect(first).toHaveFocus();
    fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
    expect(field).toHaveFocus();
    rerender(view(false));
    expect(launcher).toHaveFocus();
  });

  it("stops a coach turn on Escape once, waits for acknowledgement and restores the draft", async () => {
    const onClose = vi.fn();
    const calls: string[] = [];
    let requestId: string | undefined;
    let interrupt!: (reason: unknown) => void;
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") return makeSnapshot();
      if (cmd === "agent_session_send") {
        requestId = (args as { input: AgentSessionSendInput }).input.requestId;
        return new Promise<AgentSessionSnapshot>((_, reject) => { interrupt = reject; });
      }
      if (cmd === "tutor_cancel") calls.push((args as { streamId: string }).streamId);
    });
    renderWithProviders(<SpecializedAgentModal isOpen onClose={onClose} agentId="socratic-coach" kpId="kp_1" />);
    const input = await screen.findByTestId("agent-modal-input");
    await waitFor(() => expect(input).toBeEnabled());
    fireEvent.change(input, { target: { value: "I have a new idea." } });
    fireEvent.keyDown(input, { key: "Enter" });
    await screen.findByTestId("agent-modal-sending");
    fireEvent.keyDown(window, { key: "Escape", isComposing: true });
    expect(calls).toHaveLength(0);
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.keyDown(window, { key: "Escape", repeat: true });
    expect(calls).toEqual(["agent:" + requestId]);
    expect(onClose).not.toHaveBeenCalled();
    expect(input).toBeDisabled();
    await act(async () => interrupt({ code: "cancelled", message: "request cancelled" }));
    expect(input).toBeEnabled();
    expect(input).toHaveValue("I have a new idea.");
    expect(screen.getByTestId("agent-modal-stopped")).toBeVisible();
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.keyDown(input, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("stops an opening with the button, retries on demand, and cancels on unmount", async () => {
    const calls: string[] = [];
    const starts: string[] = [];
    let interrupt!: (reason: unknown) => void;
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        starts.push((args as { input: AgentSessionStartInput }).input.requestId!);
        return new Promise<AgentSessionSnapshot>((_, reject) => { interrupt = reject; });
      }
      if (cmd === "tutor_cancel") calls.push((args as { streamId: string }).streamId);
    });
    const { unmount } = renderWithProviders(
      <SpecializedAgentModal isOpen onClose={vi.fn()} agentId="socratic-coach" kpId="kp_1" />,
    );
    await screen.findByTestId("agent-modal-loading");
    fireEvent.click(screen.getByTestId("agent-modal-stop"));
    expect(calls).toEqual(["agent:" + starts[0]]);
    await act(async () => interrupt({ code: "cancelled", message: "opening cancelled" }));
    expect(screen.getByTestId("agent-modal-stopped")).toBeVisible();
    expect(starts).toHaveLength(1);
    fireEvent.click(screen.getByTestId("agent-modal-retry"));
    await waitFor(() => expect(starts).toHaveLength(2));
    expect(starts[0]).not.toBe(starts[1]);
    unmount();
    expect(calls).toEqual(starts.map(id => "agent:" + id));
    await act(async () => interrupt({ code: "cancelled", message: "closed" }));
  });

  it("shows only the requested opening when an older coach is still streaming", async () => {
    let requestId: string | undefined;
    let finish!: (snap: AgentSessionSnapshot) => void;
    const onClose = vi.fn();
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        requestId = (args as { input: AgentSessionStartInput }).input.requestId;
        return new Promise<AgentSessionSnapshot>(resolve => { finish = resolve; });
      }
    });
    renderWithProviders(<SpecializedAgentModal isOpen onClose={onClose} agentId="socratic-coach" kpId="kp_1" />);
    await waitFor(() => expect(finish).toBeTypeOf("function"));
    act(() => {
      dispatchAgentStreamEvent({
        requestId: "old-request", sessionId: "old-session", agentId: "socratic-coach",
        event: { kind: "text_delta", turn: 1, delta: "Previous course" },
      });
      dispatchAgentStreamEvent({
        requestId, sessionId: "sess_agent_1", agentId: "socratic-coach",
        event: { kind: "text_delta", turn: 1, delta: "Current course" },
      });
    });
    expect(screen.queryByText("Previous course")).toBeNull();
    expect(screen.getByTestId("agent-live-text")).toHaveTextContent("Current course");
    expect(requestId).toBeTruthy();
    const history = screen.getByTestId("agent-modal-history");
    Object.defineProperties(history, { scrollHeight: { value: 900 }, clientHeight: { value: 300 } });
    history.scrollTop = 100;
    fireEvent.scroll(history);
    const emit = () => act(() => dispatchAgentStreamEvent({
      requestId, sessionId: "sess_agent_1", agentId: "socratic-coach",
      event: { kind: "text_delta", turn: 1, delta: "more" },
    }));
    emit();
    expect(history.scrollTop).toBe(100);
    const jump = { name: /回到最新消息|Jump to latest message/ };
    fireEvent.click(screen.getByRole("button", jump));
    expect(history.scrollTop).toBe(600);
    expect(screen.queryByRole("button", jump)).toBeNull();
    history.scrollTop = 200;
    fireEvent.scroll(history);
    history.scrollTop = 588;
    fireEvent.scroll(history);
    expect(screen.queryByRole("button", jump)).toBeNull();
    emit();
    expect(history.scrollTop).toBe(600);
    await act(async () => finish(makeSnapshot()));
    fireEvent.keyDown(screen.getByTestId("agent-modal-input"), { key: "Escape", isComposing: true });
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(screen.getByTestId("agent-modal-input"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("streams live thinking trace, tool pills (running -> done/error), and text deltas filtered by sessionId", async () => {
    let resolveSend!: (snap: AgentSessionSnapshot) => void;
    let requestId: string | undefined;
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        return makeSnapshot();
      }
      if (cmd === "agent_session_send") {
        requestId = (args as { input: AgentSessionSendInput }).input.requestId;
        return new Promise<AgentSessionSnapshot>((res) => {
          resolveSend = res;
        });
      }
      return undefined;
    });

    renderWithProviders(
      <SpecializedAgentModal isOpen onClose={vi.fn()} agentId="socratic-coach" kpId="kp_1" />,
    );

    const input = await screen.findByTestId("agent-modal-input");
    fireEvent.change(input, { target: { value: "特征向量为什么不能为零？" } });
    fireEvent.click(screen.getByTestId("agent-modal-send-btn"));
    await screen.findByTestId("agent-modal-sending");

    // Unrelated sessionId and taskId-only events must be ignored!
    act(() => {
      dispatchAgentStreamEvent({
        requestId: "previous-turn", sessionId: "sess_agent_1", agentId: "socratic-coach",
        event: { kind: "text_delta", turn: 1, delta: "LEAKED_PREVIOUS_TURN" },
      });
      dispatchAgentStreamEvent({
        requestId,
        sessionId: "other_session",
        agentId: "socratic-coach",
        event: { kind: "text_delta", turn: 1, delta: "LEAKED_OTHER_SESSION" },
      });
      dispatchAgentStreamEvent({
        taskId: "other_task_1",
        agentId: "feynman-examiner",
        event: { kind: "text_delta", turn: 1, delta: "LEAKED_OTHER_TASK" },
      });
    });
    expect(screen.queryByTestId("agent-live-stream")).not.toBeInTheDocument();

    // Matching sessionId streams turn, reasoning, tool start -> finish, and text deltas
    act(() => {
      dispatchAgentStreamEvent({
        requestId,
        sessionId: "sess_agent_1",
        agentId: "socratic-coach",
        event: { kind: "turn_started", turn: 1 },
      });
      dispatchAgentStreamEvent({
        requestId,
        sessionId: "sess_agent_1",
        agentId: "socratic-coach",
        event: { kind: "reasoning_delta", turn: 1, delta: "Checking prereq mastery first." },
      });
      dispatchAgentStreamEvent({
        requestId,
        sessionId: "sess_agent_1",
        agentId: "socratic-coach",
        event: {
          kind: "tool_started",
          turn: 1,
          callId: "call_kp",
          toolName: "get_kp_mastery_and_prereqs",
          argsPreview: '{"kpId":"kp_1"}',
        },
      });
    });

    expect(await screen.findByTestId("agent-live-stream")).toBeInTheDocument();
    expect(screen.getByTestId("agent-live-tool-call_kp")).toHaveAttribute("data-status", "running");
    expect(screen.getByTestId("agent-live-tool-call_kp")).toHaveTextContent(/查看前置知识与掌握度|Checking prerequisites and mastery/);
    expect(screen.getByTestId("agent-live-tool-call_kp")).toHaveAttribute("title", "get_kp_mastery_and_prereqs");

    // Collapsible thinking trace expands on click
    expect(screen.queryByTestId("agent-live-thinking-content")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("agent-live-thinking-toggle"));
    expect(screen.getByTestId("agent-live-thinking-content")).toHaveTextContent(
      "Checking prereq mastery first.",
    );

    // Tool finishes and live text deltas stream into bubble
    act(() => {
      dispatchAgentStreamEvent({
        requestId,
        sessionId: "sess_agent_1",
        agentId: "socratic-coach",
        event: {
          kind: "tool_finished",
          turn: 1,
          callId: "call_kp",
          toolName: "get_kp_mastery_and_prereqs",
          isError: false,
          denied: false,
          outputPreview: "已读取前置知识与掌握度（75%）",
        },
      });
      dispatchAgentStreamEvent({
        requestId,
        sessionId: "sess_agent_1",
        agentId: "socratic-coach",
        event: { kind: "turn_started", turn: 2 },
      });
      dispatchAgentStreamEvent({
        requestId,
        sessionId: "sess_agent_1",
        agentId: "socratic-coach",
        event: { kind: "text_delta", turn: 2, delta: "很好！试想 " },
      });
      dispatchAgentStreamEvent({
        requestId,
        sessionId: "sess_agent_1",
        agentId: "socratic-coach",
        event: { kind: "text_delta", turn: 2, delta: "如果 v = 0 会发生什么？" },
      });
    });

    expect(screen.getByTestId("agent-live-tool-call_kp")).toHaveAttribute("data-status", "done");
    expect(screen.getByTestId("agent-live-tool-call_kp")).toHaveTextContent(
      "已读取前置知识与掌握度（75%）",
    );
    expect(screen.getByTestId("agent-live-text")).toHaveTextContent(
      "很好！试想 如果 v = 0 会发生什么？",
    );

    // Resolving final snapshot replaces the temporary live stream bubble cleanly
    resolveSend(
      makeSnapshot({
        turnCount: 1,
        messages: [
          ...makeSnapshot().messages,
          {
            id: "m_u_s",
            sessionId: "sess_agent_1",
            role: "user",
            content: "特征向量为什么不能为零？",
            citations: [],
            citationsJson: null,
            contextSnippet: null,
            tokenIn: 0,
            tokenOut: 0,
            createdAt: "2026-01-01T00:00:02.000Z",
          },
          {
            id: "m_a_s",
            sessionId: "sess_agent_1",
            role: "assistant",
            content: "很好！试想 如果 v = 0 会发生什么？",
            citations: [],
            citationsJson: "[]",
            contextSnippet: null,
            tokenIn: 10,
            tokenOut: 12,
            createdAt: "2026-01-01T00:00:03.000Z",
          },
        ],
      }),
    );

    await waitFor(() =>
      expect(screen.queryByTestId("agent-live-stream")).not.toBeInTheDocument(),
    );
    expect(screen.getByText("很好！试想 如果 v = 0 会发生什么？")).toBeInTheDocument();
  });
});
