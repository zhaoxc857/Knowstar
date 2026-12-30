import { useState } from "react";
import { useQueries, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { api, type KnowledgePointView } from "@/lib/ipc";
import { useErrorText } from "@/lib/errors";
import { invalidateAfterQuestionBankMutation } from "@/lib/learningCacheSync";
import type { RetestBatch, RetestQuote, RetestRequest } from "@/lib/reviewIpc";
import { UsageEstimate } from "./GradeSelection";
import { QuizRunner } from "./QuizRunner";

const MAX_BATCH_SIZE = 20;

type Scope = Omit<RetestRequest, "count" | "existingOnly">;
type Props = {
  scope: Scope;
  kpById: Map<string, KnowledgePointView>;
  unfinished?: string[];
};

type Point = { courseId: string; kpId: string | null };

// Use the workspace's authorized stage snapshot. One request per course lets a
// whole mistakes list resume its groups without local browser storage.
export function useRetestBatches(
  points: Point[],
  materialId?: string | null,
  planId?: string | null,
) {
  const byCourse = new Map<string, Set<string>>();
  for (const { courseId, kpId } of points) {
    if (!kpId) continue;
    const ids = byCourse.get(courseId) ?? new Set<string>();
    ids.add(kpId);
    byCourse.set(courseId, ids);
  }
  const results = useQueries({
    queries: Array.from(byCourse, ([courseId, ids]) => {
      const request = {
        courseId, kpIds: Array.from(ids).sort(),
        ...(planId ? { planId } : {}),
        ...(materialId ? { materialId } : {}),
      };
      return {
        queryKey: ["reviewStages", request],
        queryFn: () => api.reviewStages(request),
        retry: false,
      };
    }),
  });
  const byPoint = new Map<string, string[]>();
  for (const query of results) {
    if (query.isFetching || query.isError) continue;
    for (const item of query.data ?? []) {
      if (item.retestBatchIds?.length) byPoint.set(item.kpId, item.retestBatchIds);
    }
  }
  return byPoint;
}

export function RetestControls(props: Props) {
  return <ScopedControls key={JSON.stringify(props.scope)} {...props} />;
}

function ScopedControls({ scope, kpById, unfinished = [] }: Props) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const [count, setCount] = useState("3");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string>();
  const [quote, setQuote] = useState<RetestQuote>();
  const [batch, setBatch] = useState<RetestBatch>();
  const groups = batch?.ready ? [batch.batchId, ...unfinished.filter((id) => id !== batch.batchId)] : unfinished;
  const [active, setActive] = useState<{ batchId: string; questionIds: string[] }>();
  const quantity = Number(count);
  const valid = Number.isSafeInteger(quantity) && quantity > 0 && quantity <= MAX_BATCH_SIZE;

  async function refresh() {
    qc.removeQueries({ queryKey: ["question"] });
    await Promise.all([
      invalidateAfterQuestionBankMutation(qc),
      ...["usageSummary", "providerBalance"]
        .map((key) => qc.invalidateQueries({ queryKey: [key] })),
    ]);
  }

  async function run(work: () => Promise<void>) {
    setBusy(true);
    setError(undefined);
    setQuote(undefined);
    try {
      await work();
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  function estimate(existingOnly: boolean) {
    setBatch(undefined);
    void run(async () => {
      const next = await api.reviewRetestQuote({ ...scope, count: quantity, existingOnly });
      if (next.available + next.missing !== quantity ||
          (existingOnly && (next.targets.length || next.completionTokens || next.promptTokens || next.costCny !== 0))) {
        throw { code: "review_request_conflict", message: "" };
      }
      setQuote(next);
    });
  }

  function claim(quoteId: string) {
    void run(async () => {
      try {
        const result = await api.reviewRetestApply({ quoteId });
        setBatch(result);
        if (result.missing > 0) setCount(String(result.missing));
      } finally {
        await refresh();
      }
    });
  }

  function start(batchId: string) {
    void run(async () => {
      const result = await api.reviewRetestStart({ batchId });
      await refresh();
      setBatch(undefined);
      setActive({ batchId, questionIds: result.questionIds });
    });
  }

  if (active) {
    return <QuizRunner practiceScope={{ ...scope, retestBatchId: active.batchId }}
      questionIds={active.questionIds} kpById={kpById} onBackToBank={() => setActive(undefined)} />;
  }

  return (
    <fieldset className="space-y-2 rounded-lg border p-3 text-sm" disabled={busy}>
      <legend className="px-1 font-medium">{t("practice.review.retest")}</legend>
      <div className="flex flex-wrap items-center gap-2">
        <label className="flex items-center gap-2">
          {t("practice.review.count")}
          <Input
            type="number" min={1} max={MAX_BATCH_SIZE} step={1} className="w-20" value={count}
            onChange={(e) => {
              setCount(e.target.value);
              setQuote(undefined);
              setBatch(undefined);
            }}
          />
        </label>
        <span className="text-xs text-muted-foreground">
          {t("practice.review.batchLimit", { max: MAX_BATCH_SIZE })}
        </span>
        <Button type="button" size="sm" variant="outline" data-testid="retest-quote"
          disabled={!valid} onClick={() => estimate(false)}>
          {t("practice.review.estimateRetest")}
        </Button>
        <Button type="button" size="sm" variant="outline" data-testid="retest-local"
          disabled={!valid} onClick={() => estimate(true)}>
          {t("practice.review.existingOnly")}
        </Button>
      </div>
      {quote && (
        <>
          <p data-testid="retest-availability" role="status">{t("practice.review.available", {
            available: quote.available, missing: quote.missing,
          })}</p>
          <UsageEstimate usage={quote} />
          {(quote.available > 0 || quote.targets.length > 0) && (
            <Button type="button" data-testid="retest-claim" onClick={() => claim(quote.quoteId)}>
              {t("practice.review.claim")}
            </Button>
          )}
        </>
      )}
      {batch && (
        <p role="status">{t("practice.review.available", { available: batch.ready, missing: batch.missing })}</p>
      )}
      {batch?.code && <p role="alert">{errorText({ code: batch.code, message: "" })}</p>}
      {error && <p role="alert" className="text-destructive">{error}</p>}
      <div className="flex flex-wrap gap-2">
        {groups.map((id, index) => (
          <Button type="button" key={id} size="sm"
            data-testid={index === 0 ? "retest-start" : undefined}
            onClick={() => start(id)}>
            {t("practice.review.start")} {groups.length > 1 ? groups.length - index : ""}
          </Button>
        ))}
      </div>
    </fieldset>
  );
}
