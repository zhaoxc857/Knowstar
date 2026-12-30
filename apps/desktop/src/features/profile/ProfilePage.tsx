import { useCallback, useEffect, useState } from "react";
import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import { ChartNoAxesCombined, CalendarDays, Download, Plus, Settings } from "lucide-react";
import { useTranslation } from "react-i18next";
import { PageHeader } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Card, CardTitle } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import {
  getStudySettings, studySummary, type LocalProfile, type StudyFilter, type StudyRecord, type StudySettings,
} from "@/lib/profileIpc";
import { reportDay } from "./calendar";
import { courseLabel, dayInfo } from "./format";
import { EditProfileDialog } from "./EditProfileDialog";
import { ManualDialog } from "./ManualDialog";
import { useLocalProfile } from "./ProfileAvatar";
import { OutcomeCards, ProfileCard } from "./ProfileCards";
import { Alert } from "./ProfileDialog";
import { DayDrawer, RecordList } from "./RecordList";
import { StudyReport, useCourseOptions } from "./StudyReport";
import { StudyCalendar } from "./StudyCalendar";
import { ExportDialog, settingsKey, StudySettingsDialog } from "./StudySettingsDialog";

function LoadError({ retry }: { retry: () => void }) {
  const { t } = useTranslation();
  return <Alert>{t("profile.loadError")} <Button variant="outline" onClick={retry}>{t("common.retry")}</Button></Alert>;
}

export function ProfilePage() {
  const { t } = useTranslation();
  const profile = useLocalProfile();
  const settings = useQuery({ queryKey: settingsKey, queryFn: getStudySettings, retry: false, refetchOnMount: "always", refetchOnWindowFocus: true });
  const qc = useQueryClient();
  useEffect(() => {
    function refresh() { void qc.invalidateQueries({ queryKey: ["study"] }); }
    function reload() { void qc.invalidateQueries({ queryKey: settingsKey }); }
    window.addEventListener("knowstar-study-changed", refresh);
    window.addEventListener("knowstar-study-settings", reload);
    return () => {
      window.removeEventListener("knowstar-study-changed", refresh);
      window.removeEventListener("knowstar-study-settings", reload);
    };
  }, [qc]);
  if ((!profile.data && !profile.isPending) || (!settings.data && !settings.isPending)) {
    return <LoadError retry={() => { void profile.refetch(); void settings.refetch(); }} />;
  }
  if (!profile.data || !settings.data) return <p role="status">{t("common.loading")}</p>;
  return <StudyProfile key={profile.data.workspaceId + ":" + settings.data.generation}
    profile={profile.data} settings={settings.data} />;
}

type Dialog = "edit" | "manual" | "settings" | "export" | "day";

function StudyProfile({ profile, settings }: { profile: LocalProfile; settings: StudySettings }) {
  const { t } = useTranslation();
  const [calendarDate, setCalendarDate] = useState(() => reportDay(settings.timezone));
  useEffect(() => {
    function updateDay() { setCalendarDate(reportDay(settings.timezone)); }
    updateDay();
    const timer = window.setInterval(updateDay, 30_000);
    window.addEventListener("focus", updateDay);
    return () => { window.clearInterval(timer); window.removeEventListener("focus", updateDay); };
  }, [settings.timezone]);

  const currentYear = Number(calendarDate.slice(0, 4));
  const [chosenYear, setYear] = useState<number>();
  const year = chosenYear && chosenYear <= currentYear ? chosenYear : currentYear;
  const [courseId, setCourse] = useState<string | null>(null);
  const [activities, setActivities] = useState(false);
  const [showReport, setShowReport] = useState(false);
  const [date, setDate] = useState("");
  const [dialog, setDialog] = useState<Dialog>();
  const [entry, setEntry] = useState<StudyRecord>();
  const [returnToDay, setReturnToDay] = useState(false);
  const filter: StudyFilter = { from: year + "-01-01", to: year + "-12-31", courseId };
  const query = useQuery({
    queryKey: ["study", settings.generation, settings.timezone, calendarDate, "summary", filter],
    queryFn: () => studySummary(filter), gcTime: 0, retry: false, placeholderData: keepPreviousData,
    refetchOnWindowFocus: true,
  });
  const showDay = useCallback((day: string) => { setDate(day); setDialog("day"); }, []);
  const close = () => setDialog(undefined);
  const add = (record?: StudyRecord) => {
    setEntry(record);
    setReturnToDay(dialog === "day");
    setDialog("manual");
  };
  const summary = query.data;
  const { courseOptions, chooseCourse } = useCourseOptions(courseId, setCourse, summary?.courses);
  if (!summary && query.isError) return <LoadError retry={() => void query.refetch()} />;
  if (!summary) return <p role="status">{t("common.loading")}</p>;
  const selected = date.startsWith(year + "-") && date <= summary.today ? date
    : year === currentYear ? summary.today : year + "-12-31";
  const day = summary.days.find(d => d.day === selected);
  const scope = year + " · " + (courseId === null ? t("profile.all")
    : courseLabel(t, courseOptions.find(c => c.courseId === courseId)));
  const controls = { settings, scope, filter, close };
  if (showReport) return <StudyReport settings={settings} selected={selected} today={summary.today}
    courses={courseOptions} initialCourse={courseId} back={() => setShowReport(false)} />;

  return <div className="@container min-w-0 space-y-4" aria-busy={query.isPlaceholderData}>
    <PageHeader title={t("profile.title")} actions={<div className="flex flex-wrap items-center gap-2">
      <Button variant="outline" onClick={() => setShowReport(true)}>
        <ChartNoAxesCombined />{t("profileReports.title")}
      </Button>
      <Button variant="outline" size="icon" title={t("profile.settings")} aria-label={t("profile.settings")}
        onClick={() => setDialog("settings")}><Settings /></Button>
      <Button onClick={() => add()}><Plus />{t("profile.add")}</Button>
    </div>} />
    {query.isError && <LoadError retry={() => void query.refetch()} />}
    <div className={query.isPlaceholderData ? "invisible" : ""}>
      <ProfileCard profile={profile} summary={summary} edit={() => setDialog("edit")} scope={scope} />
    </div>
    <Card className="min-w-0 space-y-4 p-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="space-y-1">
          <CardTitle>{t("profile.activity")}</CardTitle>
          <button type="button" className="text-left text-xs text-muted-foreground hover:underline"
            onClick={() => setDialog("settings")}>
            {t(settings.enabled ? "profile.enabled" : "profile.paused")} · {summary.timezone}
            {settings.startedAt > 0 && " · " + t("profile.since", { day: reportDay(summary.timezone, settings.startedAt) })}
          </button>
        </div>
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <Select aria-label={t("profile.courseFilter")} className="max-w-full w-40 truncate" value={courseId ?? "*"}
            onChange={e => chooseCourse(e.target.value)}>
            <option value="*">{t("profile.all")}</option>
            <option value="">{t("profile.uncategorized")}</option>
            {courseOptions.map(c =>
              <option key={c.courseId} value={c.courseId!}>{courseLabel(t, c)}</option>)}
          </Select>
          <Select aria-label={t("profile.year")} className="w-24" value={year} onChange={e => {
            setYear(Number(e.target.value));
            setDate("");
          }}>
            {Array.from({ length: currentYear - 1899 }, (_, i) =>
              <option key={i} value={currentYear - i}>{currentYear - i}</option>)}
          </Select>
          <div className="ks-segments">
            <button type="button" aria-pressed={!activities} onClick={() => setActivities(false)}>{t("profile.duration")}</button>
            <button type="button" aria-pressed={activities} onClick={() => setActivities(true)}>{t("profile.activities")}</button>
          </div>
        </div>
      </div>
      {!settings.enabled && <p className="ks-hint">{t("profile.pausedHint")}</p>}
      {query.isPlaceholderData ? <p role="status">{t("common.loading")}</p> : <>
      <StudyCalendar year={year} today={summary.today} days={summary.days} selected={selected}
        activities={activities} open={showDay} />
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-foreground/4 p-3">
        <div className="min-w-0 space-y-1">
          <p className="text-sm font-semibold tabular-nums">{selected}</p>
          <p className="text-xs text-muted-foreground">{dayInfo(t, day)}</p>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="outline" onClick={() => showDay(selected)}><CalendarDays />{t("profile.details")}</Button>
          <Button size="sm" onClick={() => add()}><Plus />{t("profile.add")}</Button>
        </div>
      </div>
      </>}
    </Card>
    {!query.isPlaceholderData && <OutcomeCards summary={summary} courseId={courseId} />}
    <Card className="space-y-3 p-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="min-w-0 space-y-1">
          <CardTitle>{t("profile.timeline")}</CardTitle>
          <p className="text-xs text-muted-foreground">{t("profile.timelineDesc", { timezone: summary.timezone })}</p>
        </div>
        <Button size="sm" variant="outline" onClick={() => setDialog("export")}><Download />{t("profile.export")}</Button>
      </div>
      <RecordList key={JSON.stringify(filter)} filter={filter} settings={settings} open={showDay} />
    </Card>
    {dialog === "edit" && <EditProfileDialog profile={profile} generation={settings.generation} close={close} />}
    {dialog === "day" && <DayDrawer settings={settings} day={day} date={selected} courseId={courseId} edit={add} close={close} />}
    {dialog === "manual" && <ManualDialog settings={settings} day={selected} today={summary.today} courses={summary.courses}
      courseId={courseId} record={entry} close={() => setDialog(returnToDay ? "day" : undefined)}
      saved={input => {
        setYear(Number(input.day.slice(0, 4)));
        if (courseId !== null) setCourse(input.courseId ?? "");
        showDay(input.day);
      }} />}
    {dialog === "settings" && <StudySettingsDialog {...controls} />}
    {dialog === "export" && <ExportDialog {...controls} />}
  </div>;
}
