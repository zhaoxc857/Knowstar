import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { figureApi, type FigurePrompt, type FigureReveal } from "@/lib/figureIpc";
import { api, type ReviewSubmitResult } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { VisualReviewer } from "./VisualReviewer";

const question: FigurePrompt = {
  rep: 2, materialId: "lecture/3", materialTitle: "逻辑门", page: 8, independentCount: 1,
  mask: { x: 0, y: 0.1, width: 0.5, height: 0.1 }, pngBase64: "cGl4ZWw=", hasAnswer: true, previous: null,
};
const answer: FigureReveal = { attemptId: "one", answer: "AB", response: "AB", outcome: "independent" };

afterEach(() => { cleanup(); vi.restoreAllMocks(); });

it("reveals the first answer before accepting one explicit FSRS rating", async () => {
  const onRated = vi.fn();
  const onPendingChange = vi.fn();
  vi.spyOn(figureApi, "get").mockResolvedValue(question);
  vi.spyOn(figureApi, "reveal").mockResolvedValue(answer);
  vi.spyOn(api, "reviewSubmitRating").mockResolvedValue({ logId: "log" } as ReviewSubmitResult);
  renderWithProviders(<VisualReviewer card={{ id: "card" }} onRated={onRated} onPendingChange={onPendingChange} />);
  const input = await screen.findByRole("textbox");
  expect(screen.queryByRole("link")).toBeNull();
  expect(screen.queryByTestId("review-rate-3")).toBeNull();
  expect(screen.queryByText(/AB/)).toBeNull();
  fireEvent.change(input, { target: { value: "AB" } });
  fireEvent.click(screen.getByRole("checkbox"));
  fireEvent.click(screen.getByText("提交并核对"));
  expect(await screen.findByText(/本图独立匹配次数 2/)).toBeVisible();
  expect(figureApi.reveal).toHaveBeenCalledWith("card", 2, "AB", false);
  expect(api.reviewSubmitRating).not.toHaveBeenCalled();
  expect(screen.getByRole("link")).toHaveAttribute("href", "/reader/lecture%2F3?page=8");
  fireEvent.click(screen.getByTestId("review-rate-3"));
  await waitFor(() => expect(onRated).toHaveBeenCalledWith({ logId: "log" }));
  expect(api.reviewSubmitRating).toHaveBeenCalledWith("card", 3, undefined, "one");
  expect(onPendingChange.mock.calls).toEqual([[true], [false], [true], [false]]);
});

it("restores an assisted first look and does not leak it to another card", async () => {
  vi.spyOn(figureApi, "get").mockResolvedValueOnce({ ...question, previous: { ...answer, response: "", outcome: "assisted" } })
    .mockResolvedValueOnce({ ...question, hasAnswer: false });
  vi.spyOn(figureApi, "reveal").mockResolvedValue({ ...answer, outcome: "ungraded", answer: "" });
  const view = renderWithProviders(<VisualReviewer card={{ id: "old" }} />);
  expect(await screen.findByText("借助提示或先看原图")).toBeVisible();
  expect(screen.queryByRole("textbox")).toBeNull();
  view.rerender(<VisualReviewer card={{ id: "new" }} />);
  fireEvent.change(await screen.findByRole("textbox"), { target: { value: "文字" } });
  expect(screen.queryByRole("link")).toBeNull();
  expect(screen.queryByRole("checkbox")).toBeNull();
  fireEvent.click(screen.getByText("提交并核对"));
  expect(await screen.findByText(/未自动判分/)).toBeVisible();
  expect(figureApi.reveal).toHaveBeenCalledWith("new", 2, "文字", false);
});

it("marks attempts next to an open source as assisted and permits skipping an unreadable image", async () => {
  const skip = vi.fn();
  vi.spyOn(figureApi, "get").mockResolvedValueOnce(question).mockRejectedValueOnce(new Error("changed"));
  vi.spyOn(figureApi, "reveal").mockResolvedValue({ ...answer, outcome: "assisted" });
  vi.spyOn(api, "reviewSubmitRating");
  const view = renderWithProviders(<VisualReviewer card={{ id: "book" }} openBook />);
  fireEvent.change(await screen.findByRole("textbox"), { target: { value: "AB" } });
  expect(screen.queryByRole("checkbox")).toBeNull();
  fireEvent.click(screen.getByText("提交并核对"));
  await screen.findByText("借助提示或先看原图");
  expect(figureApi.reveal).toHaveBeenCalledWith("book", 2, "AB", true);
  view.rerender(<VisualReviewer card={{ id: "stale" }} onSkip={skip} />);
  await screen.findByRole("alert");
  fireEvent.click(screen.getByText("跳过"));
  expect(skip).toHaveBeenCalledOnce();
  expect(api.reviewSubmitRating).not.toHaveBeenCalled();
});
