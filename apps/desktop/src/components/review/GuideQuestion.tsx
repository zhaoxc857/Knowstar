import { useStudyArea } from "@/features/studyCapture/areas";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useId,
  useRef,
  useState,
  type ReactNode,
  type RefObject,
} from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { Button } from "@/components/ui/button";
import { Input, Label } from "@/components/ui/form";
import { GradeSelection } from "@/features/practice/GradeSelection";
import { useReviewAttempt } from "@/features/practice/useReviewAttempt";
import { useErrorText } from "@/lib/errors";
import { api, type ArtifactSummary } from "@/lib/ipc";
import type { GuideCardState } from "@/lib/reviewIpc";
import type { GuideEntry } from "../docPlugins";
import { DocExcerpt } from "../DocExcerpt";
import { mayContainMath } from "../studyMath";

export function GuidePractice({
  summary,
  onOpen,
}: {
  summary: ArtifactSummary;
  onOpen?: () => void;
}) {
  const { t } = useTranslation();
  const text = t("review.v1.guideRetest");
  const { courseId, materialId, planId } = summary;
  // Standalone files also have a courseId, but their implicit course has no detail page.
  const checkFile = Boolean(!onOpen && !planId && courseId && materialId);
  const files = useQuery({
    queryKey: ["materials", { onlyImplicit: true }],
    queryFn: () => api.materialList({ onlyImplicit: true }),
    enabled: checkFile,
    retry: false,
  });
  if (onOpen)
    return (
      <Button
        type="button"
        size="sm"
        variant="outline"
        data-testid="guide-retest"
        onClick={() => onOpen()}
      >
        {text}
      </Button>
    );
  if (checkFile && (files.isPending || files.isFetching)) return null;
  if (checkFile && files.isError)
    return (
      <Button type="button" size="sm" variant="ghost" onClick={() => void files.refetch()}>
        {text} · {t("common.retry")}
      </Button>
    );
  let path: string;
  if (planId) {
    path = "/plans/" + encodeURIComponent(planId) + "?tab=practice";
  } else if (courseId) {
    const standalone = materialId && files.data?.some(
      (file) => file.id === materialId && file.courseId === courseId,
    );
    const base = standalone ? "/files" : "/courses/" + encodeURIComponent(courseId);
    path = base + "?tab=practice";
    if (materialId) path += "&materialId=" + encodeURIComponent(materialId);
  } else {
    return null;
  }
  return (
    <Link data-testid="guide-retest" className="text-sm text-primary underline" to={path}>
      {text}
    </Link>
  );
}

type Binding = {
  entry: GuideEntry;
  state: GuideCardState;
  artifactId: string;
  target?: RefObject<HTMLFieldSetElement | null>;
  report: (state: GuideCardState, status?: GuideCardState["status"]) => void;
};
const Bindings = createContext(new Map<number, Binding>());

export function GuideDocument({
  artifactId,
  entries,
  practice,
  children,
}: {
  artifactId: string;
  entries: GuideEntry[];
  practice?: ReactNode;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const query = useQuery({
    queryKey: ["reviewGuideState", { artifactId }],
    queryFn: () => api.reviewGuideState({ artifactId }),
    retry: false,
    refetchOnWindowFocus: false,
  });
  const target = useRef<HTMLFieldSetElement>(null);
  const [overrides, setOverrides] = useState(
    () => new Map<GuideCardState, GuideCardState["status"]>(),
  );
  const report = useCallback<Binding["report"]>((state, status) => {
    setOverrides((current) => {
      const next = new Map(current);
      if (status) next.set(state, status);
      else next.delete(state);
      return next;
    });
  }, []);
  let answered = 0;
  let pendingSelf = 0;
  let nextNumber: number | undefined;
  const counts = new Map<string, number>();
  for (const { key } of entries) counts.set(key, (counts.get(key) ?? 0) + 1);
  const cards = new Map(query.data?.map((card) => [card.cardKey, card]));
  const bindings = new Map<number, Binding>();
  const labels = new Map<string, string>();
  const uncertainIds = new Set<string>();
  for (const entry of entries) {
    const state = cards.get(entry.key);
    if (!state || counts.get(entry.key) !== 1) continue;
    const status = overrides.get(state) ?? state.status;
    if (status === "submitted" || status === "graded") answered++;
    else nextNumber ??= entry.number;
    if (status === "submitted") pendingSelf++;
    bindings.set(entry.number, {
      entry,
      state,
      artifactId,
      report,
      target: nextNumber === entry.number ? target : undefined,
    });
    if (state.gradeUncertain && state.attemptId) uncertainIds.add(state.attemptId);
    if (
      state.attemptId &&
      state.source !== "objective" &&
      ["short_answer", "calculation", "proof"].includes(entry.kind) &&
      !labels.has(state.attemptId)
    ) {
      labels.set(state.attemptId, t("review.v1.guideNumber", { n: entry.number }));
    }
  }
  return (
    <Bindings.Provider value={bindings}>
      {bindings.size > 0 && (
        <div
          className="mb-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted-foreground"
          data-testid="guide-progress"
        >
          <span aria-live="polite">
            {t("review.v1.guideAnswered", { answered, total: bindings.size })}
            {pendingSelf > 0 && <> · {t("review.v1.guidePendingSelf", { n: pendingSelf })}</>}
          </span>
          {nextNumber !== undefined && (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              className="text-primary"
              data-testid="guide-continue"
              onClick={() => {
                const field = target.current;
                field
                  ?.querySelector<HTMLElement>("button, input, textarea")
                  ?.focus({ preventScroll: true });
                field?.parentElement?.scrollIntoView({ block: "start" });
              }}
            >
              {t("review.v1.guideContinue", { n: nextNumber })}
            </Button>
          )}
        </div>
      )}
      {children}
      {query.error && (
        <div role="alert" className="text-sm text-destructive">
          {errorText(query.error)}
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="guide-retry"
            disabled={query.isFetching}
            onClick={() => void query.refetch()}
          >
            {t("review.v1.guideRetry")}
          </Button>
        </div>
      )}
      {bindings.size > 0 && (
        <div className="mt-4 space-y-3">
          <GradeSelection
            attemptIds={[...labels.keys()]}
            labels={labels}
            uncertainIds={uncertainIds}
            onDone={() => {}}
          />
          {practice}
        </div>
      )}
    </Bindings.Provider>
  );
}

type Choices = {
  options: string[];
  renderOption: (option: string) => ReactNode;
  children: ReactNode;
};
export function GuideQuestion({ number, ...choices }: Choices & { number: number }) {
  const binding = useContext(Bindings).get(number);
  if (!binding) return choices.children;
  const { artifactId, entry, state } = binding;
  return (
    <Attempt
      key={JSON.stringify([artifactId, entry.key, state.questionId])}
      {...binding}
      {...choices}
    />
  );
}

function originalAnswer(answerJson: string) {
  const parsed = JSON.parse(answerJson);
  const value = parsed?.text ?? parsed?.selected ?? parsed;
  if (Array.isArray(value)) return value.join(", ");
  return typeof value === "string" ? value : answerJson;
}

function Attempt({
  entry,
  state,
  artifactId,
  options,
  children,
  renderOption,
  target,
  report,
}: Binding & Choices) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const name = useId();
  const { number: n, kind, key: cardKey } = entry;
  const {
    card: receipt,
    pending,
    send,
    error,
    restart,
  } = useReviewAttempt({ artifactId, cardKey, questionId: state.questionId, state });
  const mismatch = receipt?.cardKey !== cardKey || receipt?.questionId !== state.questionId;
  const card = mismatch ? state : receipt;
  const studyArea = useStudyArea(pending ? null : { kind: "practice", entityId: state.questionId });
  // Restart is local until the next read. Count what this card actually displays,
  // and discard the override as soon as its matching snapshot is replaced.
  useEffect(() => {
    if (card.status === state.status) return;
    report(state, card.status);
    return () => report(state);
  }, [card.status, state, report]);
  const [text, setText] = useState("");
  const [selected, setSelected] = useState<string[]>([]);
  const [score, setScore] = useState("");
  const [hint, setHint] = useState(false);
  // The remote snapshot carries only the current grade. Keep the self-score
  // witnessed in this reading session attached to its original attempt.
  const [self, setSelf] = useState<{ id: string; score: number }>();
  useEffect(() => {
    if (card.source === "self" && card.attemptId && card.score !== null)
      setSelf({ id: card.attemptId, score: card.score });
  }, [card.source, card.score, card.attemptId]);
  const submitted = card.status === "submitted" || card.status === "graded";
  const started = card.status === "started";
  const multiple = kind === "multi_choice";
  const choice = multiple || kind === "tf" || kind === "mcq" || kind === "single_choice";
  const choices = kind === "tf" && !options.length ? ["True", "False"] : options;
  const valid = choice ? selected.length > 0 : !!text.trim();
  const request = (...args: Parameters<typeof send>) => void send(...args).catch(() => {});
  function submit() {
    const value = choice ? { selected: multiple ? [...selected].sort() : selected[0] } : { text };
    request("submit", { answerJson: JSON.stringify(value) });
  }
  return (
    <>
      {(!started || !choice) && children}
      <fieldset data-study-area={studyArea} ref={target} className="mt-3 min-w-0 space-y-2 text-sm" disabled={pending}>
        <legend className="text-xs text-muted-foreground">
          {t("review.v1.guideNumber", { n })}
        </legend>
        {card.status === "new" && (
          <Button
            type="button"
            size="sm"
            variant="outline"
            data-testid={"guide-read-" + n}
            onClick={() => request("read")}
          >
            {t("review.v1.guideRead")}
          </Button>
        )}
        {started && (
          <>
            {choice ? (
              choices.map((option, i) => (
                <label key={i} className="flex items-center gap-2 rounded border p-2">
                  <input
                    type={multiple ? "checkbox" : "radio"}
                    name={name}
                    checked={selected.includes(option)}
                    onChange={(event) => {
                      setSelected(
                        !multiple
                          ? [option]
                          : event.target.checked
                            ? [...selected, option]
                            : selected.filter((v) => v !== option),
                      );
                    }}
                  />
                  {renderOption(option)}
                </label>
              ))
            ) : (
              <textarea
                data-testid={"guide-input-" + n}
                aria-label={t("practice.runner.answerLabel")}
                rows={3}
                className="w-full rounded-md border bg-background p-2"
                value={text}
                onChange={(e) => setText(e.target.value)}
              />
            )}
            {!choice && mayContainMath(text) && (
              <div data-testid={"guide-draft-preview-" + n} className="max-h-64 overflow-auto rounded-md border bg-muted/30 p-3">
                <DocExcerpt text={text} />
              </div>
            )}
            <div className="flex flex-wrap gap-2">
              <Button
                type="button"
                size="sm"
                data-testid={"guide-submit-" + n}
                disabled={!valid}
                onClick={submit}
              >
                {t("practice.runner.submit")}
              </Button>
              {!hint && (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  data-testid={"guide-hint-" + n}
                  onClick={() => {
                    void send("hint")
                      .then((receipt) => {
                        if (receipt.cardKey === cardKey && receipt.assisted) setHint(true);
                      })
                      .catch(() => {});
                  }}
                >
                  {t("review.v1.guideHint")}
                </Button>
              )}
              {!card.answerKey && (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  data-testid={"guide-reveal-" + n}
                  onClick={() => request("reveal")}
                >
                  {t("doc.question.showAnswer")}
                </Button>
              )}
            </div>
            {hint && card.assisted && <p>{t("review.v1.guideHintText")}</p>}
          </>
        )}
        {card.assisted && (
          <p className="text-xs text-muted-foreground">{t("review.v1.guideHelped")}</p>
        )}
        {submitted && card.answerJson && (
          <>
            <strong>{t("review.v1.guideOriginal")}</strong>
            <div className="whitespace-pre-wrap break-words" data-testid={"guide-original-" + n}>
              <DocExcerpt text={originalAnswer(card.answerJson)} />
            </div>
          </>
        )}
        {(submitted || card.assisted) && (
          <>
            {card.answerKey && (
              <>
                <strong>{t("practice.runner.referenceAnswer")}</strong>
                <div className="whitespace-pre-wrap break-words"><DocExcerpt text={card.answerKey} /></div>
              </>
            )}
            {card.answerKey && card.explanation && (
              <div className="space-y-1 rounded-md bg-muted/40 p-3 [overflow-wrap:anywhere]"
                data-testid={"guide-explanation-" + n}>
                <strong>{t("practice.runner.explanation")}</strong>
                <div><DocExcerpt text={card.explanation} /></div>
              </div>
            )}
            {card.rubric && (
              <>
                <strong>{t("review.v1.guideRubric")}</strong>
                <div className="whitespace-pre-wrap break-words"><DocExcerpt text={card.rubric} /></div>
              </>
            )}
          </>
        )}
        {card.status === "submitted" && (
          <div className="flex flex-wrap items-end gap-2">
            <Label>
              {t("practice.review.selfScore")}
              <Input
                type="number"
                min={0}
                max={1}
                step="any"
                value={score}
                data-testid={"guide-score-" + n}
                onChange={(e) => setScore(e.target.value)}
              />
            </Label>
            <Button
              type="button"
              size="sm"
              disabled={!score || !(+score >= 0 && +score <= 1)}
              data-testid={"guide-self-" + n}
              onClick={() => request("selfGrade", { score: +score })}
            >
              {t("practice.review.selfGrade")}
            </Button>
          </div>
        )}
        {card.status === "graded" && (
          <>
            <div data-testid={"guide-source-" + n} className="flex flex-wrap gap-3 font-medium">
              {card.source === "ai" && self?.id === card.attemptId && (
                <span>
                  {t("practice.review.self")} {self.score}
                </span>
              )}
              <span>
                {t("practice.review." + card.source)} {card.score}
              </span>
            </div>
            {card.feedback && card.feedback !== card.explanation && (
              <div className="whitespace-pre-wrap break-words"><DocExcerpt text={card.feedback} /></div>
            )}
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid={"guide-restart-" + n}
              onClick={() => {
                restart();
                setSelected([]);
                setText("");
                setScore("");
                setHint(false);
              }}
            >
              {t("practice.review.restart")}
            </Button>
          </>
        )}
        {(mismatch || !!error) && (
          <p role="alert" className="text-destructive">
            {mismatch ? t("errors.review_request_conflict") : errorText(error)}
          </p>
        )}
      </fieldset>
    </>
  );
}
