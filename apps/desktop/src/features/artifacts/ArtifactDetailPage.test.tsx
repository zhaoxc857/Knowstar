import i18n from "@/i18n";
import { afterEach, expect, it, vi } from "vitest";
import { fireEvent, screen } from "@testing-library/react";
import { api } from "@/lib/ipc";
import { decodeGuideCards } from "@/lib/reviewIpc";
import artifact from "@/lib/review-fixtures/artifact.json";
import cards from "@/lib/review-fixtures/cards.json";
import { renderWithProviders } from "@/test/testUtils";
import { ArtifactDetailPage } from "./ArtifactDetailPage";

afterEach(() => {
  vi.restoreAllMocks();
});
it("restores a guide attempt in the detail reader and keeps its practice link scoped to the plan", async () => {
  const read = vi
    .spyOn(api, "reviewGuideState")
    .mockResolvedValue(decodeGuideCards([cards.submitted]));
  vi.spyOn(api, "artifactGet").mockResolvedValue({
    summary: {
      id: "guide",
      taskId: "t",
      courseId: "digital",
      materialId: null,
      planId: "p1",
      skillId: "ks.review.study-guide",
      stage: "review",
      outputType: "document",
      title: "Guide",
      outLang: "zh-CN",
      detailTier: "standard",
      createdAt: 1,
      updatedAt: 1,
    },
    contentMd:
      '# Practice\n\n- [ ] Check signs\n\n:::question\n{"cardKey":"key-3","type":"short_answer","difficulty":"basic","stem":"Why?","options":[]}\n:::',
    metadataJson: JSON.stringify({ reviewV1: artifact }),
    sectionIds: [],
    citations: {},
  });
  renderWithProviders(<ArtifactDetailPage />, {
    path: "/artifacts/:artifactId",
    route: "/artifacts/guide",
  });
  expect(await screen.findByTestId("guide-original-1")).toHaveTextContent("C");
  const task = screen.getByRole("checkbox", { name: "Check signs" });
  expect(task).toBeEnabled();
  fireEvent.click(task);
  expect(task).toBeChecked();
  fireEvent.click(screen.getByRole("button", { name: i18n.t("artifacts.jumpExercise") }));
  expect(screen.getByTestId("question-preview-card")).toHaveFocus();
  expect(screen.queryByText(/仍可阅读/)).toBeNull();
  expect(read.mock.calls).toEqual([[{ artifactId: "guide" }]]);
  expect(screen.getByTestId("guide-retest")).toHaveAttribute("href", "/plans/p1?tab=practice");
  expect(screen.getByTestId("guide-self-1")).toBeDisabled();
});
