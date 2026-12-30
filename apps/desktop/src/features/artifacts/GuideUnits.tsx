import { lazy, memo, Suspense, useState } from "react";
import { CheckCircle2, ChevronDown, Circle, CircleAlert, Loader2, RotateCcw } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { ArtifactDetail, TaskDetailView } from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useGuideCopy } from "./guideCopy";

const DocExcerpt = lazy(() => import("@/components/DocExcerpt").then((m) => ({ default: m.DocExcerpt })));
const DocRenderer = lazy(() => import("@/components/DocRenderer").then((m) => ({ default: m.DocRenderer })));

export type GuideUnit = NonNullable<TaskDetailView["guideUnits"]>[number];

interface Props {
  detail: TaskDetailView;
  citations?: ArtifactDetail["citations"];
  onRewrite?: (unit: GuideUnit) => void;
  estimating?: number;
  busy?: boolean;
}

export const GuideUnits = memo(function GuideUnits({ detail, citations, onRewrite, estimating, busy }: Props) {
  const copy = useGuideCopy();
  const [expanded, setExpanded] = useState<number>();
  const units = detail.guideUnits ?? [];
  const saved = units.filter((unit) => unit.contentMd).length;
  const current = detail.steps.find((step) => step.status === "running" || step.status === "failed");
  const failed = current?.status === "failed";

  return (
    <section className="min-w-0 text-sm">
      <header className="mb-2 flex flex-wrap items-center justify-between gap-2">
        <h4 className="font-medium">{copy.units}</h4>
        <span className="text-xs tabular-nums text-muted-foreground" role="status">
          {current?.stepKey === "overview" && (failed ? copy.overviewFailed : copy.overview)}{" "}
          {copy.saved} {saved}/{units.length}
        </span>
      </header>
      <ol className="max-h-[min(56vh,34rem)] divide-y divide-border overflow-auto rounded-xl border border-border bg-background/40">
        {units.map((unit) => {
          const active = current?.stepKey.startsWith(`units:${unit.index}:`);
          const check = current?.stepKey.endsWith(":check");
          const ready = Boolean(unit.contentMd);
          const open = expanded === unit.index;
          const status = ready ? copy.saved : !active ? copy.waiting : failed
            ? (check ? copy.checkFailed : copy.failed) : (check ? copy.checking : copy.drafting);
          const Icon = ready ? CheckCircle2 : !active ? Circle : failed ? CircleAlert : Loader2;
          return (
            <li key={unit.index}>
              <div className="flex items-center gap-1 pr-2">
                <button
                  type="button"
                  className="flex min-w-0 flex-1 items-center gap-2 rounded-lg px-3 py-2.5 text-left enabled:hover:bg-muted/60 focus-visible:ring-2 focus-visible:ring-ring"
                  aria-expanded={ready ? open : undefined}
                  disabled={!ready}
                  onClick={() => setExpanded(open ? undefined : unit.index)}
                >
                  <Icon aria-hidden className={cn("size-4 shrink-0", ready ? "text-emerald-600 dark:text-emerald-400" :
                    !active ? "text-muted-foreground" : failed ? "text-destructive" : "animate-spin text-primary")} />
                  <span className="min-w-0 flex-1">
                    <span className="block break-words py-1 font-medium" title={unit.title}>
                      {unit.index + 1}. <Suspense fallback={unit.title}><DocExcerpt text={unit.title} /></Suspense>
                    </span>
                    {unit.materialTitle !== unit.title && (
                      <span className="block truncate text-xs text-muted-foreground" title={unit.materialTitle}>{unit.materialTitle}</span>
                    )}
                  </span>
                  <span className={cn("shrink-0 text-xs", ready && "sr-only", active && failed ? "text-destructive" : "text-muted-foreground")}>{status}</span>
                  {ready && <ChevronDown aria-hidden className={cn("size-4 shrink-0 text-muted-foreground transition-transform", open && "rotate-180")} />}
                </button>
                {ready && onRewrite && (
                  <Button size="sm" variant="ghost" disabled={busy} aria-label={`${copy.rewrite} ${unit.title}`} onClick={() => onRewrite(unit)}>
                    <RotateCcw aria-hidden className={cn(estimating === unit.index && "animate-spin")} />
                    {estimating === unit.index ? copy.estimate : copy.rewrite}
                  </Button>
                )}
              </div>
              {open && unit.contentMd && (
                <div className="min-w-0 overflow-x-auto border-t border-border bg-card px-4 py-3">
                  <Suspense fallback={<Loader2 aria-hidden className="size-4 animate-spin" />}>
                    <DocRenderer content={unit.contentMd} citations={citations} autoResolveCitations={false} />
                  </Suspense>
                </div>
              )}
            </li>
          );
        })}
      </ol>
    </section>
  );
});
