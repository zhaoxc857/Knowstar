import { useEffect, useState } from "react";
import { Bell, X } from "lucide-react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { Button } from "@/components/ui/button";
import { useErrorText } from "@/lib/errors";
import { workspaceAgent, type AgentSettings, type AgentReminder } from "@/lib/workspaceAgentIpc";

const key = ["workspaceAgentPreferences"];
const kinds = ["morning","evening","due","exam"] as const;
const fields = ["morningHour","eveningHour","quietStart","quietEnd","maxDaily","dailyTokens"] as const;

function usePreferences() {
  return useQuery({ queryKey:key, queryFn:() => workspaceAgent.preferences(), staleTime:60000, retry:false });
}

export function AgentPreferences() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const {data, error} = usePreferences();
  const errorText = useErrorText();
  const [draft, setDraft] = useState<AgentSettings | null>(null);
  const values = draft ?? data;
  const save = useMutation({
    mutationFn: (p: AgentSettings) => workspaceAgent.preferences(p),
    onSuccess: p => {
      qc.setQueryData(key,p);
      setDraft(null);
    },
  });
  return <details className="space-y-2 text-xs">
    <summary className="cursor-pointer font-medium">{t("workspaceControl.preferences")}</summary>
    <p className="text-muted-foreground">{t("workspaceControl.rules")} · {Intl.DateTimeFormat().resolvedOptions().timeZone}</p>
    {values && <form className="space-y-2" onSubmit={e => {e.preventDefault();save.mutate(values);}}>
      <fieldset disabled={save.isPending} className="space-y-2">
        {kinds.map(k => <label key={k} className="flex items-center gap-2">
          <input type="checkbox" checked={values[k]} onChange={e => setDraft({...values,[k]:e.target.checked})}/>
          {t("workspaceControl."+k)}
        </label>)}
        {fields.map(k => <label key={k} className="flex flex-wrap items-center justify-between gap-1">
          {t("workspaceControl."+k)}
          <input type="number" className="w-22 rounded border border-border bg-background px-1 py-1 text-foreground"
            required min={k==="maxDaily"?1:0} max={k==="maxDaily"?4:k==="dailyTokens"?1000000:23}
            value={Number.isNaN(values[k]) ? "" : values[k]} onChange={e => setDraft({...values,[k]:e.target.valueAsNumber})}/>
        </label>)}
        <Button type="submit" size="sm" disabled={!draft}>{t("workspaceControl.save")}</Button>
        {save.isSuccess && !draft && <p role="status">{t("workspaceControl.saved")}</p>}
      </fieldset>
    </form>}
    {(error || save.error) && <p role="alert">{errorText(error ?? save.error)}</p>}
  </details>;
}

export function AgentReminders() {
  const { t } = useTranslation();
  const { data } = usePreferences();
  const [notices, setNotices] = useState<AgentReminder[]>([]);
  useEffect(() => {
    if (!data || !kinds.some(k => data[k])) return;
    let live = true;
    const tick = async () => {
      if (document.hidden || !live) return;
      const alerts = await workspaceAgent.reminders().catch(() => []);
      if (live && alerts.length) setNotices(prior => [...prior,...alerts].slice(-4));
    };
    const timer = window.setInterval(() => void tick(), 60000);
    const first = window.setTimeout(() => void tick(), 100);
    document.addEventListener("visibilitychange",tick);
    return () => {
      live = false;
      window.clearTimeout(first);
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange",tick);
    };
  }, [data]);
  const visible = notices.filter(n => data?.[n.kind]);
  if (!visible.length) return null;
  return <aside role="status" aria-label={t("workspaceControl.preferences")}
      className="ks-glass-surface fixed right-4 bottom-5 z-40 max-w-[min(22rem,90vw)] rounded-xl border border-border bg-background p-3 shadow-lg">
    {visible.map(n => <div key={n.kind+n.day} className="flex items-center gap-2 text-sm">
      <Bell className="size-4 shrink-0 text-primary"/>
      <Link to={n.kind==="due"?"/review-studio":"/plans"} className="flex-1 hover:underline" onClick={() => setNotices(old=>old.filter(a=>a!==n))}>
        {t("workspaceControl.notice."+n.kind,{num:n.count})}
      </Link>
      <Button type="button" size="icon" variant="ghost" aria-label={t("common.close")} onClick={() => setNotices(old=>old.filter(a=>a!==n))}><X/></Button>
    </div>)}
  </aside>;
}
