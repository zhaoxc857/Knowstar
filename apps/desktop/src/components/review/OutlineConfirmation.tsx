import { useEffect, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api, isAppError, type ModelRef } from "@/lib/ipc";
import {
  blockedPreparationTarget,
  type ApplyReq,
  type PrepareReq,
  type SourceSummary,
} from "@/lib/reviewIpc";
import { ReviewModelSelect } from "./ReviewModelSelect";
import { configuration, usePlanTarget, useReviewModels } from "./useReviewQuote";

export function OutlineConfirmation({
  rows,
  refreshing,
  onConfirm,
  onClose,
}: {
  rows: SourceSummary[];
  refreshing: boolean;
  onConfirm: (request: ApplyReq) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const models = useReviewModels();
  const onPlan = usePlanTarget();
  const [model, setModel] = useState<ModelRef | null>(null);
  const [session] = useState(() => crypto.randomUUID());
  const request: PrepareReq = {
    items: rows.map(({ materialId, revision }) => ({ materialId, revision, outline: true, pages: [] })),
    ...(model && { modelOverride: model }),
  };
  const key = ["reviewPrepareEstimate", session, request, models];
  const estimate = useQuery({
    queryKey: key,
    enabled: rows.length > 0,
    queryFn: async ({ signal }) => {
      // Coalesce changes to the file selection and provider list. Consuming
      // the signal also detaches late replies when the selection changes.
      await new Promise((resolve) => window.setTimeout(resolve, 120));
      signal.throwIfAborted();
      const quote = await api.reviewPrepareEstimate(request);
      if (model && quote.lines.some((line) => line.targets.some((target) =>
        target.providerId !== model.providerId || target.modelId !== model.model
      ))) throw { code: "review_quote_stale", message: "" };
      return quote;
    },
    retry: false,
    staleTime: Infinity,
    gcTime: 0,
  });
  useEffect(() => {
    if (isAppError(estimate.error) && estimate.error.code === "review_source_stale")
      void qc.invalidateQueries({ queryKey: ["reviewSourceList"] });
  }, [estimate.error, qc]);

  const quote = !refreshing && !estimate.isFetching && !estimate.error ? estimate.data : undefined;
  const lines = quote?.lines ?? [];
  const names = new Set(lines.flatMap((line) => line.targets.map((target) => target.modelId)));
  const cost = lines.reduce((sum, line) => sum + (line.costCny ?? 0), 0);
  const unknown = lines.some((line) => line.costCny === null);
  const planOnly = unknown && !cost && lines.every(line => line.targets.every(onPlan));
  const blocked = blockedPreparationTarget(estimate.error, request);
  const title = blocked && rows.find((row) => row.materialId === blocked.materialId)?.title;

  function confirmOutline() {
    const current = qc.getQueryState(key);
    if (
      !quote || models !== configuration(qc) || current?.isInvalidated ||
      current?.fetchStatus !== "idle" || current.data !== quote
    ) return;
    onConfirm({ quoteId: quote.quoteId, digest: quote.digest });
    onClose();
  }

  if (!rows.length) return null;
  return (
    <div className="space-y-2 rounded-lg border bg-background p-2.5 text-xs [overflow-wrap:anywhere]">
      <ReviewModelSelect value={model} onChange={setModel} defaultModel={model ? undefined : [...names].join(" / ")} />
      <p className="text-muted-foreground">{t("reader.aiOutlineHint")}</p>
      {estimate.error ? (
        <p role="alert" className="text-destructive">
          {errorText(estimate.error)}{title && " · " + title}
        </p>
      ) : (
        <div role="status">
          {!quote ? t("generate.estimatingCost") : !names.size ? t("review.v1.recovered") : (
            <>
              <p className="font-medium">
                {planOnly ? t("review.v1.subscriptionUsage") :
                  unknown ? t("review.v1.unknown") : t("generate.estimateCostCny", { cost: "¥" + cost.toFixed(4) })}
                {unknown && cost > 0 && " · " + t("review.v1.subtotal", { cost: "¥" + cost.toFixed(4) })}
              </p>
              <p className="text-[11px] text-muted-foreground">
                {t("generate.estimateTokens", {
                  prompt: lines.reduce((sum, line) => sum + line.promptTokens, 0),
                  completion: lines.reduce((sum, line) => sum + line.completionTokens, 0),
                })}
              </p>
            </>
          )}
        </div>
      )}
      <div className="flex flex-wrap justify-end gap-1">
        <Button type="button" size="sm" variant="ghost" onClick={onClose}>
          {t("common.cancel")}
        </Button>
        {estimate.error ? (
          <Button type="button" size="sm" variant="outline" disabled={refreshing || estimate.isFetching}
            onClick={() => void estimate.refetch()}>
            {t("review.v1.retry")}
          </Button>
        ) : (
          <Button type="button" size="sm" data-testid="outline-confirm" disabled={!quote} onClick={confirmOutline}>
            {t("reader.aiOutlineConfirm")}
          </Button>
        )}
      </div>
    </div>
  );
}
