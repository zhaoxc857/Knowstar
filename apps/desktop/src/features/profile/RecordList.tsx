import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import {
  BookOpen, CalendarCheck, CircleCheck, Clock, ExternalLink, MessageSquare, NotebookPen, Plus, RotateCcw, Timer,
} from "lucide-react";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { ConfirmModal } from "@/components/ConfirmModal";
import {
  deleteStudyRecord, studyRecords, type StudyDay, type StudyFilter, type StudyRecord, type StudySettings,
} from "@/lib/profileIpc";
import { Alert, ProfileDialog } from "./ProfileDialog";
import { clock, dayInfo, duration, studyError } from "./format";
import { reportDay } from "./calendar";

const kinds = {
  read: BookOpen, note: NotebookPen, tutor: MessageSquare, practice: CircleCheck,
  review: RotateCcw, focus: Timer, task: CalendarCheck, other: Clock,
};
const sources: Record<string, string> = {
  user_reported: "manual", auto: "autoMarker", human_activity: "human", historical_import: "imported", confirmed_focus: "confirmedFocus",
};

export function entityLink(r: StudyRecord) {
  if (!r.available) return null;
  const id = encodeURIComponent(r.entityId ?? "");
  const material = encodeURIComponent(r.materialId ?? "");
  const scope = r.courseId ? "/courses/" + encodeURIComponent(r.courseId) + "?"
    : material ? "/files?materialId=" + material + "&" : null;
  switch (r.entityType) {
    case "plan": return id && "/plans/" + id + "?tab=schedule";
    case "note": return material && "/notes?material=" + material;
    case "question": return scope && id && scope + "tab=practice&questionId=" + id;
    case "flashcard": return scope && id && scope + "tab=review&flashcardId=" + id;
    case "tutor_session": return id && "/playground?sessionId=" + id;
    case "material": return (material || id) && "/reader/" + (material || id);
    default: return material && "/reader/" + material;
  }
}

function span(r: StudyRecord, zone: string, includeDate: boolean) {
  const first = reportDay(zone, r.startMs);
  const last = reportDay(zone, r.endMs);
  const start = (includeDate || first !== last ? first + " " : "") + clock(zone, r.startMs, true);
  if (r.recordType !== "segment") return start;
  return start + "–" + (last !== first ? last + " " : "") + clock(zone, r.endMs, true);
}

type RowProps = { filter: StudyFilter; settings: StudySettings; };
type Actions = { open?: (day: string) => void; edit?: (r: StudyRecord) => void; remove?: (r: StudyRecord) => void };

export function RecordList({ filter, settings, open, edit, remove }: RowProps & Actions) {
  const { t } = useTranslation();
  const [page, setPage] = useState(0);
  const limit = open ? 8 : 20;
  const zone = settings.timezone;
  const query = useQuery({
    queryKey: ["study", settings.generation, zone, "records", filter, page, limit],
    queryFn: () => studyRecords(filter, page * limit, limit + 1),
    gcTime: 0, retry: false, refetchOnWindowFocus: true,
  });
  if (query.isError) return <Alert>{t("profile.loadError")}
    <Button size="sm" variant="ghost" onClick={() => void query.refetch()}>{t("common.retry")}</Button>
  </Alert>;
  if (!query.data) return <p role="status">{t("common.loading")}</p>;
  return <>
    {!query.data.length && <p className="py-4 text-center text-sm text-muted-foreground">
      {t(open ? "profile.empty" : "profile.noRecords")}
    </p>}
    <ul className="divide-y divide-border">
      {query.data.slice(0, limit).map(r => {
        const kind = Object.hasOwn(kinds, r.kind) ? r.kind as keyof typeof kinds : "other";
        const Icon = kinds[kind];
        const source = sources[r.source] ?? "unknown";
        const link = entityLink(r);
        const date = reportDay(zone, r.startMs);
        const heading = <>
          <span className="grid size-9 shrink-0 place-items-center rounded-xl bg-primary/8 text-primary-text"><Icon className="size-4" /></span>
          <span className="min-w-0 flex-1 basis-36 text-left">
            <span className="flex min-w-0 gap-1 text-sm font-medium">
              <span className="truncate" title={r.courseTitle ?? undefined}>{r.courseTitle || t("profile.uncategorized")}</span>
              <span className="shrink-0">· {t("profile." + kind)}</span>
            </span>
            <span className="text-xs text-muted-foreground tabular-nums">{span(r, zone, !!open)}</span>
          </span>
          <Badge className={source === "manual" ? "border-primary/20 bg-primary/10 text-primary-text" : ""}>{t("profile." + source)}</Badge>
          {r.recordType === "segment" && <span className="text-xs tabular-nums">
            {!open && <span className="mr-2 text-muted-foreground">{t("profile.original")} {duration(t, r.endMs - r.startMs)}</span>}
            {t("profile.effective")} {duration(t, r.effectiveMs)}
          </span>}
        </>;
        return <li key={r.recordType + r.id}>
          {open ? <button type="button" onClick={() => open(filter.from && date < filter.from ? filter.from : date)}
            className="flex w-full flex-wrap items-center gap-3 rounded-lg px-1 py-3 hover:bg-accent/50 focus-visible:outline-ring">
            {heading}
          </button> : <article className="space-y-2 py-4">
            <div className="flex flex-wrap items-center gap-x-3 gap-y-2">{heading}</div>
            {r.note && <p className="whitespace-pre-wrap">{r.note}</p>}
            <div className="flex flex-wrap items-center gap-2">
              {link ? <Link className={buttonVariants({ variant: "subtle", size: "sm" })} to={link}>
                <ExternalLink />{t("profile.openSource")}
              </Link> : (r.materialId || r.entityId) && <span className="text-xs text-muted-foreground">{t("profile.removed")}</span>}
              <div className="ml-auto flex gap-1">
                {source === "manual" && <Button variant="outline" size="sm" onClick={() => edit?.(r)}>{t("common.edit")}</Button>}
                <Button size="sm" variant="destructiveGhost" onClick={() => remove?.(r)}>{t("common.delete")}</Button>
              </div>
            </div>
          </article>}
        </li>;
      })}
    </ul>
    {(page > 0 || query.data.length > limit) && <div className="flex flex-wrap items-center justify-end gap-2">
      <Button size="sm" variant="outline" disabled={!page} onClick={() => setPage(page - 1)}>{t("profile.previous")}</Button>
      <span className="text-xs">{t("profile.page", { n: page + 1 })}</span>
      <Button size="sm" variant="outline" disabled={query.data.length <= limit} onClick={() => setPage(page + 1)}>{t("profile.next")}</Button>
    </div>}
  </>;
}

export function DayDrawer({ settings, day, date, courseId, edit, close }: {
  settings: StudySettings; day?: StudyDay; date: string; courseId: string | null;
  edit: (record?: StudyRecord) => void; close: () => void;
}) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const [target, setTarget] = useState<StudyRecord>();
  const remove = useMutation({
    mutationFn: (r: StudyRecord) => deleteStudyRecord({
      recordType: r.recordType, id: r.id, expectedRevision: r.revision,
    }, settings.generation),
    onSettled: () => {
      setTarget(undefined);
      void qc.invalidateQueries({ queryKey: ["study"] });
    },
  });
  return <ProfileDialog title={t("profile.dayTitle", { day: date })} close={close} drawer confirming={!!target}
    footer={<Button onClick={() => edit()}><Plus />{t("profile.add")}</Button>}>
    <div className="space-y-2 rounded-xl bg-primary/6 p-3">
      <p className="font-semibold">{dayInfo(t, day)}</p>
      {day && day.effectiveMs > 0 && <dl className="flex flex-wrap gap-4">
        {(["auto", "additional", "manualRaw"] as const).map((key, i) => <div key={key}>
          <dt className="text-xs text-muted-foreground">{t("profile." + key)}</dt>
          <dd>{duration(t, [day.autoMs, day.manualExclusiveMs, day.manualRawMs][i])}</dd>
        </div>)}
      </dl>}
      <p className="text-xs text-muted-foreground">{t("profile.timelineDesc", { timezone: settings.timezone })}</p>
    </div>
    {remove.error && <Alert>{studyError(t, remove.error)}</Alert>}
    <RecordList filter={{ from: date, to: date, courseId }} settings={settings} edit={edit} remove={setTarget} />
    <ConfirmModal isOpen={!!target} isPending={remove.isPending} title={t("profile.remove")}
      description={t("profile.removeDesc", { record: target && span(target, settings.timezone, true) })}
      onCancel={() => setTarget(undefined)} onConfirm={() => target && remove.mutate(target)} />
  </ProfileDialog>;
}
