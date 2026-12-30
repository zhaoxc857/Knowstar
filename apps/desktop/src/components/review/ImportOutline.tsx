import { useState, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { api, type Material } from "@/lib/ipc";
import { materialImportQueue } from "@/lib/materialImportQueue";
import type { ApplyReq } from "@/lib/reviewIpc";
import { OutlineConfirmation } from "./OutlineConfirmation";
import { useSourceBusy, useSourceWrite } from "./PrepareSelection";

type Selection = { request: ApplyReq; ids: string[] };

export function ImportOutline({ materials, children }: { materials: Material[]; children?: ReactNode }) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const [open, setOpen] = useState(false);
  const busy = useSourceBusy();
  const apply = useSourceWrite(async ({ request, ids }: Selection) => {
    const receipt = await api.reviewPrepareApply(request);
    const expected = new Set(ids);
    if (
      receipt.items.some((item) =>
        item.kind !== "outline" || item.page !== null || !expected.delete(item.materialId)
      ) || expected.size > 0
    ) throw { code: "review_output_invalid", message: "" };
    return receipt.items;
  }, true);

  if (open) {
    return (
      <OutlineFiles
        materialIds={materials.map((m) => m.id)}
        busy={busy}
        onConfirm={apply.run}
        onClose={() => setOpen(false)}
      />
    );
  }
  if (apply.isPending) return <span role="status">{t("reader.aiOutlineGenerating")}</span>;
  return (
    <>
      <Button
        type="button"
        variant="outline"
        size="sm"
        disabled={busy}
        data-testid="import-outline-open"
        onClick={() => {
          apply.reset();
          setOpen(true);
        }}
      >
        <Sparkles aria-hidden="true" />
        {t("reader.aiOutline")}
      </Button>
      {children}
      {apply.error && <p role="alert" className="basis-full text-destructive">{errorText(apply.error)}</p>}
      {apply.data && (
        <div role="status" className="max-h-32 basis-full space-y-1 overflow-y-auto">
          {apply.data.map((item) => (
            <p key={item.materialId} className="break-words" data-testid={"import-outline-" + item.status}>
              {materials.find((m) => m.id === item.materialId)?.title} · {t("reader.aiOutline")} · {t("review.v1." + item.status)}
              {item.code && " · " + errorText({ code: item.code, message: "" })}
            </p>
          ))}
        </div>
      )}
    </>
  );
}

function OutlineFiles({ materialIds, busy, onConfirm, onClose }: {
  materialIds: string[];
  busy: boolean;
  onConfirm: (input: Selection) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const { generation } = useStore(materialImportQueue(qc).workspace);
  const queryKey = ["reviewSourceList", generation, materialIds];
  const sources = useQuery({
    queryKey,
    queryFn: () => api.reviewSourceList({ materialIds }),
    enabled: !busy,
    refetchOnMount: "always",
    retry: false,
  });
  const [changes, setChanges] = useState(new Map<string, boolean>());
  const files = (sources.isFetchedAfterMount && !sources.error ? sources.data ?? [] : []).map((row) => {
    const key = JSON.stringify([row.materialId, row.revision]);
    const existing = row.chapters.some((chapter) => chapter.origin !== "local");
    const usable = !!row.revision && row.pages.some((p) => p.state === "ready" || p.state === "partial");
    return { row, key, existing, usable, checked: usable && (changes.get(key) ?? !existing) };
  });
  const rows = files.filter((file) => file.checked).map((file) => file.row);
  const refreshing = busy || sources.isFetching;
  const showFiles = files.length > 1 || files[0]?.existing || files[0]?.usable === false;
  return (
    <div className="min-w-0 basis-full space-y-2">
      {sources.error ? (
        <p role="alert" className="text-destructive">{errorText(sources.error)}</p>
      ) : !files.length ? (
        <span role="status">{t("common.loading")}</span>
      ) : showFiles && (
        <fieldset disabled={refreshing} className="min-w-0 space-y-1">
          <legend className="mb-1 font-medium">
            {t("import.outlineSelection", { selected: rows.length, total: files.length })}
          </legend>
          <div className="max-h-32 space-y-1 overflow-y-auto">
            {files.map(({ row, key, existing, usable, checked }) => (
              <label key={key} className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={checked}
                  disabled={!usable}
                  onChange={(e) => setChanges(new Map(changes).set(key, e.target.checked))}
                />
                <span className="truncate" title={row.title}>{row.title}</span>
                {(!usable || existing) && (
                  <span className="shrink-0 text-muted-foreground">
                    {t(!usable ? "review.v1.notReady" : "import.outlineExisting")}
                  </span>
                )}
              </label>
            ))}
          </div>
        </fieldset>
      )}
      <OutlineConfirmation
        rows={rows}
        refreshing={refreshing}
        onConfirm={(request) => {
          if (refreshing || qc.isFetching({ queryKey }) || qc.getQueryData(queryKey) !== sources.data) return;
          onConfirm({ request, ids: rows.map((row) => row.materialId) });
        }}
        onClose={onClose}
      />
      {!rows.length && (
        <Button type="button" size="sm" variant="ghost" onClick={onClose}>{t("common.cancel")}</Button>
      )}
    </div>
  );
}
