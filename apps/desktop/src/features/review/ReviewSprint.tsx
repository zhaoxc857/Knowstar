import { DocExcerpt } from "@/components/DocExcerpt";
import { useMemo, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowRight, ChevronDown, Timer } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { api } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { buildReviewSprint, canVerify, readPace, SPRINT_CARD_LIMIT, type SprintTask } from "./sprintPlanner";
import { useSprintCopy } from "./sprintCopy";
import { SprintSession } from "./SprintSession";

interface Scope {
  courseId: string | null;
  planId: string | null;
  materialId?: string;
}

function useReviewCards(scope: Scope, enabled: boolean) {
  return useQuery({
    queryKey: ["reviewDueCards", scope, SPRINT_CARD_LIMIT],
    queryFn: async () => (await api.reviewDueCards({ ...scope, limit: SPRINT_CARD_LIMIT })) ?? [],
    enabled,
  });
}

export type RenderFlashcards = (cards: ReturnType<typeof useReviewCards>, planner: ReactNode) => ReactNode;

interface Props {
  scope: Scope;
  dueScope?: Scope;
  disabled?: boolean;
  children?: RenderFlashcards;
}

const colors = {
  card: "bg-primary",
  mistake: "bg-amber-500",
  practice: "bg-teal-500",
};

function TaskPreview({ tasks, deferredBudget }: { tasks: SprintTask[]; deferredBudget?: number }) {
  const { t } = useTranslation();
  const copy = useSprintCopy();
  const [limit, setLimit] = useState(30);
  return (
    <div className="mt-3 space-y-2 border-t border-primary/15 pt-2 text-xs">
      <p className="text-muted-foreground">{deferredBudget ? copy.deferredReason : copy.rules}</p>
      <ol className="max-h-60 divide-y divide-border overflow-y-auto pe-1" tabIndex={0}
        aria-label={deferredBudget ? copy.deferredList : copy.preview}>
        {tasks.slice(0, limit).map((task, index) => {
          const title = task.kind === "card" ? task.card.front :
            task.kind === "practice" ? task.question.stem : task.mistake.stem;
          const error = task.kind !== "card" ? t(`mistakes.errorTypes.${task.mistake.errorType}`, { defaultValue: "" }) : "";
          return (
            <li key={task.id} className="flex items-baseline gap-2 py-2">
              <span className="min-w-5 text-muted-foreground tabular-nums">{index + 1}</span>
              <div className="min-w-0 flex-1 space-y-1">
                <div className="max-h-28 overflow-auto font-medium leading-relaxed" title={title}>{copy[task.kind]} · <DocExcerpt text={title} /></div>
                <div className="text-muted-foreground">{deferredBudget
                  ? task.seconds > deferredBudget ? copy.longer : copy.noRoom
                  : copy.reason(task, error)}</div>
              </div>
              <span className="shrink-0 tabular-nums" title={task.fromHistory ? copy.history : copy.fallback}>
                {copy.duration(task.seconds)}
              </span>
            </li>
          );
        })}
      </ol>
      {tasks.length > limit && (
        <Button type="button" variant="ghost" size="sm" onClick={() => setLimit(limit + 30)}>
          {copy.more} · {limit} / {tasks.length}
        </Button>
      )}
    </div>
  );
}

export function ReviewSprint({ scope, dueScope = scope, disabled, children }: Props) {
  const { t } = useTranslation();
  const copy = useSprintCopy();
  const [preset, setPreset] = useState<number | null>(15);
  const [custom, setCustom] = useState("10");
  const [expanded, setExpanded] = useState<"order" | "deferred" | null>(null);
  const [session, setSession] = useState<SprintTask[] | null>(null);
  const minutes = preset ?? Number(custom);
  const valid = Number.isInteger(minutes) && minutes > 0 && minutes <= 180;
  const budgetSeconds = valid ? minutes * 60 : 0;
  // The active session runs from a fixed snapshot. Keep invalidating on every
  // submission, but wait until returning to the planner to reload the backlog.
  const enabled = !session && Boolean(scope.planId || scope.courseId || scope.materialId);
  // Older standalone cards may belong to the implicit course. Mistakes and
  // variants must still be filtered by the selected material.
  const cards = useReviewCards(dueScope, enabled);
  const mistakes = useQuery({
    queryKey: ["mistakes", scope],
    queryFn: async () => (await api.mistakesList(scope)) ?? [],
    enabled,
  });
  const needsVariants = enabled && Boolean(mistakes.data?.some(canVerify));
  const variants = useQuery({
    queryKey: ["questions", { ...scope, source: "variant" }],
    queryFn: async () => (await api.questionsList({ ...scope, source: "variant" })) ?? [],
    enabled: needsVariants,
  });
  const plan = useMemo(() => buildReviewSprint({
    cards: cards.data ?? [],
    mistakes: mistakes.data ?? [],
    variants: variants.data,
    budgetSeconds,
    pace: readPace(),
    now: Date.now(),
  }), [cards.data, mistakes.data, variants.data, budgetSeconds]);
  if (session) {
    return <SprintSession tasks={session} budgetSeconds={budgetSeconds} onClose={() => setSession(null)} />;
  }

  const queries = needsVariants ? [cards, mistakes, variants] : [cards, mistakes];
  const failed = queries.filter((query) => query.isError);
  const loading = queries.some((query) => query.isFetching);
  const capped = (cards.data?.length ?? 0) >= SPRINT_CARD_LIMIT;
  const groups = (["card", "mistake", "practice"] as const).map((kind) => {
    const tasks = plan.tasks.filter((task) => task.kind === kind);
    return { kind, count: tasks.length, seconds: tasks.reduce((sum, task) => sum + task.seconds, 0) };
  }).filter((group) => group.count > 0);
  const hasWork = plan.tasks.length + plan.deferred > 0;
  const planner = (
    <>
      {failed.length > 0 ? (
        <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground" role="alert">
          {copy.title} · {copy.loadError}
          <Button type="button" size="sm" variant="ghost" onClick={() => {
            for (const query of failed) void query.refetch();
          }}>
            {copy.retry}
          </Button>
        </div>
      ) : hasWork ? (
        <section
          aria-label={copy.title}
          data-testid="review-sprint"
          className="@container/sprint min-w-0 rounded-xl border border-primary/20 bg-primary/5 p-3"
        >
          <div className="flex flex-wrap items-center gap-2">
            <h3 className="me-auto flex items-center gap-2 text-sm font-semibold">
              <Timer className="size-4 text-primary" aria-hidden="true" />
              {copy.title}
            </h3>
            <div role="group" aria-label={copy.timeLabel} className="flex max-w-full flex-wrap gap-0.5 rounded-lg bg-background/75 p-0.5">
              {[15, 30, null].map((value) => (
                <button
                  key={value ?? "custom"}
                  type="button"
                  aria-pressed={preset === value}
                  data-testid={`sprint-minutes-${value ?? "custom"}`}
                  className={cn(
                    "rounded-md px-2.5 py-1.5 text-xs font-medium focus-visible:ring-2 focus-visible:ring-ring",
                    preset === value ? "bg-primary/15 text-primary-text" : "text-muted-foreground hover:bg-accent",
                  )}
                  onClick={() => setPreset(value)}
                >
                  {value ? `${value} ${copy.minutes}` : copy.custom}
                </button>
              ))}
            </div>
            {preset === null && (
              <label className="flex items-center gap-1.5 text-xs">
                <Input
                  type="number" min={1} max={180} step={1}
                  className="h-8 w-20 px-2 tabular-nums"
                  aria-label={copy.timeLabel}
                  aria-invalid={!valid}
                  value={custom}
                  onChange={(e) => setCustom(e.target.value)}
                />
                {copy.minutes}
              </label>
            )}
            <Button
              type="button" size="sm"
              data-testid="sprint-start"
              className={preset === null ? "@max-[390px]/sprint:flex-1" : "@max-[390px]/sprint:w-full"}
              disabled={disabled || loading || !plan.tasks.length}
              onClick={() => setSession(plan.tasks)}
            >
              {copy.start}
              <ArrowRight aria-hidden="true" />
            </Button>
          </div>
          {plan.tasks.length > 0 && (
            <div className="mt-2.5 flex h-1.5 gap-px overflow-hidden rounded-full bg-foreground/10" aria-hidden="true">
              {groups.map(({ kind, seconds }) => (
                <span key={kind} className={colors[kind]} style={{ width: `${100 * seconds / budgetSeconds}%` }} />
              ))}
            </div>
          )}
          <div className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
            <div role="status" className="me-auto flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1 tabular-nums">
              {loading ? t("common.loading") : !valid ? copy.invalid : !plan.tasks.length ? copy.short : (
                <>
                  {groups.map(({ kind, count }) => (
                    <span key={kind} className="inline-flex items-center gap-1.5">
                      <span aria-hidden="true" className={cn("size-2 rounded-sm", colors[kind])} />
                      {copy[kind]} {count}
                    </span>
                  ))}
                  <span className="font-medium">{copy.estimate} {copy.duration(plan.seconds)}</span>
                </>
              )}
            </div>
            {valid && plan.deferred > 0 && (
              <button type="button" className="inline-flex items-center gap-1 rounded py-1 text-primary-text hover:underline"
                aria-expanded={expanded === "deferred"} data-testid="sprint-deferred"
                onClick={() => setExpanded(expanded === "deferred" ? null : "deferred")}>
                {copy.deferred(plan.deferred, capped)}
                <ChevronDown className={cn("size-3.5", expanded === "deferred" && "rotate-180")} aria-hidden="true" />
              </button>
            )}
            {plan.tasks.length > 0 && (
              <button
                type="button" className="inline-flex items-center gap-1 rounded py-1 text-primary-text hover:underline"
                aria-expanded={expanded === "order"} onClick={() => setExpanded(expanded === "order" ? null : "order")}
              >
                {copy.preview}
                <ChevronDown className={cn("size-3.5", expanded === "order" && "rotate-180")} aria-hidden="true" />
              </button>
            )}
          </div>
          {expanded === "order" && plan.tasks.length > 0 && <TaskPreview tasks={plan.tasks} />}
          {expanded === "deferred" && valid && plan.deferred > 0 && (
            <TaskPreview tasks={plan.deferredTasks} deferredBudget={budgetSeconds} />
          )}
        </section>
      ) : !children && !loading && scope.courseId ? (
        <Link
          to={`/courses/${encodeURIComponent(scope.courseId)}?tab=review`}
          className="inline-flex max-w-full items-center gap-2 text-sm text-primary-text hover:underline"
        >
          <Timer className="size-4 shrink-0" aria-hidden="true" />
          {copy.empty}
          <ArrowRight className="size-4 shrink-0" aria-hidden="true" />
        </Link>
      ) : null}
    </>
  );
  return children ? children(cards, planner) : planner;
}
