import { fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { api, type AttemptView, type KnowledgeGraphNode, type QuestionView } from "@/lib/ipc";
import type { StageView } from "@/lib/reviewIpc";
import { renderWithProviders } from "@/test/testUtils";
import { KnowledgeGraphView } from "./KnowledgeGraphView";

const node = (id: string, courseId: string): KnowledgeGraphNode => ({
  id, courseId, title: "同名知识点", summary: "", difficulty: 1, importance: 1,
  masteryScore: 0.98, tier: "mastered", attemptCount: 2, accuracy: 1,
  openMistakeCount: 0, dueCardCount: 1, chunkIds: [],
});
const stage = (kpId: string): StageView => ({
  kpId, stage: "retained", source: "self", attemptId: "a2", evidenceIds: ["a1", "a2"],
  dueAt: 86_400_000, needsPractice: true, ruleVersion: "v1",
});

beforeEach(async () => {
  await i18n.changeLanguage("zh-CN");
});
afterEach(() => vi.restoreAllMocks());

it("groups a plan by course, preserving the selected point and its original evidence", async () => {
  vi.spyOn(api, "knowledgeGraphGet").mockResolvedValue({
    courseId: "", nodes: [node("k1", "c1"), node("k2", "c2"), node("k3", "c1")], edges: [],
  });
  const stages = vi.spyOn(api, "reviewStages").mockImplementation(async ({ courseId, kpIds }) =>
    kpIds.map((id) => courseId === "c2" ? stage(id) : {
      ...stage(id), stage: "unseen", source: null, attemptId: null, evidenceIds: [],
      needsPractice: false, dueAt: null,
    }),
  );
  const attempts = vi.spyOn(api, "attemptsList").mockResolvedValue([
    { id: "a2", questionId: "q2", answerJson: '{"text":"我的解答"}', score: 0.9, maxScore: 1, createdAt: 5 },
    { id: "a1", questionId: "q1", answerJson: '{"selected":["A"]}', score: 1, maxScore: 1, createdAt: 1 },
    { id: "other", questionId: "unrelated", answerJson: '{"text":"无关作答"}' },
  ] as AttemptView[]);
  const question = vi.spyOn(api, "questionGet").mockImplementation(async (id) => ({
    id, courseId: "c2", kpIds: ["k2"], stem: "原题 " + id,
  } as QuestionView));
  renderWithProviders(<KnowledgeGraphView planId="p" />);
  const detail = within(await screen.findByTestId("kg-node-detail"));
  expect(await detail.findByText("旧记录未核实独立作答")).toBeInTheDocument();
  expect(detail.queryByText(i18n.t("review.graph.tiers.mastered"))).toBeNull();
  expect(stages).toHaveBeenCalledWith({ planId: "p", courseId: "c1", kpIds: ["k1", "k3"] });
  expect(stages).toHaveBeenCalledWith({ planId: "p", courseId: "c2", kpIds: ["k2"] });
  fireEvent.click(screen.getByTestId("kg-node-k2"));
  expect(await detail.findByText("间隔复测通过（自评）")).toBeInTheDocument();
  expect(detail.getByText("仍需练习")).toBeInTheDocument();
  expect(detail.getByText(/下次复测/)).toBeInTheDocument();
  expect(attempts).not.toHaveBeenCalled();
  fireEvent.click(detail.getByRole("button", { name: "查看作答" }));
  expect(await detail.findByText("我的解答")).toBeInTheDocument();
  expect(detail.getByText("原题 q1")).toBeInTheDocument();
  expect(detail.getByText("原题 q2")).toBeInTheDocument();
  expect(detail.queryByText("无关作答")).toBeNull();
  expect(attempts).toHaveBeenCalledWith({ courseId: "c2" });
  expect(question).toHaveBeenCalledTimes(2);
  fireEvent.click(screen.getByTestId("kg-node-k1"));
  expect(detail.queryByText("我的解答")).toBeNull();
});


it("typesets the complete formula in the graph and in the selected point", async () => {
  const point = { ...node("k", "c"), title: "低有效 $Q_0^{n+1}$", summary: "阈值 U_{OH}" };
  vi.spyOn(api, "knowledgeGraphGet").mockResolvedValue({ courseId: "c", nodes: [point], edges: [] });
  vi.spyOn(api, "reviewStages").mockResolvedValue([]);
  renderWithProviders(<KnowledgeGraphView materialId="m" />);
  const tile = await screen.findByTestId("kg-node-k");
  expect(tile.querySelector("msubsup")).not.toBeNull();
  fireEvent.click(tile);
  const detail = await screen.findByTestId("kg-node-detail");
  expect(detail.querySelector("msubsup")).not.toBeNull();
  expect(detail.querySelector("msub")).not.toBeNull();
  expect(detail.querySelector(".katex-error")).toBeNull();
});

it("keeps material scope and rejects evidence pointing outside the course", async () => {
  vi.spyOn(api, "knowledgeGraphGet").mockResolvedValue({
    courseId: "c", nodes: [node("k", "c")], edges: [],
  });
  const stages = vi.spyOn(api, "reviewStages").mockResolvedValue([{ ...stage("k"), evidenceIds: ["a2"] }]);
  vi.spyOn(api, "attemptsList").mockResolvedValue([
    { id: "a2", questionId: "q", answerJson: '{"text":"错误作答"}' },
  ] as AttemptView[]);
  vi.spyOn(api, "questionGet").mockResolvedValue({
    id: "q", courseId: "foreign", materialId: "m", kpIds: ["k"], stem: "课程外",
  } as QuestionView);
  renderWithProviders(<KnowledgeGraphView materialId="m" />);
  fireEvent.click(await screen.findByRole("button", { name: "查看作答" }));
  expect(stages).toHaveBeenCalledWith({ materialId: "m", courseId: "c", kpIds: ["k"] });
  expect(await screen.findByText("此作答暂不可用")).toBeInTheDocument();
  expect(screen.queryByText("课程外")).toBeNull();
  expect(screen.queryByText("错误作答")).toBeNull();
});
