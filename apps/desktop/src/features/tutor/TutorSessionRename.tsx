import { useId, useState } from "react";
import { createPortal } from "react-dom";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Pencil } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type TutorSession, type TutorSessionDetail } from "@/lib/ipc";

export function TutorSessionRename({ session }: { session: TutorSession }) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const [value, setValue] = useState<string | null>(null);
  const labelId = useId();
  const rename = useMutation({
    mutationFn: (title: string) => api.tutorSessionRename(session.id, title),
    onSuccess: updated => {
      qc.setQueryData<TutorSessionDetail>(["tutorSession", updated.id], old =>
        old && { ...old, session: updated });
      qc.setQueriesData<TutorSession[]>({ queryKey: ["tutorSessions"] }, items =>
        items?.map(item => item.id === updated.id ? updated : item));
      void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
      setValue(null);
    },
  });
  const label = t("tutor.actions.rename");
  const close = () => { if (!rename.isPending) setValue(null); };
  return (
    <>
      <Button variant="ghost" size="icon" className="size-7 text-muted-foreground" type="button"
        title={label} aria-label={label} onClick={() => { rename.reset(); setValue(session.title); }}>
        <Pencil className="size-3.5" />
      </Button>
      {value !== null && createPortal(
        <div className="ks-glass-backdrop fixed inset-0 z-[60] grid place-items-center p-4"
          onClick={e => { if (e.target === e.currentTarget) close(); }}>
          <form role="dialog" aria-modal="true" aria-labelledby={labelId}
            className="ks-glass-dense w-full max-w-sm space-y-3 rounded-2xl border p-5"
            onKeyDown={e => {
              if (e.key === "Escape" && !e.nativeEvent.isComposing) {
                e.stopPropagation();
                close();
              }
            }}
            onSubmit={e => {
              e.preventDefault();
              if (value.trim() && !rename.isPending) rename.mutate(value.trim());
            }}>
            <h2 id={labelId} className="font-semibold">{label}</h2>
            <Input autoFocus aria-labelledby={labelId} maxLength={120} value={value} disabled={rename.isPending}
              onFocus={e => e.target.select()} onChange={e => setValue(e.target.value)} />
            {rename.error && <p role="alert" className="text-xs text-destructive">{errorText(rename.error)}</p>}
            <div className="flex justify-end gap-2">
              <Button type="button" variant="ghost" size="sm" disabled={rename.isPending} onClick={close}>
                {t("common.cancel")}
              </Button>
              <Button size="sm" type="submit" disabled={rename.isPending || !value.trim() || value.trim() === session.title}>
                {t("common.save")}
              </Button>
            </div>
          </form>
        </div>, document.body,
      )}
    </>
  );
}
