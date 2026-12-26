import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Check, Pencil, X } from "lucide-react";
import { useId, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Badge, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Material } from "@/lib/ipc";
import { invalidateQueryKeys } from "@/lib/learningCacheSync";

export function MaterialTitle({ material, number }: { material: Material; number?: number }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const hintId = useId();
  const [draft, setDraft] = useState<string | null>(null);
  const rename = useMutation({
    mutationFn: (title: string) => api.materialRename(material.id, title),
    onSuccess: async () => {
      await invalidateQueryKeys(qc, [
        ["materials"], ["material", material.id], ["courses"], ["plans"], ["homeDashboardSummary"],
      ]);
      setDraft(null);
    },
  });

  if (draft === null) {
    return (
      <div className="flex min-w-0 items-center gap-1.5">
        <CardTitle title={material.title} className="line-clamp-2 min-w-0 text-base [overflow-wrap:anywhere]">
          {material.title}
        </CardTitle>
        {number && <Badge className="shrink-0 tabular-nums">#{number}</Badge>}
        <Button
          type="button" variant="ghost" size="icon" className="size-7 shrink-0 text-muted-foreground"
          aria-label={t("courses.renameMaterial")} title={t("courses.renameMaterial")}
          onClick={() => { rename.reset(); setDraft(material.title); }}
        >
          <Pencil className="size-3.5" />
        </Button>
      </div>
    );
  }

  const name = draft.trim();
  const valid = !!name && Array.from(name).length <= 200 && !/[\p{Cc}\u2028\u2029]/u.test(name);
  const canSave = valid && name !== material.title && !rename.isPending;
  return (
    <form
      className="space-y-1"
      onSubmit={(e) => { e.preventDefault(); if (canSave) rename.mutate(name); }}
      onKeyDown={(e) => {
        if (e.key === "Escape" && !e.nativeEvent.isComposing && !rename.isPending) setDraft(null);
      }}
    >
      <div className="flex items-center gap-1">
        <Input
          autoFocus onFocus={(e) => e.currentTarget.select()}
          aria-label={t("courses.materialName")} aria-describedby={hintId} aria-invalid={!valid}
          className="min-w-0" value={draft} disabled={rename.isPending}
          onChange={(e) => { setDraft(e.target.value); if (rename.isError) rename.reset(); }}
        />
        <Button type="submit" size="icon" disabled={!canSave} aria-label={t("common.save")} title={t("common.save")}>
          <Check />
        </Button>
        <Button
          type="button" size="icon" variant="ghost" disabled={rename.isPending}
          aria-label={t("common.cancel")} title={t("common.cancel")} onClick={() => setDraft(null)}
        >
          <X />
        </Button>
      </div>
      <p id={hintId} className={valid ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>
        {valid ? t("courses.renameHint") : t("courses.invalidMaterialName")}
      </p>
      {rename.isError && <p role="alert" className="text-xs text-destructive">{errorText(rename.error)}</p>}
    </form>
  );
}
