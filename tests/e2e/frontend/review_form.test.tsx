import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { expect, it } from "vitest";
import { ReviewDocGeneratorForm } from "@/components/ReviewDocGeneratorForm";
import type { Material } from "@/lib/ipc";
import draft from "@/lib/review-fixtures/draft.json";
import quote from "@/lib/review-fixtures/quote.json";
import source from "@/lib/review-fixtures/source.json";
import { mockInvoke, resetMockState } from "./setup";

const materials: Material[] = source.map(({ materialId, title, pageCount }) => ({
  id: materialId,
  title,
  kind: "pptx",
  courseId: draft.scopeId,
  pageCount,
  filePath: "/synthetic/" + materialId + ".pptx",
  sha256: materialId,
  parseStatus: "ready",
  lang: "zh",
  visionUsed: false,
  visionSkippedReason: null,
  warnings: [],
  createdAt: 1,
  updatedAt: 1,
}));

it("P1-03 selects only alpha 8–10 and beta 14, then confirms the latest quote once", async () => {
  resetMockState();
  const direct = { ...draft, directSource: true };
  const modelOverride = { providerId: "synthetic-alt", model: "writer-alt" };
  const calls = (name: string) => mockInvoke.mock.calls.filter(([cmd]) => cmd === name);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  await mockInvoke.withImplementation(async (cmd, args) => {
    switch (cmd) {
      case "skill_list": return [];
      case "providers_list": return [{
        id: modelOverride.providerId,
        name: "Synthetic",
        kind: "openai_compatible" as const,
        baseUrl: "http://127.0.0.1:1234/v1",
        hasKey: false,
        models: [{
          id: modelOverride.model,
          caps: { vision: false, json: true, tools: false, reasoning: false },
        }],
      }];
      case "review_source_list": return source;
      case "review_estimate": {
        const n = calls(cmd).length;
        const { req } = args as { req: { modelOverride?: unknown } };
        const targets = req.modelOverride
          ? quote.targets.map(({ kind }) => ({ kind, providerId: modelOverride.providerId, modelId: modelOverride.model }))
          : quote.targets;
        return { ...quote, targets, quoteId: "q-" + n, digest: "digest-" + n };
      }
      case "review_start": throw { code: "review_quote_expired", message: "" };
      default: throw new Error("Unexpected IPC " + cmd);
    }
  }, async () => {
    render(
      <QueryClientProvider client={client}>
        <MemoryRouter>
          <ReviewDocGeneratorForm scopeKind="course" scopeId={draft.scopeId} materials={materials} />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const start = screen.getByTestId("review-doc-start-btn");
    await waitFor(() => expect(start).toBeEnabled());
    expect(calls("providers_list")).toHaveLength(1);
    expect(calls("review_estimate")).toHaveLength(1);
    expect(calls("review_estimate")[0][1]).toStrictEqual({
      req: {
        ...direct,
        parts: source.map(({ materialId, revision, pageCount }) => ({
          range: { materialId, revision, startPage: 1, endPage: pageCount },
          style: "layered",
        })),
      },
    });
    expect(calls("review_source_list")[0][1]).toEqual({ req: { materialIds: ["alpha", "beta"] } });
    fireEvent.click(screen.getByTestId("review-scope-custom-btn"));
    for (const { range } of draft.parts) {
      const { materialId, startPage, endPage } = range;
      fireEvent.click(screen.getByTestId("review-file-" + materialId));
      expect(start).toBeDisabled();
      fireEvent.change(screen.getByTestId("review-from-" + materialId), { target: { value: String(startPage) } });
      fireEvent.change(screen.getByTestId("review-to-" + materialId), { target: { value: String(endPage) } });
      fireEvent.click(screen.getByTestId("review-add-" + materialId));
    }
    await waitFor(() => expect(start).toBeEnabled());
    expect(calls("review_estimate").at(-1)?.[1]).toStrictEqual({ req: direct });
    expect(screen.getByTestId("review-unknown-analysis")).toBeInTheDocument();

    const custom = calls("review_estimate").length;
    expect(custom).toBeGreaterThan(1);
    fireEvent.click(screen.getByTestId("review-more-toggle"));
    const force = screen.getByTestId("review-force");
    expect(force).not.toBeChecked();
    fireEvent.click(force);
    expect(force).toBeChecked();
    expect(start).toBeDisabled();
    await waitFor(() => expect(start).toBeEnabled());
    expect(calls("review_estimate")).toHaveLength(custom + 1);
    expect(calls("review_estimate").at(-1)?.[1]).toStrictEqual({ req: { ...draft, forceReanalysis: true } });
    fireEvent.click(force);
    expect(force).not.toBeChecked();
    expect(start).toBeDisabled();
    await waitFor(() => expect(start).toBeEnabled());
    expect(calls("review_estimate")).toHaveLength(custom + 2);
    expect(calls("review_estimate").at(-1)?.[1]).toStrictEqual({ req: direct });

    const selector = screen.getByTestId("review-model-select");
    expect(selector).toHaveValue("");
    const value = JSON.stringify([modelOverride.providerId, modelOverride.model]);
    fireEvent.change(selector, { target: { value } });
    expect(selector).toHaveValue(value);
    expect(start).toBeDisabled();
    fireEvent.click(start);
    expect(calls("review_start")).toHaveLength(0);
    await waitFor(() => expect(start).toBeEnabled());
    expect(calls("review_estimate")).toHaveLength(custom + 3);
    const finalDraft = { ...direct, modelOverride };
    expect(calls("review_estimate").at(-1)?.[1]).toStrictEqual({ req: finalDraft });
    expect(screen.getByTestId("review-doc-cost-estimate")).toHaveTextContent(modelOverride.model);
    const latest = calls("review_estimate").length;
    expect(latest).toBeGreaterThan(1);
    expect(calls("review_start")).toHaveLength(0);
    fireEvent.click(start);
    fireEvent.click(start);
    expect(calls("review_start")).toHaveLength(1);
    expect(calls("review_start")[0][1]).toEqual({
      req: { quoteId: "q-" + latest, digest: "digest-" + latest, requestId: expect.any(String) },
      onEvent: expect.anything(),
    });
    await waitFor(() => expect(calls("review_estimate")).toHaveLength(latest + 1));
    expect(calls("review_estimate").at(-1)?.[1]).toStrictEqual({ req: finalDraft });
    expect(calls("settings_set")).toHaveLength(0);
    expect(calls("review_start")).toHaveLength(1);
    expect(calls("skill_estimate_cost")).toHaveLength(0);
    expect(calls("task_start_skill")).toHaveLength(0);
    expect(calls("skill_recommend_for_review")).toHaveLength(0);
  });
});
