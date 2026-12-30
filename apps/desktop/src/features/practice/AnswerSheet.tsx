import { useEffect, useRef } from "react";
import { useTranslation } from "react-i18next";
import type { GuideCardState } from "@/lib/reviewIpc";
import { cn } from "@/lib/utils";

const states = {
  untouched: { symbol: "○", color: "text-muted-foreground" },
  draft: { symbol: "✎", color: "bg-primary/10 text-primary-text" },
  pending: { symbol: "…", color: "bg-amber-500/10 text-amber-800 dark:text-amber-300" },
  correct: { symbol: "✓", color: "bg-emerald-500/10 text-emerald-800 dark:text-emerald-300" },
  incorrect: { symbol: "×", color: "bg-destructive/10 text-destructive" },
};
type Status = keyof typeof states;

export function AnswerSheet({ ids, current, cards, drafts, go }: {
  ids: string[];
  current: string;
  cards: Map<string, GuideCardState>;
  drafts: Set<string>;
  go: (id: string) => void;
}) {
  const { t } = useTranslation();
  const active = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    active.current?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [current]);
  const counts = { untouched: 0, draft: 0, pending: 0, correct: 0, incorrect: 0 };
  const items = ids.map((id) => {
    const card = cards.get(id);
    const state: Status = card?.status === "submitted" ? "pending"
      : drafts.has(id) ? "draft"
      : card?.status !== "graded" ? "untouched"
      : (card.score ?? 0) >= 0.8 ? "correct" : "incorrect";
    counts[state]++;
    return state;
  });
  return (
    <nav aria-label={t("practice.sheet.title")} className="min-w-0 space-y-2 rounded-xl border border-border bg-card/60 p-3">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs tabular-nums">
        <strong className="text-sm">{t("practice.sheet.title")}</strong>
        {(Object.keys(states) as Status[]).map(state =>
          <span className="whitespace-nowrap" key={state}>
            <span aria-hidden="true" className={cn("mr-1 rounded px-1", states[state].color)}>{states[state].symbol}</span>
            {t(`practice.sheet.${state}`)} {counts[state]}
          </span>
        )}
      </div>
      <div className="flex max-h-32 flex-wrap gap-1.5 overflow-y-auto p-1">
        {ids.map((id, i) => {
          const state = items[i];
          return (
            <button key={id} type="button" ref={id === current ? active : undefined}
              aria-current={id === current ? "step" : undefined}
              aria-label={t("practice.sheet.question", { number: i + 1, state: t(`practice.sheet.${state}`) })}
              className={cn("flex min-h-9 min-w-10 items-center justify-center gap-1 rounded-lg border border-border px-2 text-sm tabular-nums hover:border-primary focus-visible:outline-2 focus-visible:outline-ring",
                states[state].color, id === current && "border-primary font-semibold ring-1 ring-primary")}
              onClick={() => go(id)}>
              {i + 1}<span aria-hidden="true">{states[state].symbol}</span>
            </button>
          );
        })}
      </div>
    </nav>
  );
}
