import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { save } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { Route } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { ReviewPanel } from "@/features/review/ReviewPanel";
import type { KnowledgeGraph, Material, ReviewCardView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";

const MATERIALS: Material[] = [
  {
    id: "m1",
    courseId: "c1",
    kind: "pdf",
    title: "Calculus.pdf",
    filePath: "/docs/calc.pdf",
    sha256: "h1",
    pageCount: 10,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1000,
    updatedAt: 1000,
  },
];

const CARD_1: ReviewCardView = {
  id: "rc1",
  courseId: "c1",
  flashcardId: "fc1",
  kpId: "kp1",
  kpTitle: "Limits",
  front: "What is $\\lim_{x\\to 0} \\frac{\\sin x}{x}$?",
  back: "$1$",
  tags: ["limits"],
  state: "new",
  reps: 0,
  lapses: 0,
  stability: 0,
  difficulty: 0,
  dueAt: 1000,
  lastReviewAt: null,
  nextIntervalsDays: { 1: 0.01, 2: 0.5, 3: 3, 4: 7 },
  createdAt: 1000,
  updatedAt: 1000,
};

const GRAPH: KnowledgeGraph = {
  courseId: "c1",
  nodes: [
    {
      id: "kp1",
      title: "Limits",
      summary: "Trigonometric limits",
      difficulty: 2,
      importance: 5,
      masteryScore: 0.85,
      tier: "mastered",
      attemptCount: 4,
      accuracy: 1.0,
      openMistakeCount: 0,
      dueCardCount: 1,
      chunkIds: ["ch1"],
    },
    {
      id: "kp2",
      title: "Derivatives",
      summary: "Chain rule",
      difficulty: 3,
      importance: 5,
      masteryScore: 0.3,
      tier: "weak",
      attemptCount: 2,
      accuracy: 0.5,
      openMistakeCount: 1,
      dueCardCount: 0,
      chunkIds: ["ch2"],
    },
  ],
  edges: [{ fromId: "kp1", toId: "kp2", strength: 0.9 }],
};

describe("ReviewPanel & KnowledgeGraphView", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    document.documentElement.classList.remove("dark");
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("reviews FSRS flashcards, exports Anki, renders mastery knowledge graph, exports mindmap, and views cram sheet", async () => {
    let dueCards: ReviewCardView[] = [CARD_1];
    const cmds: string[] = [];

    vi.mocked(save).mockResolvedValue("C:\\tmp\\export.out");

    mockIPC((cmd, args) => {
      cmds.push(cmd);
      if (cmd === "review_due_cards") return dueCards;
      if (cmd === "flashcards_list") {
        return [{ id: "fc1", courseId: "c1", front: CARD_1.front, back: CARD_1.back, tags: ["limits"], createdAt: 1000, updatedAt: 1000 }];
      }
      if (cmd === "review_submit_rating") {
        const { cardId, rating } = args as { cardId: string; rating: 1 | 2 | 3 | 4 };
        dueCards = dueCards.filter((c) => c.id !== cardId);
        return {
          card: { ...CARD_1, reps: 1, state: "review" },
          logId: "log1",
          rating,
          elapsedDays: 0,
          scheduledDays: 3,
          nextDueAt: 99999999,
          stateBefore: "new",
          stateAfter: "review",
        };
      }
      if (cmd === "export_anki") {
        return {
          outputPath: "C:\\tmp\\export.out",
          format: "apkg",
          cardCount: 1,
          bytesWritten: 1024,
        };
      }
      if (cmd === "knowledge_graph_get") return GRAPH;
      if (cmd === "export_mindmap") {
        return {
          outputPath: "C:\\tmp\\export.out",
          format: "markmap_html",
          nodeCount: 3,
          bytesWritten: 2048,
        };
      }
      if (cmd === "artifacts_list") {
        return [
          {
            id: "art_cram",
            courseId: "c1",
            skillId: "ks.review.cram-sheet",
            stage: "review",
            outputType: "document",
            title: "Finals Cram Sheet",
            outLang: "en-US",
            detailTier: "standard",
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "artifact_get") {
        return {
          summary: {
            id: "art_cram",
            courseId: "c1",
            skillId: "ks.review.cram-sheet",
            stage: "review",
            outputType: "document",
            title: "Finals Cram Sheet",
            outLang: "en-US",
            detailTier: "standard",
            createdAt: 1000,
            updatedAt: 1000,
          },
          contentMd: "# Cram Sheet\n\nKey limit: $\\lim_{x\\to 0} \\frac{\\sin x}{x} = 1$.",
          sections: [],
          citations: {},
        };
      }
      return undefined;
    });

    const onOpenPractice = vi.fn();
    renderWithProviders(
      <ReviewPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={MATERIALS}
        onOpenPractice={onOpenPractice}
      />,
    );

    // 1. Flashcard review & FSRS rating
    await screen.findByTestId("review-card-rc1");
    fireEvent.click(screen.getByTestId("review-show-answer-btn"));
    await screen.findByTestId("review-card-back");
    fireEvent.click(screen.getByTestId("review-rate-3"));
    await waitFor(() => expect(cmds).toContain("review_submit_rating"));

    // 2. Anki Export
    fireEvent.click(screen.getByTestId("review-export-anki-btn"));
    await screen.findByTestId("review-anki-export-success");

    // 3. Knowledge Graph & Mindmap Export
    fireEvent.click(screen.getByTestId("review-subtab-graph"));
    const weakNode = await screen.findByTestId("kg-node-kp2");
    expect(weakNode.getAttribute("data-tier")).toBe("weak");
    fireEvent.click(weakNode);
    await screen.findByTestId("kg-node-detail");
    fireEvent.click(screen.getByTestId("kg-practice-kp-btn"));
    expect(onOpenPractice).toHaveBeenCalledWith({ kpId: "kp2" });

    fireEvent.click(screen.getByTestId("kg-mindmap-export-btn"));
    await screen.findByTestId("kg-mindmap-export-success");

    // 4. Cram Sheet view
    fireEvent.click(screen.getByTestId("review-subtab-cram"));
    await screen.findByTestId("review-cram-section");
    await waitFor(() => expect(cmds).toContain("artifact_get"));
  });

  it("localizes FSRS intervals and supports dark-mode SVG palette and cross-course planId", async () => {
    const graphPayloads: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "review_due_cards") return [CARD_1];
      if (cmd === "flashcards_list") return [];
      if (cmd === "knowledge_graph_get") {
        graphPayloads.push(args);
        return GRAPH;
      }
      return undefined;
    });

    renderWithProviders(
      <ReviewPanel
        scopeKind="plan"
        scopeId="plan-cross"
        planId="plan-cross"
        courseId={null}
        materials={MATERIALS}
      />,
    );

    await screen.findByTestId("review-card-rc1");
    fireEvent.click(screen.getByTestId("review-show-answer-btn"));
    expect(await screen.findByTestId("review-rate-1")).toHaveTextContent("14 分钟");
    expect(screen.getByTestId("review-rate-2")).toHaveTextContent("12 小时");
    expect(screen.getByTestId("review-rate-3")).toHaveTextContent("3 天");

    fireEvent.click(screen.getByTestId("review-subtab-graph"));
    const node = await screen.findByTestId("kg-node-kp2");
    expect(graphPayloads[0]).toEqual({ planId: "plan-cross" });

    const rectLight = node.querySelector("rect");
    expect(rectLight).toHaveAttribute("fill", "#fef2f2");

    await act(async () => {
      document.documentElement.classList.add("dark");
    });
    await waitFor(() => {
      expect(node.querySelector("rect")).not.toHaveAttribute("fill", "#fef2f2");
      expect(node.querySelector("text")).not.toHaveAttribute("fill", "#0f172a");
    });
  });

  it("resolves [[cite:...]] tokens on flipped flashcard answers via chunks_resolve and navigates to reader", async () => {
    const citedCard: ReviewCardView = {
      ...CARD_1,
      id: "rc_cited",
      flashcardId: "fc_cited",
      front: "已知 $\\lim_{x\\to 0}\\frac{\\sin x}{x}$ 的极限是多少？",
      back: "结果为 $1$。\n\n依据: [[cite:ck_fc_1|p.4]]",
    };
    const resolvedPayloads: string[][] = [];

    mockIPC((cmd, args) => {
      if (cmd === "review_due_cards") return [citedCard];
      if (cmd === "flashcards_list") {
        return [
          {
            id: "fc_cited",
            courseId: "c1",
            front: citedCard.front,
            back: citedCard.back,
            tags: ["limits"],
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "chunks_resolve") {
        const chunkIds = (args as { chunkIds: string[] }).chunkIds;
        resolvedPayloads.push(chunkIds);
        return [
          {
            chunkId: "ck_fc_1",
            materialId: "m1",
            materialTitle: "Calculus.pdf",
            sectionId: "sec1",
            sectionTitle: "Limits",
            pageStart: 4,
            pageEnd: 4,
            bboxJson: null,
            snippet: "Limit of sin(x)/x as x approaches 0 equals 1.",
          },
        ];
      }
      return undefined;
    });

    renderWithProviders(
      <ReviewPanel scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} />,
      {
        extraRoutes: [
          <Route
            key="reader"
            path="/reader/:materialId"
            element={<div data-testid="reader-route-target" />}
          />,
        ],
      },
    );

    await screen.findByTestId("review-card-rc_cited");
    fireEvent.click(screen.getByTestId("review-show-answer-btn"));
    const back = await screen.findByTestId("review-card-back");

    await waitFor(() => {
      expect(resolvedPayloads).toContainEqual(["ck_fc_1"]);
      const trigger = back.querySelector('[data-chunk-id="ck_fc_1"]');
      expect(trigger).not.toBeNull();
      expect(trigger).not.toHaveAttribute("data-citation-missing", "true");
      expect(trigger).not.toHaveAttribute("aria-disabled", "true");
    });

    const trigger = back.querySelector('[data-chunk-id="ck_fc_1"]') as HTMLElement;
    fireEvent.click(trigger);
    await screen.findByTestId("reader-route-target");
  });

  it("supports Space/1-4 keyboard review shortcuts, resets showBack on card change, and clips KnowledgeGraph SVG text without min-w-full", async () => {
    const card2: ReviewCardView = {
      ...CARD_1,
      id: "rc2",
      flashcardId: "fc2",
      front: "Derivative of $e^x$?",
      back: "$e^x$ back answer",
    };
    let dueCards: ReviewCardView[] = [CARD_1, card2];
    const submittedRatings: Array<{ cardId: string; rating: number }> = [];
    const longTitleGraph: KnowledgeGraph = {
      courseId: "c1",
      nodes: [
        {
          ...GRAPH.nodes[0],
          id: "kp_long",
          title: "超长多元微积分与高维流形斯托克斯定理综合知识点标题防溢出测试",
        },
      ],
      edges: [],
    };

    mockIPC((cmd, args) => {
      if (cmd === "review_due_cards") return [...dueCards];
      if (cmd === "flashcards_list") return [];
      if (cmd === "knowledge_graph_get") return longTitleGraph;
      if (cmd === "review_submit_rating") {
        const payload = args as { cardId: string; rating: 1 | 2 | 3 | 4 };
        submittedRatings.push(payload);
        dueCards = dueCards.filter((c) => c.id !== payload.cardId);
        return {
          card: { ...CARD_1, reps: 1, state: "review" },
          logId: "log_kb",
          rating: payload.rating,
          elapsedDays: 0,
          scheduledDays: 4,
          nextDueAt: 99999999,
          stateBefore: "new",
          stateAfter: "review",
        };
      }
      return undefined;
    });

    renderWithProviders(
      <div>
        <input data-testid="external-focus-input" />
        <ReviewPanel scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} />
      </div>,
    );

    await screen.findByTestId("review-card-rc1");

    // Space when focused inside an input must NOT flip the card
    const extInput = screen.getByTestId("external-focus-input");
    extInput.focus();
    fireEvent.keyDown(extInput, { key: " ", code: "Space" });
    expect(screen.queryByTestId("review-card-back")).not.toBeInTheDocument();

    // Blur input: number keys before flipping must NOT rate; Space flips card; key "4" rates Easy (4)
    extInput.blur();
    fireEvent.keyDown(window, { key: "4" });
    expect(submittedRatings).toHaveLength(0);

    fireEvent.keyDown(window, { key: " ", code: "Space" });
    expect(await screen.findByTestId("review-card-back")).toBeInTheDocument();

    fireEvent.keyDown(window, { key: "4" });
    await waitFor(() => expect(submittedRatings).toEqual([{ cardId: "rc1", rating: 4 }]));

    // Next card (rc2) loads with showBack reset to false
    await screen.findByTestId("review-card-rc2");
    expect(screen.queryByTestId("review-card-back")).not.toBeInTheDocument();

    // Switch to Knowledge Graph: SVG has no min-w-full and uses clipPath for node text
    fireEvent.click(screen.getByTestId("review-subtab-graph"));
    const longNode = await screen.findByTestId("kg-node-kp_long");
    const svg = longNode.closest("svg")!;
    expect(svg).not.toHaveClass("min-w-full");
    expect(svg.querySelector("clipPath")).not.toBeNull();
    expect(longNode.innerHTML).toContain("ks-kg-clip-");
  });
});
