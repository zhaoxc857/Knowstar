import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, renderHook, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { renderWithProviders } from "@/test/testUtils";
import { ReviewPanel } from "./ReviewPanel";
import { ReviewSprint } from "./ReviewSprint";
import { useReviewSeconds } from "./useReviewSeconds";

const card = {
  id: "first", courseId: "c", kpId: "kp", front: "First prompt", back: "First answer",
  state: "review", dueAt: Date.now() - 86_400_000, lapses: 0, reps: 1, tags: [],
};
const mistake = {
  id: "m", courseId: "c", stem: "Try again", status: "open", kpId: "kp",
  errorType: "concept_unclear", createdAt: Date.now(), updatedAt: Date.now(), variantQuestionIds: [],
};
const reviewed = { ...mistake, id: "reviewed", status: "reviewed", variantQuestionIds: ["v"] };
const question = {
  id: "v", courseId: "c", kind: "single_choice", source: "variant", stem: "Verify understanding",
  options: ["Water", "Air"], kpIds: [], answerKey: "Water", difficulty: "medium",
};

function panel(materialId = "file") {
  return (
    <ReviewPanel scopeKind="material" scopeId={materialId} courseId="c" materialId={materialId} materials={[]} />
  );
}

function StandaloneSprint() {
  const scope = { courseId: "c", planId: null };
  return <ReviewSprint scope={scope} />;
}

async function start() {
  const button = await screen.findByTestId("sprint-start");
  await waitFor(() => expect(button).toBeEnabled());
  fireEvent.click(button);
  return screen.getByTestId("sprint-session");
}

describe("Review sprint", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    localStorage.clear();
    await act(async () => { await i18n.changeLanguage("zh-CN"); });
  });

  it("renders one set of labels for an incorrect study guide question", async () => {
    mockIPC((cmd) => {
      if (cmd === "mistakes_list") return [{ ...mistake, questionId: "q" }];
      if (cmd === "question_get") return { ...question, id: "q", options: ["A. 4", "B. 20", "C. 6", "D. 10"] };
      return [];
    });
    renderWithProviders(<StandaloneSprint />);
    const session = within(await start());
    const task = await session.findByTestId("sprint-mistake-m");
    await waitFor(() => expect(task).toHaveTextContent("20"));
    expect(task.textContent?.match(/A\./g)).toHaveLength(1);
    expect(task.textContent?.match(/D\./g)).toHaveLength(1);
    expect(task).toHaveTextContent("10");
  });

  it("widens only the card query when an older standalone file shares its course queue", async () => {
    const requests: Record<string, unknown[]> = {};
    mockIPC((cmd, args) => {
      (requests[cmd] ??= []).push(args);
      if (cmd === "review_due_cards") return [card];
      if (cmd === "mistakes_list") return [reviewed];
      if (cmd === "questions_list") return [question];
      return [];
    });
    renderWithProviders(
      <ReviewSprint scope={{ courseId: "c", planId: null, materialId: "f" }}
        dueScope={{ courseId: "c", planId: null }} />,
    );
    await screen.findByText("变式 1");
    expect(requests.review_due_cards).toEqual([expect.objectContaining({ courseId: "c", materialId: null })]);
    expect(requests.mistakes_list[0]).toMatchObject({ courseId: "c", materialId: "f" });
    expect(requests.questions_list[0]).toMatchObject({ materialId: "f", source: "variant" });
  });

  it("previews the actual queue and keeps its order across ratings and mistake updates", async () => {
    const priority = { ...card, id: "priority", front: "Harder prompt", lapses: 3, meanSeconds: 36 };
    const requests: Record<string, unknown[]> = {};
    let rated = false;
    let done = false;
    mockIPC((cmd, args) => {
      (requests[cmd] ??= []).push(args);
      if (cmd === "review_due_cards") return rated ? [card] : [card, priority];
      if (cmd === "review_submit_rating") {
        rated = true;
        return { card: priority, rating: 3 };
      }
      if (cmd === "mistakes_list") return done ? [] : [
        { ...mistake, answerKey: "Check this result", sourceImagePath: "image.png" }, reviewed,
      ];
      if (cmd === "mistake_read_image") return "data:image/png;base64,AA==";
      if (cmd === "mistake_update_status") {
        if (requests[cmd].length === 1) throw new Error("retry");
        done = true;
        return { ...mistake, status: "reviewed" };
      }
      if (cmd === "questions_list") return [question];
      if (cmd === "question_get") return question;
      if (cmd === "question_submit_attempt") return {
        questionId: "v", score: 1, maxScore: 1, isCorrect: true, gradingMode: "objective",
        rubricBreakdown: [], feedback: "Correct",
      };
      return [];
    });

    renderWithProviders(panel());
    await screen.findByTestId("review-card-first");
    const preview = within(await screen.findByTestId("review-sprint"));
    await preview.findByText("变式 1");
    expect(requests.review_due_cards[0]).toMatchObject({ materialId: "file", limit: 1000 });
    expect(requests.mistakes_list[0]).toMatchObject({ materialId: "file" });
    expect(requests.questions_list[0]).toMatchObject({ materialId: "file", source: "variant" });
    fireEvent.click(preview.getByText("查看顺序和理由"));
    expect(preview.getAllByRole("listitem")[0]).toHaveTextContent("Harder prompt");
    expect(preview.getAllByRole("listitem")[0]).toHaveTextContent("曾遗忘 3 次 · 逾期 1 天 · 同一知识点有 1 道待复盘错题");
    expect(preview.getByText("预计 4 分 36 秒")).toBeVisible();
    const session = within(await start());
    expect(session.getByTestId("review-card-priority")).toBeVisible();
    expect(session.getByText(/36 秒.*按你的用时估算/)).toBeVisible();
    fireEvent.click(session.getByTestId("review-show-answer-btn"));
    fireEvent.click(session.getByTestId("review-rate-3"));

    await session.findByTestId("sprint-mistake-m");
    expect(requests.review_submit_rating).toEqual([expect.objectContaining({ cardId: "priority", rating: 3 })]);
    expect(requests.mistake_read_image).toBeUndefined();
    fireEvent.click(session.getByText("查看原图"));
    expect(await session.findByAltText("拍照 / OCR")).toBeVisible();
    expect(requests.mistake_read_image).toEqual([{ mistakeId: "m" }]);
    expect(session.queryByText("Check this result")).not.toBeInTheDocument();
    fireEvent.click(session.getByTestId("sprint-compare"));
    expect(session.getByText("Check this result")).toBeVisible();
    expect(requests.mistake_update_status).toBeUndefined();
    fireEvent.click(session.getByTestId("sprint-mark-reviewed"));
    await session.findByRole("alert");
    fireEvent.click(session.getByTestId("sprint-mark-reviewed"));

    await session.findByTestId("quiz-question-v");
    expect(requests.mistake_update_status.at(-1)).toEqual({ req: { mistakeId: "m", status: "reviewed" } });
    expect(session.queryByTestId("quiz-socratic-hint-btn")).not.toBeInTheDocument();
    fireEvent.click(session.getAllByRole("radio")[0]);
    fireEvent.click(session.getByTestId("quiz-submit-btn"));
    await session.findByTestId("quiz-latest-result");
    expect(session.getByTestId("quiz-submit-btn")).toBeDisabled();
    expect(requests.question_submit_attempt).toEqual([{ questionId: "v", answerJson: JSON.stringify({ selected: "Water" }) }]);
    const next = session.getByRole("button", { name: "继续" });
    await waitFor(() => expect(next).toBeEnabled());
    fireEvent.click(next);
    expect(session.getByTestId("review-card-first")).toBeVisible();
    fireEvent.click(session.getByRole("button", { name: "跳过" }));
    expect(screen.getByTestId("sprint-summary")).toHaveTextContent("完成 3 / 4 项 · 跳过 1 项");
    expect(requests.review_due_cards).toHaveLength(1);
    fireEvent.click(screen.getByText("返回复习"));
    await screen.findByTestId("review-card-first");
    await waitFor(() => expect(requests.review_due_cards).toHaveLength(2));
    expect(requests.review_submit_rating).toHaveLength(1);
    expect(requests.practice_generate).toBeUndefined();
    expect(requests.task_start_skill).toBeUndefined();
  });

  it("uses the plan across courses and labels the count conservatively at the query cap", async () => {
    const requests: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "review_due_cards" || cmd === "mistakes_list") requests.push(args);
      if (cmd === "review_due_cards") {
        return Array.from({ length: 1000 }, (_, i) => ({ ...card, id: String(i) }));
      }
      return [];
    });
    renderWithProviders(<ReviewPanel scopeKind="plan" scopeId="p" planId="p" courseId="c" materials={[]} />);
    expect(await screen.findByTestId("sprint-deferred")).toHaveTextContent("至少 970 项");
    expect(requests).toHaveLength(2);
    for (const args of requests) expect(args).toMatchObject({ courseId: null, planId: "p", materialId: null });
    fireEvent.click(screen.getByTestId("sprint-minutes-30"));
    expect(screen.getByTestId("sprint-deferred")).toHaveTextContent("至少 940 项");
    const session = within(await start());
    expect(session.getByRole("heading")).toHaveTextContent("1 / 60");
    fireEvent.click(session.getByText("结束本轮"));
    expect(screen.getByTestId("sprint-summary")).toHaveTextContent("完成 0 / 60 项");
  });

  it("sends measured card time only when the learner rates and uses it on subsequent cards", async () => {
    // The rated card supplies the third timing needed for the median pace.
    localStorage.setItem("knowstar.review.seconds.card", "[4,9]");
    const clock = vi.spyOn(performance, "now").mockReturnValue(1000);
    const writes: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "review_due_cards") return [{ ...card, id: writes.length ? "second" : "first" }];
      if (cmd === "review_submit_rating") {
        writes.push(args);
        return { card, rating: 3 };
      }
      return [];
    });
    renderWithProviders(panel());
    fireEvent.click(await screen.findByTestId("review-show-answer-btn"));
    expect(writes).toEqual([]);
    clock.mockReturnValue(7400);
    fireEvent.click(screen.getByTestId("review-rate-3"));
    await screen.findByTestId("review-card-second");
    expect(writes).toEqual([{ cardId: "first", rating: 3, elapsedSeconds: 6 }]);
    expect(screen.getByText("预计 6 秒")).toBeVisible();
  });

  it("fits a custom budget, exposes the deferred count, and discards a session when switching files", async () => {
    const writes: string[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "review_due_cards") {
        const { materialId } = args as { materialId: string };
        return materialId === "file" ? [{ ...card, meanSeconds: 75 }, { ...card, id: "second", meanSeconds: 80 }] : [];
      }
      if (cmd.includes("submit") || cmd.includes("update")) writes.push(cmd);
      return [];
    });
    await i18n.changeLanguage("en-US");
    const view = renderWithProviders(panel());
    fireEvent.click(await screen.findByTestId("sprint-minutes-custom"));
    const minutes = screen.getByRole("spinbutton", { name: "Available time in minutes" });
    fireEvent.change(minutes, { target: { value: "2.5" } });
    expect(minutes).toHaveAttribute("aria-invalid", "true");
    expect(screen.getByTestId("sprint-start")).toBeDisabled();
    fireEvent.change(minutes, { target: { value: "1" } });
    expect(screen.getByText(/No whole task fits/)).toBeVisible();
    expect(screen.getByTestId("sprint-start")).toBeDisabled();
    fireEvent.click(screen.getByTestId("sprint-deferred"));
    expect(screen.getAllByText("Longer than the entire sprint")).toHaveLength(2);
    fireEvent.change(minutes, { target: { value: "2" } });
    expect(screen.getByTestId("sprint-deferred")).toHaveTextContent("1 left for later");
    expect(screen.getByText("Not enough time left in this sprint")).toBeVisible();
    expect(screen.getByText("1m 20s")).toBeVisible();
    fireEvent.click(screen.getByText("See order and reasons"));
    expect(screen.queryByText("Not enough time left in this sprint")).toBeNull();
    await start();
    expect(screen.getByRole("timer")).toHaveTextContent("Left 2:00");
    fireEvent.click(screen.getByTestId("review-show-answer-btn"));
    view.rerender(panel("other"));
    expect(screen.queryByTestId("sprint-session")).not.toBeInTheDocument();
    expect(screen.queryByTestId("review-card-back")).not.toBeInTheDocument();
    expect(writes).toEqual([]);
  });

  it("skips inaccessible image cards without rating or binding text-card shortcuts", async () => {
    const writes: string[] = [];
    mockIPC((cmd) => {
      if (cmd === "review_due_cards") return [{ ...card, visual: true }];
      if (cmd === "figure_review_get") throw new Error("missing image");
      if (cmd.includes("submit") || cmd.includes("reveal")) writes.push(cmd);
      return [];
    });
    renderWithProviders(panel());
    await screen.findByText(/无法核对题图/);
    fireEvent.keyDown(window, { key: " " });
    fireEvent.keyDown(window, { key: "3" });
    expect(screen.queryByTestId("review-card-back")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "跳过" }));
    expect(screen.getByText("重新查看跳过的卡片")).toBeVisible();
    await start();
    fireEvent.click(screen.getByRole("button", { name: "跳过" }));
    expect(screen.getByTestId("sprint-summary")).toHaveTextContent("完成 0 / 1 项");
    expect(writes).toEqual([]);
  });

  it("does not open a subjective replacement as a local verification exercise", async () => {
    const writes: string[] = [];
    mockIPC((cmd) => {
      if (cmd === "mistakes_list") return [reviewed];
      if (cmd === "questions_list") return [question];
      if (cmd === "question_get") return { ...question, kind: "proof" };
      if (cmd.includes("submit")) writes.push(cmd);
      return [];
    });
    renderWithProviders(<StandaloneSprint />);
    await start();
    await screen.findByText("这道变式题已不适合本轮，请跳过。");
    fireEvent.keyDown(window, { key: "Enter" });
    expect(screen.queryByTestId("quiz-submit-btn")).not.toBeInTheDocument();
    expect(writes).toEqual([]);
  });

  it("links an empty studio to the relevant course review", async () => {
    mockIPC(() => []);
    renderWithProviders(<StandaloneSprint />);
    expect(await screen.findByRole("link", { name: /查看闪卡/ })).toHaveAttribute("href", "/courses/c?tab=review");
  });

  it("ignores hidden time and only records whole seconds", () => {
    const clock = vi.spyOn(performance, "now").mockReturnValue(0);
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    const { result } = renderHook(useReviewSeconds);
    clock.mockReturnValue(999);
    expect(result.current()).toBeUndefined();
    clock.mockReturnValue(2200);
    hidden.mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
    clock.mockReturnValue(60200);
    expect(result.current()).toBe(2);
    hidden.mockReturnValue(false);
    document.dispatchEvent(new Event("visibilitychange"));
    clock.mockReturnValue(61200);
    expect(result.current()).toBe(3);
  });
});
