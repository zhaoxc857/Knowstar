import { useStudyArea } from "@/features/studyCapture/areas";
import { useEffect, useRef, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CheckCircle2, Timer } from "lucide-react";
import { useTranslation } from "react-i18next";
import { DocRenderer } from "@/components/DocRenderer";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Textarea } from "@/components/ui/form";
import { QuizRunner, stripRedundantOptionPrefix } from "@/features/practice/QuizRunner";
import { useErrorText } from "@/lib/errors";
import { api, type MistakeView } from "@/lib/ipc";
import { invalidateAfterMistakeMutation } from "@/lib/learningCacheSync";
import { FlashcardReviewer } from "./FlashcardReviewer";
import { recordPace, type SprintTask } from "./sprintPlanner";
import { useSprintCopy } from "./sprintCopy";
import { useReviewSeconds } from "./useReviewSeconds";

function SprintClock({ budgetSeconds }: { budgetSeconds: number }) {
  const copy = useSprintCopy();
  const elapsed = useReviewSeconds();
  const [remaining, setRemaining] = useState(budgetSeconds);
  useEffect(() => {
    const timer = window.setInterval(() => {
      setRemaining(Math.max(0, budgetSeconds - (elapsed() ?? 0)));
    }, 1000);
    return () => window.clearInterval(timer);
  }, [budgetSeconds, elapsed]);
  const mins = Math.floor(remaining / 60);
  const secs = String(remaining % 60).padStart(2, "0");
  return (
    <span role="timer" className="text-xs text-muted-foreground tabular-nums">
      {remaining ? `${copy.remaining} ${mins}:${secs}` : copy.overtime}
    </span>
  );
}

interface MistakeProps {
  mistake: MistakeView;
  onReviewed: () => void;
  onPendingChange: (pending: boolean) => void;
}

function MistakeReview({ mistake, onReviewed, onPendingChange }: MistakeProps) {
  const { t } = useTranslation();
  const copy = useSprintCopy();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const elapsed = useReviewSeconds();
  const [revealed, setRevealed] = useState(false);
  const [showPhoto, setShowPhoto] = useState(false);
  const revealRef = useRef<HTMLDivElement>(null);
  const photo = useQuery({
    queryKey: ["mistakePhoto", mistake.id],
    queryFn: () => api.mistakeReadImage(mistake.id),
    enabled: showPhoto && Boolean(mistake.sourceImagePath),
    gcTime: 0,
  });
  const question = useQuery({
    queryKey: ["question", mistake.questionId],
    queryFn: () => api.questionGet(mistake.questionId!),
    enabled: Boolean(mistake.questionId),
  });
  const review = useMutation({
    mutationFn: async () => {
      const seconds = elapsed();
      await api.mistakeUpdateStatus({ mistakeId: mistake.id, status: "reviewed" });
      recordPace("mistake", seconds);
    },
    onMutate: () => onPendingChange(true),
    onSuccess: async () => {
      await invalidateAfterMistakeMutation(qc);
      onReviewed();
    },
    onSettled: () => onPendingChange(false),
  });
  useEffect(() => {
    if (revealed) revealRef.current?.focus();
  }, [revealed]);
  const notes = [
    [t("practice.runner.referenceAnswer"), mistake.answerKey || question.data?.answerKey],
    [t("practice.runner.explanation"), mistake.explanation || question.data?.explanation],
    [t("mistakes.card.diagnosis"), mistake.diagnosis],
    [t("p2Learning.invariantRuleLabel"), mistake.invariantRule],
    [t("mistakes.card.notesLabel"), mistake.notes],
  ].filter(([, text]) => text?.trim());
  const studyArea = useStudyArea(!review.isPending && mistake.questionId ? {
    kind: "practice", entityId: mistake.questionId, courseId: mistake.courseId,
  } : null);
  return (
    <Card data-study-area={studyArea} className="space-y-3 p-4 [overflow-wrap:anywhere]" data-testid={`sprint-mistake-${mistake.id}`}>
      <DocRenderer content={mistake.stem} autoResolveCitations={false} />
      {mistake.sourceImagePath && (
        <div className="space-y-2">
          <Button type="button" size="sm" variant="outline" aria-expanded={showPhoto} onClick={() => setShowPhoto(!showPhoto)}>
            {t(showPhoto ? "mistakes.card.hidePhoto" : "mistakes.card.showPhoto")}
          </Button>
          {showPhoto && photo.isLoading && <span className="ms-2 text-xs">{t("common.loading")}</span>}
          {showPhoto && photo.error && <p role="alert" className="text-xs text-destructive">{errorText(photo.error)}</p>}
          {showPhoto && photo.data && (
            <img src={photo.data} alt={t("mistakes.card.photoSource")} className="max-h-72 max-w-full rounded-lg border object-contain" />
          )}
        </div>
      )}
      {question.isLoading && <p className="text-xs text-muted-foreground">{t("common.loading")}</p>}
      {question.error && <p role="alert" className="text-sm text-destructive">{errorText(question.error)}</p>}
      {question.data?.options?.map((option, index, all) => {
        const letter = String.fromCharCode(65 + index);
        return (
          <div key={index} className="flex items-baseline gap-2 text-sm">
            <span className="font-medium text-muted-foreground">{letter}.</span>
            <DocRenderer content={stripRedundantOptionPrefix(option, letter, all)} autoResolveCitations={false} inline />
          </div>
        );
      })}
      <Textarea rows={2} aria-label={copy.scratch} placeholder={copy.scratch} />
      {!revealed ? (
        <Button type="button" size="sm" onClick={() => setRevealed(true)} data-testid="sprint-compare">
          {notes.length ? copy.compare : copy.reflect}
        </Button>
      ) : (
        <div className="space-y-3" ref={revealRef} tabIndex={-1}>
          <div className="space-y-2 rounded-xl border border-primary/20 bg-primary/5 p-3 text-sm">
            {notes.length ? notes.map(([label, content]) => (
              <div key={label}>
                <p className="mb-1 text-xs font-medium text-muted-foreground">{label}</p>
                <DocRenderer content={content!} autoResolveCitations={false} />
              </div>
            )) : copy.reflection}
          </div>
          {review.error && <p role="alert" className="text-sm text-destructive">{errorText(review.error)}</p>}
          <Button
            type="button" size="sm" data-testid="sprint-mark-reviewed"
            disabled={review.isPending} onClick={() => review.mutate()}
          >
            {copy.mark}
          </Button>
        </div>
      )}
    </Card>
  );
}

interface SessionProps {
  tasks: SprintTask[];
  budgetSeconds: number;
  onClose: () => void;
}

export function SprintSession({ tasks, budgetSeconds, onClose }: SessionProps) {
  const { t } = useTranslation();
  const copy = useSprintCopy();
  const [index, setIndex] = useState(0);
  const [skipped, setSkipped] = useState(0);
  const [pending, setPending] = useState(false);
  const [answered, setAnswered] = useState(false);
  const [stopped, setStopped] = useState(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const task = stopped ? null : tasks[index];
  useEffect(() => {
    heading.current?.focus({ preventScroll: true });
    heading.current?.scrollIntoView?.({ block: "nearest" });
  }, [task]);
  const advance = () => {
    setAnswered(false);
    setIndex(index + 1);
  };
  const skip = () => {
    if (pending) return;
    setSkipped(skipped + 1);
    advance();
  };

  if (!task) {
    return (
      <section className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-primary/20 bg-primary/5 p-4" data-testid="sprint-summary">
        <div className="space-y-1">
          <h3 ref={heading} tabIndex={-1} className="flex flex-wrap items-center gap-2 rounded text-sm font-semibold focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring/60">
            <CheckCircle2 className="size-4 text-primary" aria-hidden="true" />
            {copy.complete} · {copy.completed(index - skipped + Number(answered), tasks.length)}
            {skipped > 0 && ` · ${copy.skipped(skipped)}`}
          </h3>
          <p className="text-xs text-muted-foreground">{copy.saved}</p>
        </div>
        <Button type="button" size="sm" onClick={onClose}>{copy.back}</Button>
      </section>
    );
  }
  const error = task.kind !== "card" ? t(`mistakes.errorTypes.${task.mistake.errorType}`, { defaultValue: "" }) : "";
  const topic = task.kind === "card" ? null : task.mistake.kpTitle;
  return (
    <section className="@container/review min-w-0 space-y-3" aria-label={copy.title} data-testid="sprint-session">
      <div className="space-y-2 rounded-xl border border-primary/20 bg-primary/5 px-3 py-2">
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          <h3 ref={heading} tabIndex={-1} className="flex items-center gap-2 rounded text-sm font-semibold tabular-nums focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring/60">
            <Timer className="size-4 text-primary" aria-hidden="true" />
            {copy.title} · {index + 1} / {tasks.length}
          </h3>
          <SprintClock budgetSeconds={budgetSeconds} />
          <div className="ms-auto flex gap-1">
            {!answered && (
              <Button type="button" size="sm" variant="ghost" disabled={pending} onClick={skip}>{copy.skip}</Button>
            )}
            <Button type="button" size="sm" variant="outline" disabled={pending} onClick={() => setStopped(true)}>
              {copy.stop}
            </Button>
          </div>
        </div>
        <div className="h-1 overflow-hidden rounded-full bg-foreground/10" aria-hidden="true">
          <div className="h-full bg-primary" style={{ width: `${100 * (index + Number(answered)) / tasks.length}%` }} />
        </div>
        <p role="status" className="text-xs leading-relaxed text-muted-foreground [overflow-wrap:anywhere]">
          <span className="font-medium text-foreground">{topic || copy[task.kind]}</span>
          {" · "}{copy.reason(task, error)} · {copy.duration(task.seconds)}
          {" ("}{task.fromHistory ? copy.history : copy.fallback}{")"}
        </p>
      </div>
      {task.kind === "card" ? (
        <FlashcardReviewer card={task.card} onRated={advance} onPendingChange={setPending} />
      ) : task.kind === "mistake" ? (
        <MistakeReview key={task.id} mistake={task.mistake} onReviewed={advance} onPendingChange={setPending} />
      ) : (
        <VariantReview key={task.id} questionId={task.question.id} onPendingChange={setPending}
          onAnswered={() => setAnswered(true)} onContinue={advance} />
      )}
    </section>
  );
}

function VariantReview({ questionId, onPendingChange, onAnswered, onContinue }: {
  questionId: string;
  onPendingChange: (value: boolean) => void;
  onAnswered: () => void;
  onContinue: () => void;
}) {
  const copy = useSprintCopy();
  const elapsed = useReviewSeconds();
  return (
    <QuizRunner
      questionIds={[questionId]}
      kpById={new Map()}
      onBackToBank={onContinue}
      sprint={{
        onPendingChange,
        onAnswered: () => {
          recordPace("practice", elapsed());
          onAnswered();
        },
        continueLabel: copy.next,
        unavailableLabel: copy.unavailable,
      }}
    />
  );
}
