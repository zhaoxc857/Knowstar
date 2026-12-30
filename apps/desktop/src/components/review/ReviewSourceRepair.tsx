import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api, type Material } from "@/lib/ipc";
import { materialImportQueue } from "@/lib/materialImportQueue";
import type { SourceSummary } from "@/lib/reviewIpc";
import { useSourceWrite } from "./PrepareSelection";

function reason(file: Material, row?: SourceSummary) {
  if (file.parseStatus === "failed") return "failed";
  if (file.parseStatus !== "ready") return "pending";
  if (row?.revision) return "unreadable";
  if (!["pdf", "ppt", "pptx"].includes(file.kind)) return "unsupported";
  return "missing";
}

export function ReviewSourceRepair({
  skipped, rows, disabled, onRepaired, onNavigateAway,
}: {
  skipped: Material[];
  rows: SourceSummary[];
  disabled: boolean;
  onRepaired: (ids: string[]) => void;
  onNavigateAway?: () => void;
}) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const { workspace } = materialImportQueue(useQueryClient());
  const [progress, setProgress] = useState("");
  const groups = new Map<ReturnType<typeof reason>, Material[]>();
  for (const file of skipped) {
    const key = reason(file, rows.find((row) => row.materialId === file.id));
    const group = groups.get(key) ?? [];
    group.push(file);
    groups.set(key, group);
  }
  const targets = groups.get("missing") ?? [];
  const repair = useSourceWrite(async (files: Material[]) => {
    const { generation } = workspace.getState();
    const done: string[] = [];
    const failures = new Map<string, string>();
    for (const [i, { id, sha256, title }] of files.entries()) {
      const current = workspace.getState();
      if (current.restoring || current.generation !== generation) break;
      setProgress(t("review.index.progress", { current: i + 1, total: files.length, title }));
      try {
        await api.materialRepairReviewSource({ id, sha256 });
        done.push(id);
      } catch (error) {
        failures.set(id, errorText(error));
      }
    }
    if (done.length) onRepaired(done);
    return { done, failures };
  });
  const failed = targets.filter((m) => repair.data?.failures.has(m.id));
  if (!skipped.length && !repair.isPending && !repair.data?.done.length) return null;

  return (
    <div className="space-y-2 rounded-xl border border-foreground/10 bg-muted/30 px-3 py-2.5 leading-5">
      {targets.length > 0 && (
        <div className="flex flex-wrap items-center gap-2">
          <p className="min-w-0 flex-1 basis-56">{t("review.index.hint")}</p>
          <Button
            type="button"
            size="sm"
            disabled={disabled || repair.isPending}
            data-testid="review-repair-index"
            onClick={() => repair.run(targets)}
          >
            {t(failed.length ? "review.index.retry" : "review.index.build", { n: targets.length })}
          </Button>
        </div>
      )}
      {repair.isPending && <p role="status" className="break-words">{progress}</p>}
      {!!repair.data?.done.length && (
        <p role="status" className="text-primary-text">
          {t("review.index.done", { n: repair.data.done.length })}
        </p>
      )}
      {failed.length > 0 && (
        <p role="alert" className="break-words text-destructive">
          {t("review.index.error", { n: failed.length })} {repair.data?.failures.get(failed[0].id)}
        </p>
      )}
      {[...groups].map(([key, files]) => (
        <details key={key} className="text-muted-foreground">
          <summary className="cursor-pointer hover:text-foreground">
            {t("review.index." + key, { n: files.length })}
          </summary>
          <ul className="max-h-36 space-y-1 overflow-auto py-1 pl-3">
            {files.map(({ id, title }) => (
              <li key={id} className="break-words">
                <Link
                  to={"/reader/" + encodeURIComponent(id)}
                  onClick={disabled ? (e) => e.preventDefault() : onNavigateAway}
                  aria-disabled={disabled}
                  className="text-primary-text underline-offset-2 hover:underline"
                  data-testid={"review-rebuild-" + id}
                >
                  {title}
                </Link>
                {repair.data?.failures.has(id) && <> · {repair.data.failures.get(id)}</>}
              </li>
            ))}
          </ul>
        </details>
      ))}
    </div>
  );
}
