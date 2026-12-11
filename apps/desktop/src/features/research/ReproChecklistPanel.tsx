import { useMemo, useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { CheckSquare, Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import { DocRenderer } from "@/components/DocRenderer";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { api, type PaperView, type ReproChecklistItem } from "@/lib/ipc";
import { cn } from "@/lib/utils";

export function parseReproChecklist(raw: string | null | undefined): ReproChecklistItem[] {
  if (!raw || !raw.trim()) return [];
  try {
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter((item): item is Record<string, unknown> => Boolean(item && typeof item === "object"))
      .map((item, idx) => ({
        id: typeof item.id === "string" && item.id.trim() ? item.id : `item-${idx + 1}`,
        category: typeof item.category === "string" ? item.category : "General",
        item: typeof item.item === "string" ? item.item : String(item.item ?? ""),
        status: typeof item.status === "string" ? item.status : "partial",
        checked: Boolean(item.checked),
        evidenceCitation:
          typeof item.evidenceCitation === "string" ? item.evidenceCitation : null,
      }))
      .filter((item) => item.item.trim().length > 0);
  } catch {
    return [];
  }
}

export interface ReproChecklistPanelProps {
  paper: PaperView;
  onRunAudit?: () => void;
  auditing?: boolean;
}

export function ReproChecklistPanel({
  paper,
  onRunAudit,
  auditing = false,
}: ReproChecklistPanelProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const [saveError, setSaveError] = useState<string | null>(null);

  const items = useMemo(
    () => parseReproChecklist(paper.reproChecklistJson),
    [paper.reproChecklistJson],
  );

  const grouped = useMemo(() => {
    const map = new Map<string, ReproChecklistItem[]>();
    for (const item of items) {
      const cat = item.category || "General";
      const list = map.get(cat) ?? [];
      list.push(item);
      map.set(cat, list);
    }
    return Array.from(map.entries());
  }, [items]);

  const updateMutation = useMutation({
    mutationFn: (nextItems: ReproChecklistItem[]) =>
      api.researchPaperUpdate({
        id: paper.id,
        reproChecklistJson: JSON.stringify(nextItems),
      }),
    onMutate: () => setSaveError(null),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["researchPapers"] }),
        qc.invalidateQueries({ queryKey: ["researchPaper", paper.id] }),
        qc.invalidateQueries({ queryKey: ["researchPaperByMaterial"] }),
      ]);
    },
    onError: (err) => setSaveError(errorText(err)),
  });

  const checkedCount = items.filter((item) => item.checked).length;
  const pct = items.length > 0 ? Math.round((checkedCount / items.length) * 100) : 0;

  const handleToggle = (id: string) => {
    const next = items.map((item) =>
      item.id === id ? { ...item, checked: !item.checked } : item,
    );
    updateMutation.mutate(next);
  };

  return (
    <Card data-testid="repro-checklist-panel">
      <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-3">
        <div className="space-y-1">
          <CardTitle className="flex items-center gap-2 text-base">
            <CheckSquare className="size-4 text-primary" />
            {t("research.workspace.review.reproTitle")}
          </CardTitle>
          {items.length > 0 && (
            <div className="text-xs text-muted-foreground">
              {t("research.workspace.review.reproProgress", {
                done: checkedCount,
                total: items.length,
                pct,
              })}
            </div>
          )}
        </div>
        {onRunAudit && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="repro-run-audit-btn"
            disabled={auditing}
            onClick={onRunAudit}
          >
            {auditing ? <Loader2 className="size-3.5 animate-spin" /> : null}
            {t("research.workspace.review.reproBtn")}
          </Button>
        )}
      </CardHeader>

      <CardContent className="space-y-4 text-xs">
        {saveError && (
          <div
            role="alert"
            className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-destructive"
          >
            {saveError}
          </div>
        )}

        {items.length > 0 && (
          <div className="h-2 w-full overflow-hidden rounded-full bg-muted">
            <div
              data-testid="repro-progress-bar"
              className="h-full bg-emerald-500 transition-all"
              style={{ width: `${pct}%` }}
            />
          </div>
        )}

        {items.length === 0 ? (
          <div
            data-testid="repro-checklist-empty"
            className="rounded-lg border border-dashed border-border p-4 text-center text-muted-foreground"
          >
            {t("research.workspace.review.reproEmpty")}
          </div>
        ) : (
          <div className="space-y-4">
            {grouped.map(([category, catItems]) => (
              <div key={category} className="space-y-2">
                <div className="text-[11px] font-semibold uppercase tracking-wide text-muted-foreground">
                  {category}
                </div>
                <div className="space-y-1.5">
                  {catItems.map((item) => (
                    <div
                      key={item.id}
                      data-testid={`repro-item-${item.id}`}
                      className="ks-glass-surface rounded-xl border border-[var(--ks-glass-border)] p-2.5 hover:bg-accent/40"
                    >
                      <label className="flex cursor-pointer items-start justify-between gap-2">
                        <span className="flex min-w-0 items-start gap-2">
                          <input
                            type="checkbox"
                            checked={item.checked}
                            disabled={updateMutation.isPending}
                            onChange={() => handleToggle(item.id)}
                            className="mt-0.5 size-4 shrink-0 accent-primary"
                          />
                          <span
                            className={cn(
                              "leading-relaxed",
                              item.checked && "line-through text-muted-foreground",
                            )}
                          >
                            {item.item}
                          </span>
                        </span>
                        <Badge
                          className={cn(
                            "shrink-0 text-[10px]",
                            item.status === "present"
                              ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                              : item.status === "missing"
                                ? "border-destructive/40 bg-destructive/10 text-destructive"
                                : "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300",
                          )}
                        >
                          {t(`research.workspace.review.reproStatuses.${item.status}`, {
                            defaultValue: item.status,
                          })}
                        </Badge>
                      </label>
                      {item.evidenceCitation?.trim() && (
                        <div
                          data-testid={`repro-evidence-${item.id}`}
                          className="mt-1.5 pl-6 text-[11px] text-muted-foreground"
                        >
                          <DocRenderer
                            content={item.evidenceCitation}
                            inline
                            autoResolveCitations
                          />
                        </div>
                      )}
                    </div>
                  ))}
                </div>
              </div>
            ))}
          </div>
        )}
      </CardContent>
    </Card>
  );
}
