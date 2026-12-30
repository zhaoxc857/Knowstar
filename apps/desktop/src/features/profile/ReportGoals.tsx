import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Award, Target } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardTitle } from "@/components/ui/card";
import { Input, Label } from "@/components/ui/form";
import {
  getStudyGoals, saveStudyGoals, studyGoalProgress, type GoalSettings, type StudyFilter,
} from "@/lib/profileIpc";
import { duration, studyError } from "./format";
import { Alert, ProfileDialog } from "./ProfileDialog";

const goalsKey = (generation: number) => ["study", generation, "goals"];

function GoalEditor({ generation, settings, close }: {
  generation: number; settings: GoalSettings; close: () => void;
}) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const [enabled, setEnabled] = useState(settings.enabled);
  const [achievements, setAchievements] = useState(settings.achievements);
  const [minutes, setMinutes] = useState(String(settings.weeklyMinutes));
  const [days, setDays] = useState(String(settings.weeklyDays));
  const weeklyMinutes = Number(minutes);
  const weeklyDays = Number(days);
  const valid = Number.isInteger(weeklyMinutes) && weeklyMinutes >= 5 && weeklyMinutes <= 10_080
    && Number.isInteger(weeklyDays) && weeklyDays >= 1 && weeklyDays <= 7;
  const save = useMutation({
    mutationFn: () => saveStudyGoals({
      enabled, achievements,
      weeklyMinutes: enabled ? weeklyMinutes : settings.weeklyMinutes,
      weeklyDays: enabled ? weeklyDays : settings.weeklyDays,
    }, generation),
    onSuccess: saved => {
      qc.setQueryData(goalsKey(generation), saved);
      void qc.invalidateQueries({ queryKey: ["study", generation, "progress"] });
      close();
    },
  });
  return <ProfileDialog title={t("profileReports.goals")} close={close} pending={save.isPending} footer={<>
    <Button variant="ghost" disabled={save.isPending} onClick={close}>{t("common.cancel")}</Button>
    <Button disabled={save.isPending || (enabled && !valid)} onClick={() => save.mutate()}>{t("common.save")}</Button>
  </>}>
    <p className="ks-hint">{t("profileReports.goalsHint")}</p>
    <fieldset disabled={save.isPending} className="space-y-4">
      <Label className="flex items-center gap-2">
        <input type="checkbox" className="accent-primary" checked={enabled} onChange={e => setEnabled(e.target.checked)} />
        {t("profileReports.enableGoal")}
      </Label>
      {enabled && <>
        <div className="grid grid-cols-2 gap-3">
          <Label className="grid gap-1.5">{t("profileReports.minutes")}
            <Input type="number" min={5} max={10080} value={minutes} onChange={e => setMinutes(e.target.value)} />
          </Label>
          <Label className="grid gap-1.5">{t("profileReports.days")}
            <Input type="number" min={1} max={7} value={days} onChange={e => setDays(e.target.value)} />
          </Label>
        </div>
        <p className={valid ? "ks-hint" : "text-destructive"}>{t("profileReports.minuteLimits")}</p>
      </>}
      <Label className="flex items-center gap-2 border-t border-border pt-4">
        <input type="checkbox" className="accent-primary" checked={achievements}
          onChange={e => setAchievements(e.target.checked)} />
        {t("profileReports.enableBadge")}
      </Label>
      <p className="ks-hint">{t("profileReports.rulesText")}</p>
    </fieldset>
    {save.error && <Alert>{studyError(t, save.error)}</Alert>}
  </ProfileDialog>;
}

export function ReportGoals({ generation, filter }: { generation: number; filter: StudyFilter | null }) {
  const { t } = useTranslation();
  const [editing, setEditing] = useState(false);
  const goals = useQuery({
    queryKey: goalsKey(generation), queryFn: getStudyGoals, gcTime: 0, refetchOnWindowFocus: true,
  });
  const settings = goals.data;
  const progress = useQuery({
    queryKey: ["study", generation, "progress", filter, settings],
    queryFn: () => studyGoalProgress(filter!),
    enabled: !!filter && !!(settings?.enabled || settings?.achievements),
    gcTime: 0, refetchOnWindowFocus: true,
  });
  const result = progress.data;
  if (goals.isError) return <Alert>{t("profile.loadError")}
    <Button size="sm" variant="ghost" onClick={() => void goals.refetch()}>{t("common.retry")}</Button>
  </Alert>;
  if (!settings) return null;
  const active = !!filter && (settings.enabled || settings.achievements);
  const control = <Button size="sm" variant="outline" onClick={() => setEditing(true)}>
    <Target />{t("profileReports.goals")}
  </Button>;
  return <>
    {active ? <Card className="space-y-3 p-5">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <CardTitle>{t(settings.enabled ? "profileReports.weekly" : "profileReports.badges")}</CardTitle>
        {control}
      </div>
      {progress.isError ? <Alert>{t("profile.loadError")}
        <Button variant="ghost" size="sm" onClick={() => void progress.refetch()}>{t("common.retry")}</Button>
      </Alert> : result ? <>
        {settings.enabled && <>
          <p className="text-xs text-muted-foreground">{t("profileReports.asOf", {
            start: result.weekStart, end: result.weekEnd, through: filter.to,
          })}</p>
          <div className="grid gap-4 @min-[550px]:grid-cols-2">
            {[
              [t("profile.duration"), duration(t, result.effectiveMs), duration(t, settings.weeklyMinutes * 60_000),
                result.effectiveMs / (settings.weeklyMinutes * 60_000)],
              [t("profile.days"), result.learningDays, settings.weeklyDays, result.learningDays / settings.weeklyDays],
            ].map(([title, current, goal, ratio]) => <label className="grid gap-2 text-sm" key={title}>
              <span className="flex flex-wrap justify-between gap-2">{title}<b className="tabular-nums">{current} / {goal}</b></span>
              <progress className="h-2 w-full accent-primary" value={Math.min(1, Number(ratio))} max={1} />
            </label>)}
          </div>
        </>}
        {settings.achievements && <div className="space-y-2">
          {settings.enabled && <h4 className="text-sm font-medium">{t("profileReports.badges")}</h4>}
          <p className="text-xs text-muted-foreground">{t("profileReports.badgeHint")}</p>
          <div className="flex flex-wrap gap-2">
            {result.badges.length ? result.badges.map(badge => <Badge key={badge} className="gap-1.5 bg-primary/8 py-1.5 text-primary-text">
              <Award className="size-4" />{t("profileReports." + badge)}
            </Badge>) : <p className="text-sm">{t("profileReports.noBadges")}</p>}
          </div>
          <details className="text-xs text-muted-foreground">
            <summary className="cursor-pointer">{t("profileReports.rules")}</summary>
            <p className="mt-2">{t("profileReports.rulesText")}</p>
          </details>
        </div>}
      </> : <p role="status">{t("common.loading")}</p>}
    </Card> : <Card className="flex flex-wrap items-center justify-between gap-3 px-5 py-3">
      <p className="ks-hint">{t("profileReports.optIn")}</p>
      {control}
    </Card>}
    {editing && <GoalEditor generation={generation} settings={settings} close={() => setEditing(false)} />}
  </>;
}
