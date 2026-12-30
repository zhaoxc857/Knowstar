import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, type UseQueryResult } from "@tanstack/react-query";
import {
  ArrowLeft, ChevronLeft, ChevronRight, Download, FileText, Image, LockKeyhole,
} from "lucide-react";
import { PageHeader } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Card, CardTitle } from "@/components/ui/card";
import { Input, Label, Select } from "@/components/ui/form";
import {
  studyGrowth, studySummary, exportStudyReport,
  type StudyCourse, type StudyFilter, type StudySettings, type StudySummary,
} from "@/lib/profileIpc";
import { Alert } from "./ProfileDialog";
import { ExportDialog } from "./StudySettingsDialog";
import { duration, courseLabel, studyError } from "./format";
import { ReportGoals } from "./ReportGoals";
import { adjacentPeriod, FIRST_DAY, reportRange, type ReportMode, type ReportRange } from "./reportRange";

type RangeFilter = StudyFilter & ReportRange;
type ReportDataProps = { filter: RangeFilter; settings: StudySettings; scope: string };

function ExportActions({ filter, settings, scope }: ReportDataProps) {
  const { t, i18n } = useTranslation();
  const [records, setRecords] = useState(false);
  const save = useMutation({
    mutationFn: (format: "png" | "html") =>
      exportStudyReport(filter, format, i18n.language, settings.generation),
  });
  return <>
    <div className="flex flex-wrap items-center gap-2">
      <Button size="sm" disabled={save.isPending} onClick={() => save.mutate("html")}>
        <FileText />{t("profileReports.saveHtml")}
      </Button>
      <Button size="sm" variant="outline" disabled={save.isPending} onClick={() => save.mutate("png")}>
        <Image />{t("profileReports.savePng")}
      </Button>
      <Button size="sm" variant="outline" disabled={save.isPending} onClick={() => setRecords(true)}>
        <Download />{t("profile.export")}
      </Button>
      {save.data && <p className="text-sm" role="status">{t("profile.exported")}</p>}
    </div>
    {save.error && <Alert>{studyError(t, save.error)}</Alert>}
    {records && <ExportDialog settings={settings} scope={scope} filter={filter} close={() => setRecords(false)} />}
  </>;
}

function Summary({ summary }: { summary: StudySummary }) {
  const { t } = useTranslation();
  const days = summary.days;
  const unknown = !summary.effectiveMs && days.some(d => d.activityCount && d.coverage === "partial");
  const sum = (key: "autoMs" | "manualExclusiveMs") => days.reduce((value, d) => value + d[key], 0);
  const count = (coverage: string) => days.filter(day => day.coverage === coverage).length;
  return <>
    <div className="space-y-2 rounded-xl bg-primary/6 p-4">
      <p className="text-lg font-semibold">{!summary.effectiveMs && !summary.activityCount
        ? t("profileReports.empty")
        : t(unknown ? "profileReports.unknown" : "profileReports.story", {
          time: duration(t, summary.effectiveMs), days: summary.learningDays, events: summary.activityCount,
        })}</p>
      {summary.effectiveMs > 0 && <p className="text-sm">{t("profileReports.breakdown", {
        auto: duration(t, sum("autoMs")), manual: duration(t, sum("manualExclusiveMs")),
      })}</p>}
      <p className="text-xs text-muted-foreground">{t("profileReports.coverage", {
        known: count("known"), partial: count("partial"), missing: count("unrecorded"),
      })}</p>
    </div>
    <dl className="grid grid-cols-2 gap-2 @min-[690px]:grid-cols-5">
      {(["notes", "attempts", "reviews", "focuses", "artifacts"] as const).map(key =>
        <div key={key} className="space-y-1 rounded-xl bg-foreground/3 p-3">
          <dt className="text-xs text-muted-foreground">{t("profile." + key)}</dt>
          <dd className="text-lg font-semibold tabular-nums">{summary[key]}</dd>
        </div>)}
    </dl>
  </>;
}

function PeriodSummary({ query, ...props }: ReportDataProps & { query: UseQueryResult<StudySummary> }) {
  const { t } = useTranslation();
  const { settings, filter, scope } = props;
  return <Card className="space-y-4 p-5">
    <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
      <CardTitle>{t("profileReports.overview")}</CardTitle>
      <span className="text-sm text-muted-foreground [overflow-wrap:anywhere]">{scope} · {settings.timezone}</span>
    </div>
    {query.isError ? <Alert>{t("profile.loadError")}
      <Button variant="ghost" size="sm" onClick={() => void query.refetch()}>{t("common.retry")}</Button>
    </Alert> : query.data ? <>
      <Summary summary={query.data} />
      <ExportActions key={JSON.stringify(filter)} {...props} />
    </> : <p role="status">{t("common.loading")}</p>}
  </Card>;
}

function Growth({ filter, settings }: ReportDataProps) {
  const { t } = useTranslation();
  const [kp, setKp] = useState(false);
  const growth = useQuery({
    queryKey: ["study", settings.generation, settings.timezone, "growth", filter],
    queryFn: () => studyGrowth(filter), gcTime: 0, refetchOnWindowFocus: true,
  });
  const rows = growth.data?.filter(row => (row.kpId !== null) === kp);
  // Date-only strings parse at UTC midnight. This counts civil dates, not elapsed study time.
  const days = (Date.parse(filter.to) - Date.parse(filter.from)) / 86_400_000 + 1;
  return <Card className="min-w-0 space-y-3 p-5">
    <div className="flex flex-wrap items-center justify-between gap-2">
      <CardTitle>{t("profileReports.growth")}</CardTitle>
      <div className="ks-segments">
        <button type="button" aria-pressed={!kp} onClick={() => setKp(false)}>{t("profile.course")}</button>
        <button type="button" aria-pressed={kp} onClick={() => setKp(true)}>{t("profileReports.kp")}</button>
      </div>
    </div>
    <p className="text-sm">{t("profileReports.compare", { days })}</p>
    {growth.isError ? <Alert>{t("profile.loadError")}
      <Button variant="ghost" size="sm" onClick={() => void growth.refetch()}>{t("common.retry")}</Button>
    </Alert> : !rows ? <p role="status">{t("common.loading")}</p> : rows.length ?
      <ul className="max-h-96 divide-y divide-border overflow-y-auto pr-1">
        {rows.map(row => <li key={JSON.stringify([row.courseId, row.kpId])}
          className="grid items-center gap-3 py-3 @min-[740px]:grid-cols-[minmax(0,1fr)_3fr]">
          <div className="min-w-0 [overflow-wrap:anywhere]">
            <h4 title={row.kpTitle || row.courseTitle} className="line-clamp-2 text-sm font-semibold">
              {row.kpTitle || row.courseTitle || t("profile.uncategorized")}
            </h4>
            {kp && <p title={row.courseTitle} className="truncate text-xs text-muted-foreground">{row.courseTitle || t("profile.uncategorized")}</p>}
          </div>
          <dl className="grid grid-cols-2 gap-2 @min-[470px]:grid-cols-4">
            {[
              ["levels", row.mastery === null ? t("profile.unrated") : Math.round(row.mastery * 100) + "%"],
              ["evidence", row.previousEvidence + " → " + row.evidence],
              ["mistakes", row.previousMistakes + " → " + row.mistakes],
              ["reviews", row.previousReviews + " → " + row.reviews],
            ].map(([key, value]) => <div key={key}>
              <dt className="text-xs text-muted-foreground">{t("profileReports." + key)}</dt>
              <dd className="text-sm font-medium tabular-nums">{value}</dd>
            </div>)}
          </dl>
        </li>)}
      </ul> : <p className="ks-hint">{t("profileReports.growthEmpty")}</p>}
    <p className="text-xs leading-relaxed text-muted-foreground">{t("profileReports.hint")} {kp && t("profileReports.limit")}</p>
  </Card>;
}

// The catalog only includes deleted courses with records in the requested
// period. Keep the selected option for display only, never for statistics.
export function useCourseOptions(
  id: string | null, setId: (id: string | null) => void, annual: StudyCourse[] = [], period: StudyCourse[] = [],
) {
  const choices = new Map<string, StudyCourse>();
  for (const row of [...annual, ...period]) {
    if (row.courseId) choices.set(row.courseId, row);
  }
  const current = id ? choices.get(id) : undefined;
  const [lastSelected, setLastSelected] = useState(current);
  useEffect(() => {
    if (current || !id) setLastSelected(current);
  }, [current, id]);
  if (id && !current && lastSelected?.courseId === id) {
    choices.set(id, { ...lastSelected, deleted: true });
  }
  function chooseCourse(value: string) {
    // A new query can drop the old period immediately after selection.
    setLastSelected(choices.get(value));
    setId(value === "*" ? null : value);
  }
  return { courseOptions: Array.from(choices.values()), chooseCourse };
}

export function StudyReport({ settings, selected, today, courses, initialCourse, back }: {
  settings: StudySettings; selected: string; today: string; courses: StudyCourse[];
  initialCourse: string | null; back: () => void;
}) {
  const { t } = useTranslation();
  const [mode, setMode] = useState<ReportMode>("week");
  const [date, setDate] = useState(selected);
  const [course, setCourse] = useState(initialCourse);
  const [custom, setCustom] = useState({ from: selected, to: selected });
  const range = reportRange(mode, date, today, custom);
  const filter = range && { ...range, courseId: course };
  const previous = mode !== "custom" && range ? adjacentPeriod(mode, date, -1) : "";
  const next = mode !== "custom" && range ? adjacentPeriod(mode, date, 1) : "";
  const summary = useQuery({
    queryKey: ["study", settings.generation, settings.timezone, "report", filter],
    queryFn: () => studySummary(filter!), enabled: !!filter, gcTime: 0, refetchOnWindowFocus: true,
  });
  const { courseOptions, chooseCourse } = useCourseOptions(course, setCourse, courses, summary.data?.courses);
  const courseName = course === null ? t("profile.all") : courseLabel(t, courseOptions.find(c => c.courseId === course));
  const scope = range ? range.from + " – " + range.to + " · " + courseName : "";
  return <div className="@container min-w-0 space-y-4">
    <PageHeader title={t("profileReports.title")}
      leading={<Button size="icon" variant="outline" aria-label={t("profileReports.back")} title={t("profileReports.back")}
        onClick={back}><ArrowLeft /></Button>}
      actions={<span className="flex items-center gap-1.5 text-xs text-muted-foreground">
        <LockKeyhole className="size-3.5" />{t("profileReports.privacy")}
      </span>} />
    <Card className="space-y-3 p-5 dark:[color-scheme:dark]">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="ks-segments">
          {(["week", "month", "year", "custom"] as const).map(key =>
            <button type="button" key={key} aria-pressed={mode === key} onClick={() => {
              if (key === "custom" && range) setCustom(range);
              if (mode === "custom" && range) setDate(range.to);
              if (mode !== "custom" && !range) setDate(selected);
              setMode(key);
            }}>{t("profileReports." + key)}</button>)}
        </div>
        <Select aria-label={t("profile.courseFilter")} className="w-52 max-w-full truncate" value={course ?? "*"}
          onChange={e => chooseCourse(e.target.value)}>
          <option value="*">{t("profile.all")}</option>
          <option value="">{t("profile.uncategorized")}</option>
          {courseOptions.map(c =>
            <option key={c.courseId} value={c.courseId!}>{courseLabel(t, c)}</option>)}
        </Select>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {mode === "custom" ? (["from", "to"] as const).map(key =>
          <Label key={key} className="flex flex-wrap items-center gap-2">
            {t(key === "from" ? "profileReports.start" : "profileReports.end")}
            <Input type="date" min={FIRST_DAY} max={today} className="w-44 max-w-full"
              value={custom[key]} onChange={e => setCustom({ ...custom, [key]: e.target.value })} />
          </Label>) : <>
          <Button variant="outline" size="icon" aria-label={t("profileReports.prev")} title={t("profileReports.prev")}
            disabled={!previous || previous < FIRST_DAY} onClick={() => setDate(previous)}><ChevronLeft /></Button>
          <Input type="date" aria-label={t("profileReports.anchor")} min={FIRST_DAY} max={today} value={date}
            onChange={e => setDate(e.target.value)} className="w-44 max-w-full" />
          <Button variant="outline" size="icon" aria-label={t("profileReports.next")} title={t("profileReports.next")}
            disabled={!next || next > today} onClick={() => setDate(next)}><ChevronRight /></Button>
          <Button size="sm" variant="ghost" onClick={() => setDate(today)}>{t("profileReports.current")}</Button>
        </>}
      </div>
      {!filter && <Alert>{t("profileReports.rangeError")}</Alert>}
    </Card>
    {filter && <PeriodSummary query={summary} filter={filter} settings={settings} scope={scope} />}
    <ReportGoals filter={filter} generation={settings.generation} />
    {filter && <Growth filter={filter} settings={settings} scope={scope} />}
  </div>;
}
