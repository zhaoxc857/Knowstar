import { useQuery } from "@tanstack/react-query";
import { BookOpen, PanelRightClose, RefreshCw, ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { DocExcerpt } from "@/components/DocExcerpt";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/form";
import { api } from "@/lib/ipc";
import { useErrorText } from "@/lib/errors";
import type { AgentContext, AgentSelector } from "@/lib/workspaceAgentIpc";
import { AgentPreferences } from "./AgentPreferences";

interface ContextProps {
  selector: AgentSelector;
  data?: AgentContext;
  global: boolean;
  drawer?: boolean;
  canChooseMaterial: boolean;
  onClose: () => void;
  onRefresh: () => void;
  onSelect: (courseIds: string[], materialId: string) => void;
}

export function AgentContextPanel({ selector, data, global, drawer, canChooseMaterial, onClose, onRefresh, onSelect }: ContextProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const courses = useQuery({
    queryKey: ["courses", { includeImplicit: false }], queryFn: () => api.courseList(false),
    enabled: global, retry: false,
  });
  const visible = (courses.data ?? []).filter(c => c.id !== "__research_library__" && !c.isImplicit);
  const { courseIds, materialId, selection, page } = selector;
  return <div className="space-y-4 p-4 text-xs [overflow-wrap:anywhere]">
    <div className="flex items-center gap-1">
      <h3 className="mr-auto text-sm font-semibold">{t("workspaceAgent.context")}</h3>
      <Button size="icon" variant="ghost" className="size-7" aria-label={t("workspaceAgent.refresh")} onClick={onRefresh}><RefreshCw /></Button>
      <Button size="icon" variant="ghost" className="size-7" aria-label={t("common.close")} onClick={onClose}><PanelRightClose /></Button>
    </div>
    {global && <fieldset className="space-y-2">
      <legend className="font-medium">{t("workspaceAgent.choose")}</legend>
      <div className="max-h-52 space-y-1.5 overflow-auto py-1">
        {visible.map(c => <label key={c.id} className="flex items-start gap-2 rounded-md p-1 hover:bg-muted">
          <input className="mt-0.5" type="checkbox" checked={courseIds.includes(c.id)}
            disabled={!courseIds.includes(c.id) && courseIds.length >= 12} onChange={e =>
            onSelect(e.target.checked ? [...courseIds, c.id] : courseIds.filter(id => id !== c.id), "")} />
          <span><DocExcerpt text={c.title} />{visible.some(x => x.title === c.title && x.id !== c.id) &&
            <small className="block text-muted-foreground">{c.id}</small>}</span>
        </label>)}
        {courses.isError && <p role="alert">{errorText(courses.error)}</p>}
        {!visible.length && courses.isSuccess && <p>{t("workspaceAgent.noCourses")}</p>}
      </div>
    </fieldset>}
    {data && canChooseMaterial && <label className="block">
      {t("playground.scopes.material")}
      <Select className="mt-1 h-8 text-xs" value={materialId ?? ""} onChange={event => onSelect(courseIds, event.target.value)}>
        <option value="">{t("workspaceAgent.noMaterial")}</option>
        {data.materials.map(m => <option key={m.id} value={m.id}>{m.title}
          {data.materials.some(x => x.id !== m.id && x.title === m.title) ? " · " + m.id : ""}</option>)}
      </Select>
    </label>}
    {materialId && <div className="space-y-1.5 border-t border-border/60 pt-3">
      <p className="font-medium"><DocExcerpt text={data?.materials.find(m => m.id === materialId)?.title || materialId} /> {page && t("tutor.pageBadge", { page })}</p>
      {data?.materialRevision && <p className="text-muted-foreground" title={data.materialRevision}>SHA-256 · {data.materialRevision.slice(0, 16)}</p>}
      {selection && <blockquote className="max-h-24 overflow-auto border-l-2 pl-2 text-muted-foreground"><DocExcerpt text={selection.text} /></blockquote>}
      {!!data?.note?.revision && <p>{t("workspaceAgent.noteVersion", { revision: data.note.revision })}</p>}
      {data?.note?.sourceStatus && data.note.sourceStatus !== "available" && <p className="text-destructive">{t("quickNotes." + data.note.sourceStatus)}</p>}
    </div>}
    {data && <div className="space-y-2 border-t border-border/60 pt-3">
      <h4 className="flex items-center gap-2 font-medium"><BookOpen className="size-4 text-primary" />{t("workspaceAgent.evidence")}</h4>
      {data.courses.map(c => (
        <div key={c.id} className="space-y-1.5 rounded-xl bg-muted/50 p-3">
          <p className="font-medium"><DocExcerpt text={c.title} /></p>
          <p className="text-muted-foreground">{t("workspaceAgent.counts", { plans: c.plans, tasks: c.tasks, evidence: c.evidence })}</p>
          {!c.evidence && <p className="text-muted-foreground">{t("workspaceAgent.noEvidence")}</p>}
          {!!c.weakKps?.length && <details>
            <summary className="cursor-pointer">{t("workspaceAgent.weak")}</summary>
            {c.weakKps.map(kp => <p className="mt-1" key={kp.id}><DocExcerpt text={kp.title} /> · {kp.score.toFixed(2)}</p>)}
          </details>}
        </div>
      ))}
      {(["calendar", "chapters", "mistakes"] as const).map(key => data[key]?.length ? (
        <details key={key} className="rounded-lg bg-muted/40 p-2">
          <summary className="cursor-pointer font-medium">{t("workspaceAgent." + key)} · {data[key].length}</summary>
          <ul className="max-h-48 space-y-1.5 overflow-auto py-2 text-muted-foreground">
            {data[key].map(item => <li key={item.id}><DocExcerpt text={item.title} /></li>)}
          </ul>
        </details>
      ) : null)}
    </div>}
    <div className="space-y-2 border-t border-border/60 pt-3">
      <h4 className="flex items-center gap-2 font-medium"><ShieldCheck className="size-4 text-primary" />{t("workspaceAgent.permissions")}</h4>
      <p className="leading-relaxed text-muted-foreground">{t("workspaceAgent.policy")}</p>
    </div>
    {!drawer && <AgentPreferences />}
  </div>;
}
