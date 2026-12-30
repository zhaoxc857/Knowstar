import { useMemo, useState } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Download } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input, Label, Select } from "@/components/ui/form";
import { ConfirmModal } from "@/components/ConfirmModal";
import {
  clearStudyRecords, exportStudyRecords, importStudyHistory, updateStudySettings,
  type StudyFilter, type StudySettings,
} from "@/lib/profileIpc";
import { Alert, ProfileDialog } from "./ProfileDialog";
import { studyError } from "./format";

export const settingsKey = ["studyCaptureSettings"];
type Props = { settings: StudySettings; close: () => void; filter: StudyFilter; scope: string };

export function ExportDialog({ settings, filter, scope, close }: Props) {
  const { t } = useTranslation();
  const [format, setFormat] = useState<"csv" | "json">("csv");
  const [notes, setNotes] = useState(false);
  const save = useMutation({
    mutationFn: () => exportStudyRecords(filter, format, notes, settings.generation),
  });
  return <ProfileDialog title={t("profile.export")} close={close} pending={save.isPending} footer={<>
    <Button variant="ghost" disabled={save.isPending} onClick={close}>{t(save.data ? "common.close" : "common.cancel")}</Button>
    <Button disabled={save.isPending} onClick={() => save.mutate()}><Download />{t("profile.saveAs")}</Button>
  </>}>
    <p className="font-medium">{scope} · {settings.timezone}</p>
    <p className="ks-hint">{t("profile.exportHint")}</p>
    <Label className="grid gap-1.5">{t("profile.format")}
      <Select value={format} disabled={save.isPending} onChange={event => {
        setFormat(event.target.value === "json" ? "json" : "csv");
        save.reset();
      }}>
        <option value="csv">CSV</option><option value="json">JSON</option>
      </Select>
    </Label>
    <Label className="flex items-center gap-2">
      <input type="checkbox" checked={notes} disabled={save.isPending} className="accent-primary"
        onChange={event => { setNotes(event.target.checked); save.reset(); }} />
      {t("profile.includeNotes")}
    </Label>
    {save.data && <p role="status">{t("profile.exported")}</p>}
    {save.error && <Alert>{studyError(t, save.error)}</Alert>}
  </ProfileDialog>;
}

type Action = "clearRange" | "clearAll" | "import" | "saveSettings" | "toggle";

export function StudySettingsDialog({ settings, filter, scope, close }: Props) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const [confirm, setConfirm] = useState<Action>();
  const [idle, setIdle] = useState(String(settings.idleSeconds));
  const [zone, setZone] = useState(settings.timezone);
  const zones = useMemo(() => Array.from(new Set(["UTC", settings.timezone, ...Intl.supportedValuesOf("timeZone")])),
    [settings.timezone]);
  const zoneHint = t("profile.zoneHint", { from: settings.timezone, to: zone });
  const action = useMutation({
    mutationFn: async (kind: Action) => {
      if (kind === "toggle" || kind === "saveSettings") {
        const saved = await updateStudySettings(kind === "toggle"
          ? { ...settings, enabled: !settings.enabled }
          : { ...settings, timezone: zone, idleSeconds: Number(idle) });
        qc.setQueryData(settingsKey, saved);
        return t("profile.saved");
      }
      if (kind === "import") {
        return t("profile.importedCount", { n: await importStudyHistory(settings.generation) });
      }
      const range = kind === "clearRange" ? filter : { from: null, to: null, courseId: null };
      return t("profile.removedCount", { n: await clearStudyRecords(range, settings.generation) });
    },
    onSettled: () => {
      setConfirm(undefined);
      void qc.invalidateQueries({ queryKey: ["study"] });
    },
  });
  const validIdle = Number.isInteger(Number(idle)) && Number(idle) >= 60 && Number(idle) <= 900;
  const destructive = confirm === "clearRange" || confirm === "clearAll";
  return <ProfileDialog title={t("profile.settings")} close={close} pending={action.isPending}
    confirming={!!confirm} footer={<Button variant="outline" onClick={close} disabled={action.isPending}>{t("common.close")}</Button>}>
    <fieldset className="min-w-0 space-y-4" disabled={action.isPending}>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <strong>{t("profile.capture")}</strong>
        <Button role="switch" size="sm" aria-checked={settings.enabled} aria-label={t("profile.capture")}
          variant={settings.enabled ? "default" : "outline"} onClick={() => action.mutate("toggle")}>
          {t(settings.enabled ? "profile.enabled" : "profile.paused")}
        </Button>
      </div>
      <p className="ks-hint">{t("profile.captureHint")}</p>
      <Label className="grid gap-1.5">{t("profile.idle")}
        <Input type="number" min={60} max={900} value={idle} aria-invalid={!validIdle} onChange={e => setIdle(e.target.value)} />
      </Label>
      <Label className="grid gap-1.5">{t("profile.zone")}
        <Select value={zone} onChange={e => setZone(e.target.value)}>
          {zones.map(z => <option key={z}>{z}</option>)}
        </Select>
      </Label>
      {settings.timezone !== zone && <p className="ks-hint">{zoneHint}</p>}
      <Button size="sm" disabled={!validIdle || (zone === settings.timezone && Number(idle) === settings.idleSeconds)}
        onClick={() => zone === settings.timezone ? action.mutate("saveSettings") : setConfirm("saveSettings")}>
        {t("profile.saveSettings")}
      </Button>
      <div className="space-y-2 border-t border-border pt-4">
        <p className="ks-hint">{t("profile.importHint")}</p>
        <Button variant="outline" size="sm" onClick={() => setConfirm("import")}>{t("profile.import")}</Button>
      </div>
      <div className="space-y-2 border-t border-border pt-4">
        <p className="font-medium">{scope}</p>
        <div className="flex flex-wrap gap-2">
          <Button size="sm" variant="outline" onClick={() => setConfirm("clearRange")}>{t("profile.clearRange")}</Button>
          <Button size="sm" variant="destructiveGhost" onClick={() => setConfirm("clearAll")}>{t("profile.clearAll")}</Button>
        </div>
      </div>
    </fieldset>
    {action.error && <Alert>{studyError(t, action.error)}</Alert>}
    {action.data && <p role="status">{action.data}</p>}
    {confirm && <ConfirmModal isOpen isPending={action.isPending} onCancel={() => setConfirm(undefined)}
      variant={destructive ? "destructive" : "default"} onConfirm={() => action.mutate(confirm)}
      title={t("profile." + confirm)} confirmLabel={t(destructive ? "common.delete" : "common.confirm")}
      description={destructive ? t("profile.clearHint", { range: confirm === "clearAll" ? t("profile.allTime") : scope })
        : confirm === "import" ? t("profile.importHint") : zoneHint} />}
  </ProfileDialog>;
}
