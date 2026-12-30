import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { api } from "@/lib/ipc";
import { decodeGradeItems, decodeGradeQuote } from "@/lib/reviewIpc";
import fixture from "@/lib/review-fixtures/grades.json";
import { useReviewAttempt } from "./useReviewAttempt";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";
import { GradeSelection } from "./GradeSelection";

afterEach(() => vi.restoreAllMocks());

it("invalidates the shared guide state exactly once after a successful answer", async () => {
  const client = createTestQueryClient();
  const invalidations = vi.spyOn(client, "invalidateQueries");
  const card = decodeGradeItems(fixture.items)[0].card!;
  vi.spyOn(api, "reviewAttemptEvent").mockImplementation(async (req) => ({
    ...card, sessionId: req.sessionId,
  }));
  const { result } = renderHook(() => useReviewAttempt({
    questionId: card.questionId, artifactId: null, cardKey: null,
  }), { wrapper: ({ children }) => <QueryClientProvider client={client}>{children}</QueryClientProvider> });
  await act(async () => {
    await result.current.send("submit", { answerJson: card.answerJson! });
  });
  expect(invalidations.mock.calls.filter(([spec]) => spec?.queryKey?.[0] === "reviewGuideState"))
    .toHaveLength(1);
});

it("quotes 3 and 7 before sending, then retries only 7 with a new quote", async () => {
  const invalidations = vi.spyOn(QueryClient.prototype, "invalidateQueries");
  const quote = vi.spyOn(api, "reviewGradeQuote")
    .mockResolvedValueOnce(decodeGradeQuote(fixture.quote))
    .mockResolvedValueOnce(decodeGradeQuote({ ...fixture.quote, quoteId: "g2", attemptIds: ["a7"] }));
  const items = decodeGradeItems(fixture.items);
  const apply = vi.spyOn(api, "reviewGradeApply").mockResolvedValueOnce(items)
    .mockResolvedValueOnce([{ ...items[0], attemptId: "a7" }]);
  const done = vi.fn();
  const ids = Array.from({ length: 10 }, (_, i) => "a" + (i + 1));
  renderWithProviders(<GradeSelection attemptIds={ids} onDone={done} />);
  fireEvent.click(screen.getByTestId("grade-a3"));
  fireEvent.click(screen.getByTestId("grade-a7"));
  fireEvent.click(screen.getByTestId("grade-quote"));
  expect(await screen.findByTestId("grade-usage")).toHaveTextContent("local-mock");
  expect(quote).toHaveBeenCalledWith({ attemptIds: ["a3", "a7"] });
  expect(apply).not.toHaveBeenCalled();
  fireEvent.click(screen.getByTestId("grade-confirm"));
  await waitFor(() => expect(done).toHaveBeenCalledWith(items));
  expect(invalidations.mock.calls.filter(([spec]) => spec?.queryKey?.[0] === "reviewGuideState"))
    .toHaveLength(1);
  expect(screen.queryByTestId("grade-retry-a3")).toBeNull();
  expect(screen.getByRole("status")).not.toHaveTextContent("[object Object]");
  fireEvent.click(await screen.findByTestId("grade-retry-a7"));
  expect(quote).toHaveBeenLastCalledWith({ attemptIds: ["a7"] });
  fireEvent.click(await screen.findByTestId("grade-confirm"));
  await waitFor(() => expect(apply).toHaveBeenLastCalledWith({
    quoteId: "g2", attemptIds: ["a7"],
  }));
  expect(apply).toHaveBeenCalledTimes(2);
});
