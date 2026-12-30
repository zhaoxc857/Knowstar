import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import { invalidateAfterPracticeAttempt } from "@/lib/learningCacheSync";
import type { GradeItem, GradeQuote, ReviewUsage } from "@/lib/reviewIpc";

type SelectionProps = {
  attemptIds: string[];
  onDone: (items: GradeItem[]) => void;
  labels?: Map<string, string>;
  uncertainIds?: ReadonlySet<string>;
};

export function UsageEstimate({ usage }: { usage: ReviewUsage }) {
  const { t } = useTranslation();
  return (
    <div data-testid="grade-usage" className="space-y-1 break-words text-sm">
      {usage.targets.map(({ providerId, modelId }) => (
        <p key={JSON.stringify([providerId, modelId])}>{providerId} / {modelId}</p>
      ))}
      <p>
        {t("practice.review.usage", {
          prompt: usage.promptTokens,
          completion: usage.completionTokens,
          cost: usage.costCny === null ? t("practice.review.unknown") : String(usage.costCny),
        })}
      </p>
    </div>
  );
}

export function GradeSelection(props: SelectionProps) {
  if (!props.attemptIds.length) return null;
  return <Selection key={JSON.stringify(props.attemptIds)} {...props} />;
}

function Selection({ attemptIds, onDone, labels, uncertainIds }: SelectionProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const [selected, select] = useState<string[]>([]);
  const [quote, setQuote] = useState<GradeQuote>();
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [results, setResults] = useState<GradeItem[]>([]);
  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    return () => { active.current = false; };
  }, []);

  async function estimate(ids: string[]) {
    select(ids);
    setQuote(undefined);
    setBusy(true);
    setError(undefined);
    try {
      const estimate = await api.reviewGradeQuote({ attemptIds: ids });
      if (estimate.attemptIds.length !== ids.length || !ids.every(id => estimate.attemptIds.includes(id))) {
        throw { code: "review_request_conflict", message: "" };
      }
      setQuote(estimate);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  async function confirmGrade(estimate: GradeQuote) {
    setQuote(undefined);
    setBusy(true);
    try {
      const { quoteId, attemptIds } = estimate;
      const items = await api.reviewGradeApply({ quoteId, attemptIds });
      setResults(previous => [...previous.filter(item => !attemptIds.includes(item.attemptId)), ...items]);
      select([]);
      if (active.current) onDone(items);
      await invalidateAfterPracticeAttempt(qc);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }

  return (
    <fieldset data-study-area="" className="space-y-2 rounded-lg border p-3 text-sm" disabled={busy}>
      <legend className="px-1 font-medium">{t("practice.review.select")}</legend>
      <div className="flex flex-wrap gap-3">
        {attemptIds.map((id, i) => {
          const item = results.find(row => row.attemptId === id);
          const uncertain = uncertainIds?.has(id) || item?.code === "review_usage_uncertain";
          return (
            <div key={id} className="flex flex-wrap items-center gap-1">
              <label className="flex items-center gap-1">
                <input
                  type="checkbox"
                  data-testid={`grade-${id}`}
                  checked={selected.includes(id)}
                  onChange={(e) => {
                    setQuote(undefined);
                    select(e.target.checked ? [...selected, id] : selected.filter(v => v !== id));
                  }}
                />
                {labels?.get(id) ?? i + 1}
              </label>
              {uncertain && (
                <span role="alert" className="text-destructive" data-testid={`grade-uncertain-${id}`}>
                  {t("practice.review.gradeUncertain")}
                </span>
              )}
              {item?.code && item.code !== "review_usage_uncertain" && (
                <span role="status">{errorText({ code: item.code, message: "" })}</span>
              )}
              {item?.status === "failed" && !uncertain && (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  data-testid={`grade-retry-${id}`}
                  onClick={() => void estimate([id])}
                >
                  {t("practice.review.retry")}
                </Button>
              )}
            </div>
          );
        })}
      </div>
      {error && <p role="alert" className="text-destructive">{error}</p>}
      {quote ? (
        <>
          <UsageEstimate usage={quote} />
          <div className="flex flex-wrap gap-2">
            <Button type="button" data-testid="grade-confirm" onClick={() => void confirmGrade(quote)}>
              {t("practice.review.confirm")}
            </Button>
            <Button type="button" variant="outline" onClick={() => setQuote(undefined)}>
              {t("common.cancel")}
            </Button>
          </div>
        </>
      ) : (
        <Button
          type="button"
          variant="outline"
          disabled={!selected.length || busy}
          data-testid="grade-quote"
          onClick={() => void estimate(selected)}
        >
          {t("practice.review.quote")}
        </Button>
      )}
    </fieldset>
  );
}
