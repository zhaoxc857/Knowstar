import { useTranslation } from "react-i18next";
import {
  CalendarCheck, ChartColumn, CheckCheck, Clock, Flame, LockKeyhole, NotebookPen, Pencil,
  RotateCcw, Sparkles, Timer,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardTitle } from "@/components/ui/card";
import type { LocalProfile, StudySummary } from "@/lib/profileIpc";
import { ProfileAvatar } from "./ProfileAvatar";
import { courseLabel, duration } from "./format";

export function ProfileCard({ profile, summary, scope, edit }: {
  profile: LocalProfile; summary: StudySummary; scope: string; edit: () => void;
}) {
  const { t } = useTranslation();
  const metrics = [
    { icon: Clock, title: "total", value: duration(t, summary.effectiveMs), hint: scope },
    { icon: CalendarCheck, title: "days", value: t("profile.nDays", { n: summary.learningDays }), hint: t("profile.daysRule") },
    { icon: Flame, title: "streak", value: t("profile.nDays", { n: summary.streak }), hint: t("profile.asOf", { day: summary.streakEnd }) },
    { icon: ChartColumn, title: "events", value: summary.activityCount, hint: t("profile.eventRule") },
  ];
  return <Card className="space-y-5 p-5">
    <div className="flex flex-wrap items-center gap-4">
      <ProfileAvatar avatar={profile.avatar} />
      <div className="min-w-0 flex-1 basis-44 space-y-1.5">
        <h2 className="text-xl font-semibold tracking-tight [overflow-wrap:anywhere]">{profile.nickname}</h2>
        <p className="ks-hint">{profile.signature || t("profile.signatureEmpty")}</p>
        <div className="flex items-center gap-1 text-xs text-muted-foreground">
          <LockKeyhole className="size-3.5" />{t("profile.local")}
        </div>
      </div>
      <Button size="sm" variant="outline" onClick={edit}><Pencil />{t("profile.edit")}</Button>
    </div>
    <dl className="grid grid-cols-1 gap-3 border-t border-border pt-4 @min-[350px]:grid-cols-2 @min-[740px]:grid-cols-4">
      {metrics.map(({ icon: Icon, title, value, hint }) =>
        <div key={title} className="min-w-0 space-y-1.5 rounded-xl bg-foreground/3 p-3">
          <dt className="flex items-center gap-2 text-sm text-muted-foreground">
            <Icon className="size-4 shrink-0 text-primary-text" />{t("profile." + title)}
          </dt>
          <dd className="text-xl font-semibold tracking-tight tabular-nums @min-[850px]:text-2xl">{value}</dd>
          <dd className="line-clamp-2 text-xs text-muted-foreground [overflow-wrap:anywhere]" title={hint}>{hint}</dd>
        </div>)}
    </dl>
  </Card>;
}

export function OutcomeCards({ summary, courseId }: { summary: StudySummary; courseId: string | null }) {
  const { t } = useTranslation();
  const rows = summary.courses.filter(c =>
    (courseId === null || (c.courseId ?? "") === courseId)
      && (c.effectiveMs > 0 || c.activityCount > 0 || !!c.courseId || c.mastery !== null))
    .sort((a, b) => b.effectiveMs - a.effectiveMs || b.activityCount - a.activityCount);
  const results = [
    ["notes", NotebookPen], ["attempts", CheckCheck], ["reviews", RotateCcw],
    ["focuses", Timer], ["artifacts", Sparkles],
  ] as const;
  return <div className="grid gap-4 @min-[760px]:grid-cols-[1.2fr_1fr]">
    <Card className="min-w-0 space-y-3 p-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <CardTitle>{t("profile.courses")}</CardTitle><Badge>{t("profile.byTime")}</Badge>
      </div>
      {!rows.length && <p className="ks-hint">{t("profile.noActivity")}</p>}
      <ul className="max-h-72 space-y-4 overflow-y-auto pr-1">
        {rows.map(c => <li key={c.courseId ?? ""} className="space-y-2">
          <div className="flex items-center justify-between gap-2 text-sm">
            <span className="truncate font-medium" title={courseLabel(t, c)}>{courseLabel(t, c)}</span>
            <span className="shrink-0 tabular-nums">{duration(t, c.effectiveMs)}</span>
          </div>
          <div title={t("profile.timeShare")} className="h-1.5 overflow-hidden rounded-full bg-foreground/8">
            <div className="h-full rounded-full bg-primary" style={{ width: 100 * c.effectiveMs / (summary.effectiveMs || 1) + "%" }} />
          </div>
          {!c.deleted && (c.courseId || c.mastery !== null) && <div className="flex flex-wrap gap-x-4 gap-y-0.5 text-xs text-muted-foreground">
            {c.courseId && <span>{t("profile.progress")} {c.totalTasks ? c.completedTasks + "/" + c.totalTasks : t("common.none")}</span>}
            <span>{t("profile.mastery")} {c.mastery === null ? t("profile.unrated") : Math.round(c.mastery * 100) + "%"}</span>
          </div>}
        </li>)}
      </ul>
    </Card>
    <Card className="min-w-0 space-y-3 p-5">
      <CardTitle>{t("profile.outcomes")}</CardTitle>
      <p className="text-xs text-muted-foreground">{t("profile.resultsHint")}</p>
      <dl className="grid gap-2 @min-[390px]:grid-cols-2">
        {results.map(([key, Icon]) => <div key={key} className="flex items-center gap-3 rounded-xl bg-foreground/3 p-3 last:col-span-full last:border-t last:border-border">
          <Icon className="size-4 shrink-0 text-primary-text" />
          <div><dt className="text-xs text-muted-foreground">{t("profile." + key)}</dt>
            <dd className="text-lg font-semibold tabular-nums">{summary[key]}</dd></div>
        </div>)}
      </dl>
    </Card>
  </div>;
}
