import type { MistakeView, QuestionView, ReviewCardView } from "@/lib/ipc";

export const SPRINT_CARD_LIMIT = 1000;
const DEFAULT_SECONDS = { card: 30, mistake: 120, practice: 90 };
// A tap can be a valid rating without measuring a full study task. These
// cutoffs affect estimates only, never the saved rating or elapsed time.
const MIN_PACE_SECONDS = { card: 3, mistake: 10, practice: 10 };
type Kind = keyof typeof DEFAULT_SECONDS;
type Pace = Partial<Record<Kind, number>>;

export type SprintTask = {
  id: string;
  seconds: number;
  fromHistory: boolean;
  days: number;
  related: number;
} & (
  | { kind: "card"; card: ReviewCardView }
  | { kind: "mistake"; mistake: MistakeView }
  | { kind: "practice"; mistake: MistakeView; question: QuestionView }
);

interface SprintInput {
  cards: ReviewCardView[];
  mistakes: MistakeView[];
  variants?: QuestionView[];
  pace?: Pace;
  budgetSeconds: number;
  now: number;
}

function usableForPace(kind: Kind, value: unknown): value is number {
  return typeof value === "number" && value >= MIN_PACE_SECONDS[kind] && value <= 7200;
}

function median(samples: number[]) {
  // A single unusually fast answer or long pause should not set the pace
  // for every unseen problem. Three samples can outvote one outlier.
  if (samples.length < 3) return undefined;
  samples.sort((a, b) => a - b);
  const middle = Math.floor(samples.length / 2);
  return (samples[middle] + samples[Math.ceil(samples.length / 2) - 1]) / 2;
}

// Store recent timings only. Private mode or a corrupt sample must not block a review.
function samplesFor(kind: Kind) {
  const key = `knowstar.review.seconds.${kind}`;
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(key) ?? "[]");
    return { key, samples: Array.isArray(parsed) ? parsed.filter(v => usableForPace(kind, v)).slice(-20) : [] };
  } catch {
    return { key, samples: [] };
  }
}

export function recordPace(kind: Kind, seconds?: number) {
  if (!usableForPace(kind, seconds)) return;
  const { key, samples } = samplesFor(kind);
  try {
    localStorage.setItem(key, JSON.stringify([...samples.slice(-19), seconds]));
  } catch {
    // Timing is optional.
  }
}

export function readPace(): Pace {
  return {
    card: median(samplesFor("card").samples),
    mistake: median(samplesFor("mistake").samples),
    practice: median(samplesFor("practice").samples),
  };
}

export function canVerify(mistake: MistakeView) {
  return mistake.status === "reviewed" && !mistake.verifiedByAttemptId &&
    mistake.variantQuestionIds?.length > 0;
}

export function buildReviewSprint({
  cards, mistakes, variants = [], pace = {}, budgetSeconds, now,
}: SprintInput) {
  const daysSince = (time: number) => Math.max(0, Math.floor((now - time) / 86_400_000));
  const due = cards.filter((card) => card.dueAt <= now);
  const typicalCard = usableForPace("card", pace.card) ? pace.card :
    median(due.map(card => card.meanSeconds).filter(value => usableForPace("card", value)));
  const timing = (kind: Kind, mean?: number | null) => {
    const history = usableForPace(kind, mean) ? mean : kind === "card" ? typicalCard : pace[kind];
    const fromHistory = usableForPace(kind, history);
    return { seconds: fromHistory ? Math.ceil(history) : DEFAULT_SECONDS[kind], fromHistory };
  };

  const open = mistakes.filter((m) => m.status === "open" && m.stem?.trim());
  const byTopic = new Map<string, number>();
  for (const m of open) {
    for (const id of new Set([m.kpId, ...(m.kpIds ?? [])])) {
      if (id) byTopic.set(id, (byTopic.get(id) ?? 0) + 1);
    }
  }
  const recall = due.map((card) => ({
    kind: "card" as const, id: `card:${card.id}`, card,
    days: daysSince(card.dueAt), related: byTopic.get(card.kpId ?? "") ?? 0,
    ...timing("card", card.meanSeconds),
  })).sort((a, b) =>
    Number(a.card.state === "new") - Number(b.card.state === "new") ||
    b.card.lapses - a.card.lapses || b.days - a.days ||
    b.related - a.related || a.card.dueAt - b.card.dueAt,
  );
  const repair = open.map((mistake) => ({
    kind: "mistake" as const, id: `mistake:${mistake.id}`, mistake,
    days: daysSince(mistake.createdAt), related: byTopic.get(mistake.kpId ?? "") ?? 0,
    ...timing("mistake"),
  })).sort((a, b) => b.related - a.related || a.mistake.createdAt - b.mistake.createdAt);

  // Use at most one existing, locally graded variant per parent. Some variants
  // belong to several mistakes, so a single answer can verify multiple parents.
  const questions = new Map(variants.filter((q) =>
    q.source === "variant" && q.stem.trim() &&
    (q.kind === "tf" || q.kind === "fill_blank" ||
      (["single_choice", "multi_choice", "mcq"].includes(q.kind) && q.options.length > 1)),
  ).map((q) => [q.id, q]));
  for (const m of open) {
    if (m.questionId) questions.delete(m.questionId);
    // A passing variant resolves every linked parent. Avoid offering it before
    // a still-open parent in this same queue has been reviewed.
    for (const id of m.variantQuestionIds ?? []) questions.delete(id);
  }
  const verify: SprintTask[] = [];
  for (const mistake of mistakes.filter(canVerify).sort((a, b) => a.updatedAt - b.updatedAt)) {
    const question = mistake.variantQuestionIds.map((id) => questions.get(id))
      .find((q) => q?.courseId === mistake.courseId);
    if (!question) continue;
    questions.delete(question.id);
    verify.push({
      kind: "practice", id: `practice:${question.id}`, question, mistake,
      days: daysSince(mistake.updatedAt), related: 0, ...timing("practice"),
    });
  }

  // Allocate by time, not task count. Give recall twice the share of either
  // exercise type, and immediately reuse spare time when one queue runs out.
  const queues = [
    { items: recall, weight: 2, spent: 0, index: 0 },
    { items: repair, weight: 1, spent: 0, index: 0 },
    { items: verify, weight: 1, spent: 0, index: 0 },
  ];
  const tasks: SprintTask[] = [];
  const deferredTasks: SprintTask[] = [];
  let seconds = 0;
  const budget = Number.isFinite(budgetSeconds) ? budgetSeconds : 0;
  while (true) {
    const next = queues.filter((q) => q.index < q.items.length)
      .sort((a, b) => a.spent / a.weight - b.spent / b.weight)[0];
    if (!next) break;
    const item = next.items[next.index++];
    if (seconds + item.seconds > budget) {
      deferredTasks.push(item);
      continue;
    }
    tasks.push(item);
    seconds += item.seconds;
    next.spent += item.seconds;
  }
  return { tasks, seconds, deferredTasks, deferred: deferredTasks.length };
}
