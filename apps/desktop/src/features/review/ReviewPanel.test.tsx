import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { save } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { ReviewPanel } from "@/features/review/ReviewPanel";
import { api } from "@/lib/ipc";
import artifact from "@/lib/review-fixtures/artifact.json";
import cards from "@/lib/review-fixtures/cards.json";
import quote from "@/lib/review-fixtures/quote.json";
import source from "@/lib/review-fixtures/source.json";
import { decodeGuideCards, decodeReviewQuote, decodeSourceList } from "@/lib/reviewIpc";
import type { KnowledgeGraph, Material, ReviewCardView } from "@/lib/ipc";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";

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
  it("opens a linked flashcard outside the due queue without recording a rating", async () => {
    const rated = vi.spyOn(api, "reviewSubmitRating");
    mockIPC((cmd) => {
      if (cmd === "flashcards_list") return [
        { id: "fc1", courseId: "c1", front: "Another", back: "First", tags: [] },
        { id: "fc2", courseId: "c1", front: "Specific card", back: "Second", tags: [] },
      ];
      return [];
    });
    renderWithProviders(<ReviewPanel scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} initialFlashcardId="fc2" />);
    expect(await screen.findByText("Specific card")).toBeVisible();
    expect(screen.queryByText("Another")).toBeNull();
    expect(rated).not.toHaveBeenCalled();
  });

  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    document.documentElement.classList.remove("dark");
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("keeps due cards, counts and Anki export on the selected material when same-title files share a course", async () => {
    const requests: Record<string, unknown[]> = { review_due_cards: [], flashcards_list: [], export_anki: [] };
    vi.mocked(save).mockResolvedValue("C:\\tmp\\material.apkg");
    mockIPC((cmd, args) => {
      const payload = args as { materialId?: string; req?: unknown };
      if (cmd === "review_due_cards" || cmd === "flashcards_list") {
        requests[cmd].push(payload);
        if (cmd === "review_due_cards") {
          return [{ ...CARD_1, id: payload.materialId === "m2" ? "rc2" : "rc1" }];
        }
        return [{ id: "fc1", courseId: "c1", front: CARD_1.front, back: CARD_1.back, tags: [], createdAt: 1, updatedAt: 1 }];
      }
      if (cmd === "export_anki") {
        requests[cmd].push(payload.req);
        return { outputPath: "C:\\tmp\\material.apkg", format: "apkg", cardCount: 1, bytesWritten: 1024 };
      }
      if (cmd === "artifacts_list") return [];
      return undefined;
    });
    const panel = (id: string) => (
      <ReviewPanel
        scopeKind="material"
        scopeId={id}
        courseId="c1"
        materialId={id}
        materials={[{ ...MATERIALS[0], id }]}
      />
    );
    const view = renderWithProviders(panel("m1"));
    await screen.findByTestId("review-card-rc1");
    for (const cmd of ["review_due_cards", "flashcards_list"]) {
      expect(requests[cmd][0]).toMatchObject({ courseId: "c1", materialId: "m1" });
    }
    view.rerender(panel("m2"));
    await screen.findByTestId("review-card-rc2");
    expect(screen.queryByTestId("review-card-rc1")).not.toBeInTheDocument();
    expect(requests.flashcards_list.at(-1)).toMatchObject({ courseId: "c1", materialId: "m2" });
    fireEvent.click(screen.getByTestId("review-card-tools-toggle"));
    fireEvent.click(screen.getByTestId("review-export-anki-btn"));
    await screen.findByTestId("review-anki-export-success");
    expect(requests.export_anki[0]).toMatchObject({ courseId: "c1", materialId: "m2" });
  });

  it("keeps image cards in review but disables text-only export for an image-only collection", async () => {
    mockIPC((cmd) => {
      if (cmd === "flashcards_list") return [{ id: "fc1", visual: true, tags: [] }];
      return [];
    });
    renderWithProviders(
      <ReviewPanel scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} />,
    );
    await screen.findByText(i18n.t("review.flashcards.allCaughtUp"));
    fireEvent.click(screen.getByTestId("review-card-tools-toggle"));
    expect(screen.getByTestId("review-export-anki-btn")).toBeDisabled();
  });

  it("reads only the legacy due queue by course and limits counts and exports to its one file", async () => {
    const due = vi.fn();
    const cards = vi.fn();
    const artifacts = vi.fn();
    const anki = vi.fn();
    const mindmap = vi.fn();
    vi.mocked(save).mockResolvedValue("C:\\tmp\\standalone.out");
    mockIPC((cmd, args) => {
      if (cmd === "review_due_cards") {
        due(args);
        return [CARD_1];
      }
      if (cmd === "flashcards_list") {
        cards(args);
        return [{ id: "fc1" }];
      }
      if (cmd === "artifacts_list") artifacts(args);
      if (cmd === "knowledge_graph_get") return GRAPH;
      if (cmd === "export_anki") {
        anki(args);
        return { outputPath: "cards.apkg", format: "apkg", cardCount: 1, bytesWritten: 120 };
      }
      if (cmd === "export_mindmap") {
        mindmap(args);
        return { outputPath: "map.html", format: "markmap_html", nodeCount: 2, bytesWritten: 120 };
      }
      return [];
    });
    renderWithProviders(
      <ReviewPanel scopeKind="course" scopeId="c1" courseId="c1" materialId="m1" materials={MATERIALS} />,
    );
    await screen.findByTestId("review-card-rc1");
    expect(due).toHaveBeenCalledWith(
      expect.objectContaining({ courseId: "c1", materialId: null, planId: null }),
    );
    expect(artifacts).toHaveBeenCalledWith(
      expect.objectContaining({ courseId: null, materialId: "m1", planId: null, stage: "review" }),
    );
    fireEvent.click(screen.getByTestId("review-card-tools-toggle"));
    fireEvent.click(screen.getByTestId("review-export-anki-btn"));
    await screen.findByTestId("review-anki-export-success");
    fireEvent.click(screen.getByTestId("review-subtab-graph"));
    await screen.findByTestId("kg-node-kp2");
    fireEvent.click(screen.getByTestId("kg-mindmap-export-btn"));
    await screen.findByTestId("kg-mindmap-export-success");
    expect(mindmap).toHaveBeenCalledWith(expect.objectContaining({
      req: expect.objectContaining({ materialId: "m1" }),
    }));
    const fileScope = expect.objectContaining({ courseId: "c1", materialId: "m1", planId: null });
    expect.soft(cards).toHaveBeenCalledWith(fileScope);
    expect.soft(anki).toHaveBeenCalledWith({ req: fileScope });
  });

  it("limits flashcard creation from a legacy course queue to the selected material", async () => {
    mockIPC(() => []);
    const start = vi.spyOn(api, "taskStartSkill").mockRejectedValue({ code: "review_unavailable" });
    renderWithProviders(
      <ReviewPanel scopeKind="course" scopeId="c1" courseId="c1" materialId="m1" materials={MATERIALS} />,
    );
    fireEvent.click(screen.getByTestId("review-generate-flashcards-btn"));
    await waitFor(() => expect(start).toHaveBeenCalledOnce());
    expect(start.mock.calls[0][0]).toMatchObject({
      skillId: "ks.review.flashcards",
      scopeKind: "material",
      scopeId: "m1",
    });
  });

  it.each(["cram", "study-guide"])(
    "estimates and starts %s on the file, even when the due cards use the legacy course",
    async (kind) => {
      mockIPC(() => []);
      const rows = decodeSourceList([source[0]]);
      const file = { ...MATERIALS[0], id: rows[0].materialId, pageCount: rows[0].pageCount };
      const read = vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
      const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
      const start = vi.spyOn(api, "reviewStart").mockRejectedValue({ code: "review_source_stale" });
      renderWithProviders(
        <ReviewPanel scopeKind="course" scopeId="c1" courseId="c1" materialId={file.id} materials={[file]} />,
      );
      fireEvent.click(screen.getByTestId("review-subtab-cram"));
      fireEvent.click(screen.getByTestId("review-generate-" + kind + "-btn"));
      const confirm = screen.getByTestId("review-doc-start-btn");
      await waitFor(() => expect(confirm).toBeEnabled());
      fireEvent.click(confirm);
      await waitFor(() => expect(start).toHaveBeenCalledOnce());
      expect(read).toHaveBeenCalledWith({ materialIds: [file.id] });
      const draft = estimate.mock.calls[0][0];
      expect(start.mock.calls[0][0]).toEqual({
        quoteId: quote.quoteId,
        digest: quote.digest,
        requestId: expect.any(String),
      });
      expect(draft).toMatchObject({ scopeKind: "material", scopeId: file.id });
      expect(draft.parts.map((part) => part.range.materialId)).toEqual([file.id]);
    },
  );

  it("does not widen the material queue when the standalone file is ambiguous", async () => {
    mockIPC(() => []);
    const due = vi.spyOn(api, "reviewDueCards").mockResolvedValue([CARD_1]);
    renderWithProviders(
      <ReviewPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materialId="m1"
        materials={[...MATERIALS, { ...MATERIALS[0], id: "other" }]}
      />,
    );
    await screen.findByTestId("review-card-rc1");
    expect(due).toHaveBeenCalledWith(expect.objectContaining({ courseId: "c1", materialId: "m1" }));
  });

  it.each([
    { kind: "material" as const, id: "m1", scope: { materialId: "m1" } },
    { kind: "plan" as const, id: "p1", scope: { planId: "p1" } },
  ])("keeps documents, the graph and the sprint in the requested $kind without redundant IDs", async ({ kind, id, scope }) => {
    mockIPC(() => []);
    const due = vi.spyOn(api, "reviewDueCards").mockResolvedValue([]);
    const list = vi.spyOn(api, "artifactsList").mockResolvedValue([]);
    const graph = vi.spyOn(api, "knowledgeGraphGet").mockResolvedValue(GRAPH);
    renderWithProviders(<ReviewPanel scopeKind={kind} scopeId={id} materials={MATERIALS} />);
    fireEvent.click(screen.getByTestId("review-subtab-graph"));
    await screen.findByTestId("kg-node-kp2");
    expect(due).toHaveBeenCalledWith(expect.objectContaining(scope));
    expect(list).toHaveBeenCalledWith(expect.objectContaining({ ...scope, courseId: null, stage: "review" }));
    expect(graph).toHaveBeenCalledWith(scope);
  });

  it("opens only the selected version and uses the exact base id instead of an unrelated task sibling", async () => {
    mockIPC(() => []);
    const read = vi
      .spyOn(api, "reviewGuideState")
      .mockResolvedValue(decodeGuideCards([cards.submitted]));
    const practice = vi.fn();
    const [general, other, personal] = ["base-id", "other-id", "personal-id"].map((id) => ({
      id,
      courseId: "c1",
      materialId: null,
      planId: null,
      taskId: "task",
      skillId: "ks.review.study-guide",
      stage: "review",
      outputType: "document",
      title: "Review",
      outLang: "zh-CN",
      detailTier: "standard",
      createdAt: 1,
      updatedAt: 1,
    }));
    vi.spyOn(api, "artifactsList").mockResolvedValue([general, other, personal]);
    const get = vi.spyOn(api, "artifactGet").mockImplementation(async (id) => ({
      summary: id === general.id ? general : personal,
      contentMd:
        id === general.id
          ? 'General notes\n\n:::question\n{"cardKey":"key-3","type":"short_answer","difficulty":"basic","stem":"Why?","options":[]}\n:::'
          : "Personal notes",
      sectionIds: [],
      citations: {},
      metadataJson: JSON.stringify({
        reviewV1:
          id === personal.id
            ? { ...artifact, kind: "personal", baseArtifactId: general.id }
            : artifact,
      }),
    }));
    renderWithProviders(
      <ReviewPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={MATERIALS}
        onOpenPractice={practice}
      />,
    );
    fireEvent.click(screen.getByTestId("review-subtab-cram"));
    await screen.findByText("General notes");
    expect(await screen.findByTestId("guide-original-1")).toHaveTextContent("C");
    expect(read.mock.calls).toEqual([[{ artifactId: general.id }]]);
    expect(practice).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("guide-retest"));
    expect(practice).toHaveBeenCalledWith();
    const menu = screen.getByLabelText(i18n.t("review.cram.selectArtifact"));
    expect(get.mock.calls).toEqual([[general.id]]);
    expect(menu).toHaveTextContent(personal.id);
    expect(screen.getByTestId("review-version")).toHaveTextContent(
      i18n.t("review.v1.generalVersion"),
    );
    fireEvent.change(menu, { target: { value: personal.id } });
    await screen.findByText("Personal notes");
    expect(screen.queryByTestId("guide-original-1")).toBeNull();
    expect(menu).toHaveValue(personal.id);
    expect(screen.getByTestId("review-version-base")).toHaveTextContent(general.id);
    expect(get.mock.calls).toEqual([[general.id], [personal.id]]);
    fireEvent.change(menu, { target: { value: other.id } });
    expect(await screen.findByTestId("review-version-error")).toHaveTextContent(
      i18n.t("errors.review_source_stale"),
    );
    expect(menu).toHaveValue(personal.id);
    expect(screen.getByText("Personal notes")).toBeVisible();
  });

  it.each(["cram","study-guide"])("opens only the shared form for %s, even on repeated clicks", async (id) => {
    const calls:string[]=[];
    mockIPC(cmd=>{calls.push(cmd);return [];});
    const start = vi.spyOn(api, "reviewStart");
    renderWithProviders(<ReviewPanel scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} />);
    fireEvent.click(screen.getByTestId("review-subtab-cram"));
    const button=screen.getByTestId("review-generate-"+id+"-btn");
    button.focus();
    fireEvent.click(button);
    fireEvent.click(button);
    expect(screen.queryAllByTestId("review-doc-generator-modal")).toHaveLength(1);
    expect(screen.getByTestId(id === "cram" ? "review-style-cram" : "review-primary-skill-ks.review.study-guide")).toHaveAttribute("aria-pressed", "true");
    expect(start).not.toHaveBeenCalled();
    expect(calls).not.toContain("skill_recommend_for_review");
    expect(calls).not.toContain("task_start_skill");
    fireEvent.keyDown(window,{key:"Escape"});
    expect(screen.queryByRole("dialog")).toBeNull();
    start.mockRestore();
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
    expect(screen.getByTestId("review-export-anki-btn")).not.toBeVisible();
    fireEvent.click(screen.getByTestId("review-card-tools-toggle"));
    expect(screen.getByTestId("review-export-anki-btn")).toBeVisible();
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

  it("renders accessible <kbd> keycaps, supports Enter flip, suppresses shortcuts in inputs/textareas/modals/buttons, and invalidates closed-loop caches", async () => {
    const card2: ReviewCardView = {
      ...CARD_1,
      id: "rc_next",
      flashcardId: "fc_next",
      front: "Integral of $\\cos x$?",
      back: "$\\sin x + C$",
    };
    let dueCards: ReviewCardView[] = [CARD_1, card2];
    const submittedRatings: Array<{ cardId: string; rating: number }> = [];

    mockIPC((cmd, args) => {
      if (cmd === "review_due_cards") return [...dueCards];
      if (cmd === "flashcards_list") return [];
      if (cmd === "artifacts_list") return [];
      if (cmd === "review_submit_rating") {
        const payload = args as { cardId: string; rating: 1 | 2 | 3 | 4 };
        submittedRatings.push(payload);
        dueCards = dueCards.filter((c) => c.id !== payload.cardId);
        return {
          card: { ...CARD_1, reps: 1, state: "review" },
          logId: "log_modal_guard",
          rating: payload.rating,
          elapsedDays: 0,
          scheduledDays: 3,
          nextDueAt: 99999999,
          stateBefore: "new",
          stateAfter: "review",
        };
      }
      return undefined;
    });

    const qc = createTestQueryClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");

    const { rerender } = render(
      <div>
        <textarea data-testid="external-focus-textarea" />
        <ReviewPanel key="review" scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} />
      </div>,
      {
        wrapper: ({ children }) => (
          <QueryClientProvider client={qc}>
            <MemoryRouter>{children}</MemoryRouter>
          </QueryClientProvider>
        ),
      },
    );

    await screen.findByTestId("review-card-rc1");

    // 1. Keycap hint on Show Answer button is aria-hidden="true"
    const showAnswerBtn = screen.getByTestId("review-show-answer-btn");
    const spaceKbd = within(showAnswerBtn).getByText("Space");
    expect(spaceKbd.tagName).toBe("KBD");
    expect(spaceKbd).toHaveAttribute("aria-hidden", "true");

    // 2. Focused interactive button must NOT double-fire Enter/Space flip
    const genBtn = screen.getByTestId("review-generate-flashcards-btn");
    genBtn.focus();
    fireEvent.keyDown(genBtn, { key: "Enter" });
    fireEvent.keyDown(window, { key: " ", code: "Space" });
    expect(screen.queryByTestId("review-card-back")).not.toBeInTheDocument();
    genBtn.blur();

    // 3. Focused textarea must suppress Space/Enter flip
    const extTextarea = screen.getByTestId("external-focus-textarea");
    extTextarea.focus();
    fireEvent.keyDown(extTextarea, { key: "Enter" });
    fireEvent.keyDown(window, { key: " ", code: "Space" });
    expect(screen.queryByTestId("review-card-back")).not.toBeInTheDocument();
    extTextarea.blur();

    // 4. Open modal dialog (role="dialog" aria-modal="true") suppresses flip & rating
    rerender(
      <div>
        <textarea data-testid="external-focus-textarea" />
        <div role="dialog" aria-modal="true" data-testid="mock-open-modal">
          Modal Overlay
        </div>
        <ReviewPanel key="review" scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} />
      </div>,
    );
    fireEvent.keyDown(window, { key: " ", code: "Space" });
    fireEvent.keyDown(window, { key: "Enter" });
    expect(screen.queryByTestId("review-card-back")).not.toBeInTheDocument();

    // 5. Removing modal restores non-button Enter flip and 1-4 rating + <kbd> badges
    rerender(
      <div>
        <textarea data-testid="external-focus-textarea" />
        <ReviewPanel key="review" scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} />
      </div>,
    );
    fireEvent.keyDown(window, { key: "Enter" });
    expect(await screen.findByTestId("review-card-back")).toBeInTheDocument();

    for (const r of [1, 2, 3, 4] as const) {
      const rateBtn = screen.getByTestId(`review-rate-${r}`);
      const kbd = within(rateBtn).getByText(String(r));
      expect(kbd.tagName).toBe("KBD");
      expect(kbd).toHaveAttribute("aria-hidden", "true");
    }

    // While flipped, mounting a modal blocks 1-4 rating
    rerender(
      <div>
        <div role="dialog" aria-modal="true" data-testid="mock-open-modal-2" />
        <ReviewPanel key="review" scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} />
      </div>,
    );
    fireEvent.keyDown(window, { key: "2" });
    expect(submittedRatings).toHaveLength(0);

    // Unmount modal and submit rating "2" via keyboard -> verifies all 6 closed-loop cache keys invalidated
    rerender(
      <div>
        <ReviewPanel key="review" scopeKind="course" scopeId="c1" courseId="c1" materials={MATERIALS} />
      </div>,
    );
    invalidateSpy.mockClear();
    fireEvent.keyDown(window, { key: "2" });
    await waitFor(() => expect(submittedRatings).toEqual([{ cardId: "rc1", rating: 2 }]));

    const invalidatedRoots = invalidateSpy.mock.calls.map(
      ([opts]) => (opts as { queryKey?: unknown[] })?.queryKey?.[0],
    );
    expect(invalidatedRoots).toEqual(
      expect.arrayContaining([
        "reviewDueCards",
        "knowledgeGraph",
        "prereqCheck",
        "todayTasks",
        "planSchedule",
        "homeDashboardSummary",
      ]),
    );
  });
});
