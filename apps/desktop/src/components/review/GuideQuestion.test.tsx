import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { api, type ArtifactSummary, type Material } from "@/lib/ipc";
import artifact from "@/lib/review-fixtures/artifact.json";
import cards from "@/lib/review-fixtures/cards.json";
import grades from "@/lib/review-fixtures/grades.json";
import {
  decodeGuideCard,
  decodeReviewMeta,
  decodeGradeItems,
  decodeGradeQuote,
  type GuideCardState,
} from "@/lib/reviewIpc";
import { renderWithProviders } from "@/test/testUtils";
import { DocRenderer } from "../DocRenderer";
import { GuidePractice } from "./GuideQuestion";

const id = (name: string) => screen.getByTestId(name);
const click = (name: string) => fireEvent.click(id(name));
const answer = (name: string, value: string) => fireEvent.change(id(name), { target: { value } });
function question(n: number, type = "short_answer", options: string[] = []) {
  return (
    ":::question\n" +
    JSON.stringify({
      cardKey: "key-" + n,
      stem: "Problem " + n,
      type,
      difficulty: "basic",
      options,
    }) +
    "\n:::"
  );
}
function guide(content: string, artifactId = "guide") {
  return (
    <main>
      <DocRenderer
        review={{ artifactId, meta: decodeReviewMeta(artifact), navigatePage: vi.fn() }}
        content={content}
      />
    </main>
  );
}
function state(n: number) {
  return decodeGuideCard({ ...cards.cards[0], cardKey: "key-" + n, questionId: "q" + n });
}
function mockGuide(initial: GuideCardState[]) {
  const stored = new Map(initial.map((card) => [card.questionId, card]));
  const read = vi
    .spyOn(api, "reviewGuideState")
    .mockImplementation(async () => [...stored.values()]);
  const send = vi.spyOn(api, "reviewAttemptEvent").mockImplementation(async (req) => {
    const current = stored.get(req.questionId)!;
    const n = req.questionId.slice(1);
    const started = { ...current, sessionId: req.sessionId, status: "started" };
    const next = decodeGuideCard(
      req.kind === "selfGrade"
        ? { ...current, status: "graded", source: "self", score: req.score }
        : req.kind === "submit"
          ? {
              ...started,
              status: "submitted",
              attemptId: "a" + n,
              answerJson: req.answerJson,
              answerKey: "Solution " + n,
              rubric: "Criteria " + n,
            }
          : req.kind === "reveal"
            ? { ...started, assisted: true, answerKey: "Solution " + n }
            : req.kind === "hint"
              ? { ...started, assisted: true }
              : started,
    );
    stored.set(req.questionId, next);
    return next;
  });
  const quote = vi
    .spyOn(api, "reviewGradeQuote")
    .mockImplementation(async (req) => decodeGradeQuote({ ...grades.quote, ...req }));
  const apply = vi.spyOn(api, "reviewGradeApply").mockImplementation(async ({ attemptIds }) =>
    decodeGradeItems(
      attemptIds.map((attemptId) => {
        if (attemptIds.length > 1 && attemptId === "a7") return grades.items[1];
        const q = "q" + attemptId.slice(1);
        const card = decodeGuideCard({
          ...stored.get(q),
          status: "graded",
          source: "ai",
          score: 0.9,
          feedback: "AI feedback " + q,
        });
        stored.set(q, card);
        return { attemptId, card, status: "done", code: null };
      }),
    ),
  );
  return { read, send, quote, apply, stored };
}
afterEach(() => {
  vi.restoreAllMocks();
});

describe("guide practice links", () => {
  const summary: ArtifactSummary = {
    id: "guide", taskId: "task", courseId: "course/1", materialId: "file&1", planId: null,
    skillId: "ks.review.study-guide", stage: "review", outputType: "document", title: "Guide",
    outLang: "zh-CN", detailTier: "standard", createdAt: 1, updatedAt: 1,
  };
  const standalone: Material = {
    id: "file&1", courseId: "course/1", kind: "pdf", title: "Notes", pageCount: 2,
    parseStatus: "ready", filePath: "", sha256: "", lang: null, visionUsed: false,
    visionSkippedReason: null, warnings: [], createdAt: 1, updatedAt: 1,
  };

  it("opens an implicit course's exact standalone file without flashing a dead course link", async () => {
    const list = vi.spyOn(api, "materialList").mockResolvedValue([standalone]);
    renderWithProviders(<GuidePractice summary={summary} />);
    expect(screen.queryByTestId("guide-retest")).toBeNull();
    expect(await screen.findByTestId("guide-retest")).toHaveAttribute(
      "href", "/files?tab=practice&materialId=file%261",
    );
    expect(list).toHaveBeenCalledWith({ onlyImplicit: true });
  });

  it("keeps the course route when no standalone record matches both identifiers", async () => {
    vi.spyOn(api, "materialList").mockResolvedValue([
      { ...standalone, id: "another" },
      { ...standalone, courseId: "other" },
    ]);
    renderWithProviders(<GuidePractice summary={summary} />);
    expect(await screen.findByTestId("guide-retest")).toHaveAttribute(
      "href", "/courses/course%2F1?tab=practice&materialId=file%261",
    );
  });

  it("lets the reader retry a failed scope lookup instead of guessing the course route", async () => {
    vi.spyOn(api, "materialList").mockRejectedValueOnce(new Error("offline")).mockResolvedValue([standalone]);
    renderWithProviders(<GuidePractice summary={summary} />);
    const retry = await screen.findByRole("button", { name: new RegExp(i18n.t("common.retry")) });
    expect(screen.queryByRole("link")).toBeNull();
    fireEvent.click(retry);
    expect(await screen.findByTestId("guide-retest")).toHaveAttribute(
      "href", "/files?tab=practice&materialId=file%261",
    );
  });

  it("skips file lookup for plan, whole-course and in-place practice", () => {
    const list = vi.spyOn(api, "materialList").mockResolvedValue([]);
    const onOpen = vi.fn();
    const view = renderWithProviders(<GuidePractice summary={{ ...summary, planId: "p/1" }} />);
    expect(id("guide-retest")).toHaveAttribute("href", "/plans/p%2F1?tab=practice");
    view.rerender(<GuidePractice summary={{ ...summary, materialId: null }} />);
    expect(id("guide-retest")).toHaveAttribute("href", "/courses/course%2F1?tab=practice");
    view.rerender(<GuidePractice summary={summary} onOpen={onOpen} />);
    click("guide-retest");
    expect(onOpen).toHaveBeenCalledOnce();
    expect(list).not.toHaveBeenCalled();
  });
});

describe("guide cards in a verified publication", () => {
  it("counts only bound questions and continues in document order without starting an attempt", async () => {
    const { send, quote, apply } = mockGuide([
      state(2),
      state(9),
      decodeGuideCard({ ...state(1), status: "started", sessionId: "s1" }),
      decodeGuideCard(cards.submitted),
    ]);
    const content = [3, 8, 1, 9, 9, 2].map((n) => question(n)).join("\n\n");
    renderWithProviders(guide(content));
    const input = await screen.findByTestId("guide-input-3");
    expect(screen.getAllByTestId("guide-progress")).toHaveLength(1);
    expect(id("guide-progress")).toHaveTextContent(
      i18n.t("review.v1.guideAnswered", { answered: 1, total: 3 }),
    );
    expect(id("guide-progress")).toHaveTextContent(i18n.t("review.v1.guidePendingSelf", { n: 1 }));
    expect(id("guide-continue")).toHaveAccessibleName(i18n.t("review.v1.guideContinue", { n: 3 }));
    const scroll = vi.spyOn(Element.prototype, "scrollIntoView");
    click("guide-continue");
    expect(input).toHaveFocus();
    expect(scroll).toHaveBeenCalledOnce();
    expect(send).not.toHaveBeenCalled();
    answer("guide-input-3", "A response");
    click("guide-submit-3");
    await screen.findByTestId("guide-score-3");
    await waitFor(() =>
      expect(id("guide-progress")).toHaveTextContent(
        i18n.t("review.v1.guideAnswered", { answered: 2, total: 3 }),
      ),
    );
    expect(id("guide-progress")).toHaveTextContent(i18n.t("review.v1.guidePendingSelf", { n: 2 }));
    click("guide-continue");
    expect(id("guide-read-6")).toHaveFocus();
    expect(send).toHaveBeenCalledOnce();
    expect(quote).not.toHaveBeenCalled();
    expect(apply).not.toHaveBeenCalled();
  });

  it("omits progress from plain text and legacy previews", () => {
    const { read } = mockGuide([]);
    const view = renderWithProviders(guide("Plain guide"));
    expect(screen.queryByTestId("guide-progress")).toBeNull();
    view.rerender(guide(':::question\n{"stem":"Old question","answer":"A"}\n:::'));
    expect(screen.getByText("Old question")).toBeVisible();
    expect(screen.queryByTestId("guide-progress")).toBeNull();
    expect(read).not.toHaveBeenCalled();
  });

  it("loads once, keeps ten original answers in place and charges only 3+7 then 7", async () => {
    const numbers = Array.from({ length: 10 }, (_, i) => i + 1);
    const { read, send, quote, apply } = mockGuide(numbers.map(state).reverse());
    const content = numbers.map((n) => question(n)).join("\n\n");
    const { container } = renderWithProviders(guide(content));
    const main = container.querySelector("main")!;
    main.scrollTop = 417;
    await screen.findByTestId("guide-read-10");
    expect(read.mock.calls).toEqual([[{ artifactId: "guide" }]]);
    expect(send).not.toHaveBeenCalled();
    for (const n of numbers) {
      click("guide-read-" + n);
      await screen.findByTestId("guide-input-" + n);
      answer("guide-input-" + n, "My response " + n);
      click("guide-submit-" + n);
      await screen.findByTestId("guide-score-" + n);
      answer("guide-score-" + n, "0.6");
      click("guide-self-" + n);
      expect(await screen.findByTestId("guide-source-" + n)).toHaveTextContent(
        i18n.t("practice.review.self"),
      );
    }
    expect(id("guide-progress")).toHaveTextContent(
      i18n.t("review.v1.guideAnswered", { answered: 10, total: 10 }),
    );
    expect(id("guide-progress")).not.toHaveTextContent(i18n.t("review.v1.guidePendingSelf", { n: 1 }));
    expect(screen.queryByTestId("guide-continue")).toBeNull();
    expect(screen.getAllByTestId(/^grade-a\d+$/)).toHaveLength(10);
    for (const n of [3, 7]) {
      expect(id("grade-a" + n)).toHaveAccessibleName(i18n.t("review.v1.guideNumber", { n }));
      click("grade-a" + n);
    }
    click("grade-quote");
    await screen.findByTestId("grade-confirm");
    expect(id("grade-usage")).toHaveTextContent("local-mock");
    expect(quote).toHaveBeenCalledWith({ attemptIds: ["a3", "a7"] });
    fireEvent.click(screen.getByRole("button", { name: i18n.t("common.cancel") }));
    expect(apply).not.toHaveBeenCalled();
    click("grade-quote");
    fireEvent.click(await screen.findByTestId("grade-confirm"));
    await screen.findByTestId("grade-retry-a7");
    await screen.findByText("AI feedback q3");
    expect(id("guide-source-3")).toHaveTextContent(i18n.t("practice.review.ai"));
    expect(id("guide-source-3")).toHaveTextContent(i18n.t("practice.review.self") + " 0.6");
    expect(id("guide-source-7")).toHaveTextContent(i18n.t("practice.review.self"));
    click("grade-retry-a7");
    fireEvent.click(await screen.findByTestId("grade-confirm"));
    await screen.findByText("AI feedback q7");
    expect(quote).toHaveBeenLastCalledWith({ attemptIds: ["a7"] });
    expect(apply.mock.calls).toEqual([
      [{ quoteId: "g", attemptIds: ["a3", "a7"] }],
      [{ quoteId: "g", attemptIds: ["a7"] }],
    ]);
    expect(send.mock.calls.filter(([req]) => req.kind === "submit")).toHaveLength(10);
    for (const n of numbers)
      expect(id("guide-original-" + n)).toHaveTextContent("My response " + n);
    expect(main.scrollTop).toBe(417);
    expect(container.querySelector("main")).toBe(main);
  });

  it("shows math in the active draft without sending, linking or expanding attachments", async () => {
    const { send } = mockGuide([decodeGuideCard({ ...state(1), status: "started", sessionId: "s1" })]);
    renderWithProviders(guide(question(1)));
    const input = await screen.findByTestId("guide-input-1");
    const text = "x_i^2 和 $10^{-3}$ ![图](https://example.org/x.png)";
    answer("guide-input-1", text);
    const preview = screen.getByTestId("guide-draft-preview-1");
    expect(preview.querySelector("msubsup")).not.toBeNull();
    expect(preview.querySelector("msup")).not.toBeNull();
    expect(preview.querySelector("img, a, .katex-error")).toBeNull();
    expect(input).toHaveValue(text);
    expect(send).not.toHaveBeenCalled();
    answer("guide-input-1", "普通文本");
    expect(screen.queryByTestId("guide-draft-preview-1")).toBeNull();
  });

  it("typesets submitted work, the key, grading criteria and feedback without changing the submission", async () => {
    const answerJson = JSON.stringify({ text: "x_i^2 + Q_{n+1}" });
    const restored = decodeGuideCard({
      ...cards.submitted,
      status: "graded",
      source: "ai",
      score: 0.5,
      answerJson,
      answerKey: String.raw`$\frac{x_i^2}{N}$`,
      rubric: "检查 I_OHmax 与 10^{-3}",
      feedback: String.raw`记得对 $\overline{Q_{n+1}}$ 取反。`,
    });
    const { stored, send } = mockGuide([restored]);
    const { container } = renderWithProviders(guide(question(3)));
    const original = await screen.findByTestId("guide-original-1");
    expect(original.querySelector("msubsup")).not.toBeNull();
    expect(container.querySelector("mfrac")).not.toBeNull();
    expect(container.querySelector("mover")).not.toBeNull();
    expect(container.querySelector("msup")).not.toBeNull();
    expect(container.querySelectorAll("msub").length).toBeGreaterThanOrEqual(3);
    expect(container.querySelector(".katex-error")).toBeNull();
    expect(stored.get(restored.questionId)?.answerJson).toBe(answerJson);
    expect(send).not.toHaveBeenCalled();
  });

  it("warns only on restored attempts with uncertain grading, before another paid confirmation", async () => {
    const pending = decodeGuideCard({ ...cards.submitted, gradeUncertain: true });
    const self = decodeGuideCard({
      ...cards.submitted,
      cardKey: "key-7",
      questionId: "q7",
      sessionId: "s7",
      attemptId: "a7",
      status: "graded",
      score: 0.6,
      source: "self",
      gradeUncertain: true,
    });
    const other = decodeGuideCard({
      ...cards.submitted,
      cardKey: "key-5",
      questionId: "q5",
      sessionId: "s5",
      attemptId: "a5",
    });
    const { quote, apply } = mockGuide([pending, other, self]);
    renderWithProviders(guide([7, 3, 5].map((n) => question(n)).join("\n\n")));
    await screen.findByTestId("grade-a7");
    const warning = i18n.t("practice.review.gradeUncertain");
    expect(id("grade-uncertain-a7")).toHaveTextContent(warning);
    expect(id("grade-uncertain-a3")).toHaveTextContent(warning);
    expect(screen.queryByTestId("grade-uncertain-a5")).toBeNull();
    expect(id("guide-source-1")).toHaveTextContent(i18n.t("practice.review.self"));
    expect(quote).not.toHaveBeenCalled();
    click("grade-a7");
    click("grade-quote");
    await screen.findByTestId("grade-confirm");
    expect(id("grade-uncertain-a7")).toBeVisible();
    expect(quote).toHaveBeenCalledWith({ attemptIds: ["a7"] });
    fireEvent.click(screen.getByRole("button", { name: i18n.t("common.cancel") }));
    expect(apply).not.toHaveBeenCalled();
  });

  it("keeps the previous AI grade and warns after reopening a lost regrade until a new receipt arrives", async () => {
    const previous = decodeGuideCard(grades.items[0].card);
    const { apply, stored } = mockGuide([previous]);
    apply.mockImplementationOnce(async () => {
      stored.set(previous.questionId, { ...previous, gradeUncertain: true });
      return decodeGradeItems([
        { attemptId: "a3", status: "failed", code: "review_usage_uncertain", card: null },
      ]);
    });
    const ui = guide(question(3));
    const first = renderWithProviders(ui);
    fireEvent.click(await screen.findByTestId("grade-a3"));
    click("grade-quote");
    fireEvent.click(await screen.findByTestId("grade-confirm"));
    await screen.findByTestId("grade-uncertain-a3");
    expect(screen.queryByTestId("grade-retry-a3")).toBeNull();
    first.unmount();

    renderWithProviders(ui);
    await screen.findByTestId("grade-a3");
    expect(id("guide-source-1")).toHaveTextContent(i18n.t("practice.review.ai") + " 0.9");
    expect(screen.getByText("Both conditions present")).toBeVisible();
    expect(id("grade-uncertain-a3")).toHaveAttribute("role", "alert");
    expect(apply).toHaveBeenCalledTimes(1);
    apply.mockImplementationOnce(async () => {
      const updated = { ...previous, score: 0.8, feedback: "Updated feedback" };
      stored.set(previous.questionId, updated);
      return decodeGradeItems([{ ...grades.items[0], card: updated }]);
    });
    click("grade-a3");
    click("grade-quote");
    fireEvent.click(await screen.findByTestId("grade-confirm"));
    await screen.findByText("Updated feedback");
    expect(screen.queryByTestId("grade-uncertain-a3")).toBeNull();
    expect(apply).toHaveBeenCalledTimes(2);
  });

  it("holds help until a receipt, replays a failed submission and restores it without resubmitting", async () => {
    const { send } = mockGuide([state(3)]);
    const ui = guide(question(3));
    const first = renderWithProviders(ui);
    fireEvent.click(await screen.findByTestId("guide-read-1"));
    await screen.findByTestId("guide-input-1");
    expect(send).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "read",
        artifactId: "guide",
        cardKey: "key-3",
        questionId: "q3",
      }),
    );
    send.mockRejectedValueOnce({ code: "review_request_conflict", message: "" });
    click("guide-hint-1");
    await screen.findByRole("alert");
    expect(screen.queryByText(i18n.t("review.v1.guideHintText"))).toBeNull();
    click("guide-hint-1");
    await screen.findByText(i18n.t("review.v1.guideHintText"));
    expect(send.mock.calls[1]).toEqual(send.mock.calls[2]);
    send.mockRejectedValueOnce({ code: "review_request_conflict", message: "" });
    click("guide-reveal-1");
    await screen.findByRole("alert");
    expect(screen.queryByText("Solution 3")).toBeNull();
    click("guide-reveal-1");
    await screen.findByText("Solution 3");
    answer("guide-input-1", "my answer");
    send.mockRejectedValueOnce({ code: "review_request_conflict", message: "" });
    click("guide-submit-1");
    await screen.findByRole("alert");
    expect(id("guide-input-1")).toHaveValue("my answer");
    click("guide-submit-1");
    await screen.findByTestId("guide-score-1");
    expect(send.mock.calls[5]).toEqual(send.mock.calls[6]);
    expect(new Set(send.mock.calls.map(([req]) => req.sessionId)).size).toBe(1);
    first.unmount();
    renderWithProviders(ui);
    await screen.findByText("Criteria 3");
    expect(id("guide-original-1")).toHaveTextContent("my answer");
    expect(id("guide-progress")).toHaveTextContent(
      i18n.t("review.v1.guideAnswered", { answered: 1, total: 1 }),
    );
    expect(id("guide-progress")).toHaveTextContent(i18n.t("review.v1.guidePendingSelf", { n: 1 }));
    expect(screen.queryByTestId("guide-continue")).toBeNull();
    expect(screen.getByText(i18n.t("review.v1.guideHelped"))).toBeVisible();
    answer("guide-score-1", "1.5");
    expect(id("guide-self-1")).toBeDisabled();
    answer("guide-score-1", "0");
    click("guide-self-1");
    await screen.findByTestId("guide-source-1");
    expect(send.mock.lastCall?.[0]).toMatchObject({
      sessionId: send.mock.calls[0][0].sessionId,
      kind: "selfGrade",
      score: 0,
    });
    click("guide-restart-1");
    expect(id("guide-read-1")).toBeEnabled();
    expect(id("guide-progress")).toHaveTextContent(
      i18n.t("review.v1.guideAnswered", { answered: 0, total: 1 }),
    );
    click("guide-continue");
    expect(id("guide-read-1")).toHaveFocus();
    expect(screen.queryByText("Solution 3")).toBeNull();
  });

  it("isolates late grading from another version with the same card key, even after a failed read", async () => {
    const { read, apply } = mockGuide([decodeGuideCard(cards.submitted)]);
    read.mockRejectedValueOnce({ code: "review_source_stale", message: "" });
    const ui = renderWithProviders(guide(question(3)));
    fireEvent.click(await screen.findByTestId("guide-retry"));
    fireEvent.click(await screen.findByTestId("grade-a3"));
    click("grade-quote");
    let release!: () => void;
    apply.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = () => resolve(decodeGradeItems([grades.items[0]]));
        }),
    );
    fireEvent.click(await screen.findByTestId("grade-confirm"));
    await waitFor(() => expect(apply).toHaveBeenCalledOnce());
    read.mockResolvedValue([{ ...state(3), questionId: "other-question" }]);
    ui.rerender(guide(question(3), "other"));
    await screen.findByTestId("guide-read-1");
    await act(async () => release());
    expect(read).toHaveBeenCalledWith({ artifactId: "other" });
    expect(screen.queryByText("Both conditions present")).toBeNull();
    expect(screen.queryByTestId("grade-a3")).toBeNull();
    expect(screen.queryByTestId("guide-original-1")).toBeNull();
  });
  it("restores the same question under a different authorized card key and never opens an unsubmitted answer from a mismatched receipt", async () => {
    const { read, send } = mockGuide([state(3)]);
    const view = renderWithProviders(guide(question(3)));
    fireEvent.click(await screen.findByTestId("guide-read-1"));
    await screen.findByTestId("guide-input-1");
    answer("guide-input-1", "cross-publication");
    click("guide-submit-1");
    await screen.findByTestId("guide-score-1");
    const sessionId = send.mock.calls[0][0].sessionId;
    read.mockResolvedValue([
      decodeGuideCard({
        ...cards.submitted,
        cardKey: "key-5",
        sessionId,
        answerJson: JSON.stringify({ text: "cross-publication" }),
      }),
    ]);
    view.rerender(guide(question(5), "second-guide"));
    expect(await screen.findByTestId("guide-original-1")).toHaveTextContent("cross-publication");
    answer("guide-score-1", "0.8");
    send.mockImplementationOnce(async (req) =>
      decodeGuideCard({
        ...cards.submitted,
        cardKey: "wrong",
        sessionId: req.sessionId,
        status: "graded",
        source: "self",
        score: req.score,
        feedback: "Private feedback",
      }),
    );
    click("guide-self-1");
    await waitFor(() => expect(send).toHaveBeenCalledTimes(3));
    expect(send.mock.lastCall?.[0]).toMatchObject({
      questionId: "q3",
      artifactId: "second-guide",
      cardKey: "key-5",
      kind: "selfGrade",
      sessionId,
    });
    await waitFor(() => expect(screen.queryByTestId("guide-self-1")).not.toBeDisabled());
    expect(screen.queryByText("Private feedback")).toBeNull();
    expect(id("guide-original-1")).toHaveTextContent("cross-publication");
  });

  it("preserves math in raw option values when submitting a multi-selection", async () => {
    const { send } = mockGuide([state(3)]);
    const options = ["A. \\(x\\)", "B. \\(y\\)"];
    renderWithProviders(guide(question(3, "multi_choice", options)));
    fireEvent.click(await screen.findByTestId("guide-read-1"));
    const [a, b] = await screen.findAllByRole("checkbox");
    fireEvent.click(b);
    fireEvent.click(a);
    click("guide-submit-1");
    await screen.findByTestId("guide-original-1");
    expect(send.mock.lastCall?.[0].answerJson).toBe(JSON.stringify({ selected: options }));
  });

  it("submits the actual option for an objective question and excludes it from selection", async () => {
    const { send, stored } = mockGuide([state(3)]);
    renderWithProviders(guide(question(3, "single_choice", ["A. First", "B. Second"])));
    fireEvent.click(await screen.findByTestId("guide-read-1"));
    fireEvent.click(await screen.findByRole("radio", { name: "B. Second" }));
    send.mockImplementationOnce(async (req) => {
      const graded = decodeGuideCard({
        ...cards.submitted,
        sessionId: req.sessionId,
        answerJson: req.answerJson,
        status: "graded",
        score: 1,
        source: "objective",
      });
      stored.set(req.questionId, graded);
      return graded;
    });
    click("guide-submit-1");
    expect(await screen.findByTestId("guide-source-1")).toHaveTextContent(
      i18n.t("practice.review.objective"),
    );
    expect(send.mock.lastCall?.[0].answerJson).toBe(JSON.stringify({ selected: "B. Second" }));
    expect(screen.queryByTestId("grade-a3")).toBeNull();
  });
});
