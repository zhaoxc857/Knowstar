import { useEffect, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Check } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import {
  previewStudyManual, saveStudyManual,
  type ManualInput, type StudyCourse, type StudyRecord, type StudySettings,
} from "@/lib/profileIpc";
import { Alert, ProfileDialog } from "./ProfileDialog";
import { clock, courseLabel, duration, studyError } from "./format";
import { reportDay } from "./calendar";

const methods = ["read", "note", "tutor", "practice", "review", "focus", "other"];
const validTime = /^(?:[01]\d|2[0-3]):[0-5]\d$/;

export function ManualDialog({ day, today, settings, courses, courseId, record, close, saved }: {
  day: string; today: string; settings: StudySettings; courses: StudyCourse[]; courseId: string | null;
  record?: StudyRecord; close: () => void; saved: (entry: ManualInput) => void;
}) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const [input, setInput] = useState<ManualInput>(() => {
    const zone = settings.timezone;
    const date = record ? reportDay(zone, record.startMs) : day;
    const end = day === today ? clock(zone, Date.now()) : "21:00";
    const start = end < "01:00" ? "00:00" : String(Number(end.slice(0, 2)) - 1).padStart(2, "0") + end.slice(2);
    return {
      day: date,
      start: record ? clock(zone, record.startMs) : start,
      end: record ? reportDay(zone, record.endMs) === date ? clock(zone, record.endMs) : "24:00" : end,
      courseId: record ? record.courseId : courses.find(c => c.courseId === courseId && !c.deleted)?.courseId ?? null,
      kind: record?.kind ?? "read", note: record?.note ?? null, timezone: zone, id: record?.id ?? null,
      expectedRevision: record?.revision ?? null, clientRequestId: crypto.randomUUID(),
    };
  });
  const valid = input.day >= "1900-01-01" && input.day <= today && validTime.test(input.start)
    && (validTime.test(input.end) || input.end === "24:00") && input.end > input.start
    && [...(input.note ?? "")].length <= 200;
  // Preview the interval after typing settles. Never cache notes or reuse the
  // result for a different interval. Saving always revalidates on the backend.
  const [previewId, setPreviewId] = useState("");
  useEffect(() => {
    const timer = window.setTimeout(() => setPreviewId(input.clientRequestId), 150);
    return () => clearTimeout(timer);
  }, [input.clientRequestId]);
  const preview = useQuery({
    queryKey: ["study", settings.generation, "preview", input.clientRequestId],
    queryFn: () => previewStudyManual({ ...input, note: null }),
    enabled: valid && previewId === input.clientRequestId, retry: false, gcTime: 0,
  });
  const save = useMutation({
    mutationFn: () => saveStudyManual(input, settings.generation),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["study"] });
      saved(input);
    },
    onError: () => { void preview.refetch(); },
    gcTime: 0,
  });
  function update(patch: Partial<ManualInput>) {
    setInput({ ...input, ...patch, clientRequestId: crypto.randomUUID() });
    save.reset();
  }
  const result = preview.data;
  const error = save.error ?? preview.error;
  const conflict = !!result?.conflicts.length;
  return <ProfileDialog title={t(record ? "profile.editManual" : "profile.add")} close={close}
    pending={save.isPending} footer={<>
      <Button variant="ghost" onClick={close} disabled={save.isPending}>{t("common.cancel")}</Button>
      <Button disabled={!valid || !result || conflict || preview.isFetching || preview.isError || save.isPending}
        onClick={() => save.mutate()}><Check />{t("profile.saveManual")}</Button>
    </>}>
    <fieldset className="grid min-w-0 gap-3 dark:[color-scheme:dark]" disabled={save.isPending}>
      <Label className="grid gap-1.5">{t("profile.date")}
        <Input type="date" min="1900-01-01" max={today} value={input.day} onChange={e => update({ day: e.target.value })} />
      </Label>
      <Label className="grid gap-1.5">{t("profile.course")}
        <Select value={input.courseId ?? ""} onChange={e => update({ courseId: e.target.value || null })}>
          <option value="">{t("profile.uncategorized")}</option>
          {courses.filter(c => c.courseId && (!c.deleted || c.courseId === input.courseId)).map(c =>
            <option key={c.courseId} disabled={c.deleted} value={c.courseId!}>{courseLabel(t, c)}</option>)}
        </Select>
      </Label>
      <div className="grid grid-cols-2 gap-3">
        <Label className="grid gap-1.5">{t("profile.start")}
          <Input type="time" value={input.start} onChange={e => update({ start: e.target.value })} />
        </Label>
        <Label className="grid gap-1.5">{t("profile.end")}
          <Input placeholder="HH:mm" maxLength={5} value={input.end} onChange={e => update({ end: e.target.value })} />
        </Label>
      </div>
      <p className="text-xs text-muted-foreground">{t("profile.manualHint", { timezone: input.timezone })}</p>
      <Label className="grid gap-1.5">{t("profile.method")}
        <Select value={input.kind} onChange={e => update({ kind: e.target.value })}>
          {methods.map(m => <option key={m} value={m}>{t("profile." + m)}</option>)}
        </Select>
      </Label>
      <Label className="grid gap-1.5">{t("profile.memo")}
        <Textarea rows={2} value={input.note ?? ""} onChange={e => update({ note: e.target.value || null })} />
      </Label>
    </fieldset>
    <div aria-live="polite" className="space-y-1 rounded-xl bg-primary/5 p-3">
      {!valid ? <Alert>{t("profile.manualInvalid")}</Alert>
        : conflict ? <Alert>{t("profile.study_conflict")}{result?.conflicts.map((c, i) =>
          <span key={i} className="block">{c.courseTitle || t("profile.uncategorized")} · {clock(input.timezone, c.startMs)}–{clock(input.timezone, c.endMs)}</span>)}</Alert>
        : error ? <Alert>{studyError(t, error)}</Alert>
        : result ? <>
          <p className="font-medium">{t("profile.preview", { raw: duration(t, result.rawMs), added: duration(t, result.addedMs) })}</p>
          {result.addedMs < result.rawMs && <p>{result.addedMs === 0 ? t("profile.duplicate")
            : t("profile.overlap", { time: duration(t, result.rawMs - result.addedMs) })}</p>}
        </> : <p>{t("profile.checking")}</p>}
      <p className="text-xs text-muted-foreground">{t("profile.manualRule")}</p>
    </div>
  </ProfileDialog>;
}
