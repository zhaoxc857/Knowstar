import { useQueries } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { DocExcerpt, MathInputPreview } from "@/components/DocExcerpt";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { api } from "@/lib/ipc";
import type { AgentChange, PlanMove } from "@/lib/workspaceAgentIpc";
import type { PlanInput } from "./agentDraft";

export function today() {
  const date = new Date();
  return [date.getFullYear(), String(date.getMonth() + 1).padStart(2, "0"), String(date.getDate()).padStart(2, "0")].join("-");
}

export function clockTime(minutes: number) {
  return [Math.floor(minutes / 60), minutes % 60].map(value => String(value).padStart(2, "0")).join(":");
}

function toMinute(time: string) {
  if (!time) return undefined;
  const [h, m] = time.split(":").map(Number);
  return h * 60 + m;
}

interface PlanEditorProps {
  value: PlanInput;
  onChange: (next: PlanInput) => void;
  changes?: AgentChange[];
  courseIds: string[];
  materialId?: string | null;
}

export function PlanEditor({ value, onChange, changes = [], courseIds, materialId }: PlanEditorProps) {
  const { t } = useTranslation();
  const points = useQueries({
    queries: courseIds.map(courseId => ({
      queryKey: ["knowledgePoints", { courseId, materialId: materialId ?? null }],
      queryFn: () => api.knowledgePointsList({ courseId, materialId }), retry: false,
    })),
  }).flatMap(result => result.data ?? []);
  const { minutes, startDay, focusKpIds = [], moves = [] } = value;
  const start = Date.parse(startDay);
  const date = (index: number) => Number.isFinite(start)
    ? new Date(start + index * 86_400_000).toISOString().slice(0, 10) : "";
  const tasks = changes.filter(item => item.day && item.minutes != null);

  function move(current: PlanMove, patch: Partial<PlanMove>) {
    onChange({ ...value, moves: [...moves.filter(item => item.index !== current.index), { ...current, ...patch }] });
  }

  return (
    <div className="space-y-3 text-xs">
      <label className="block">{t("workspaceAgent.title")}
        <Input className="mt-1 h-8" required maxLength={160} value={value.title}
          onChange={event => onChange({ ...value, title: event.target.value })} />
      </label>
      <MathInputPreview text={value.title} />
      <div className="flex flex-wrap gap-2">
        <label className="min-w-0 flex-[2_1_11rem]">{t("workspaceAgent.startDay")}
          <Input className="mt-1 h-8 min-w-0" type="date" min={today()} value={startDay} required
            onChange={event => onChange({ ...value, startDay: event.target.value, moves: [] })}/>
        </label>
        <label className="min-w-0 flex-[1_1_6rem]">{t("workspaceAgent.days")}
          <Input className="mt-1 h-8" type="number" min="1" max="90" required value={minutes.length || ""}
            onChange={event => {
              const n = Math.max(0, Math.min(90, Math.trunc(Number(event.target.value))));
              onChange({ ...value, minutes: Array.from({ length: n }, (_, i) => minutes[i] ?? minutes.at(-1) ?? 0), moves: [] });
            }} />
        </label>
      </div>
      <fieldset className="min-w-0 space-y-1.5">
        <legend>{t("workspaceAgent.minutes")}</legend>
        <div className="grid max-h-48 grid-cols-[repeat(auto-fit,minmax(min(7.5rem,100%),1fr))] gap-2 overflow-auto p-0.5">
          {minutes.map((amount, index) =>
            <label key={index} className="block text-muted-foreground">{date(index)}
              <Input className="mt-1 h-8 text-foreground" type="number" required min="1" max="1440" value={amount || ""}
                data-testid={"agent-budget-" + index}
                onChange={event => onChange({ ...value, minutes: minutes.map((m, i) => i === index ? Number(event.target.value) : m) })} />
            </label>)}
        </div>
        {minutes.length > 1 && <Button size="sm" type="button" variant="subtle" className="h-7 text-xs"
          disabled={!minutes[0]} onClick={() => onChange({ ...value, minutes: minutes.map(() => minutes[0]) })}>
          {t("workspaceAgent.repeat")}
        </Button>}
      </fieldset>
      {(points.length > 0 || focusKpIds.length > 0) && <details>
        <summary className="cursor-pointer font-medium">{t("workspaceAgent.focus")} · {focusKpIds.length}</summary>
        <div className="max-h-40 space-y-1.5 overflow-auto py-2">
          {[...new Set([...focusKpIds, ...points.map(p => p.id)])].map(id => (
            <label className="flex items-start gap-2" key={id}>
              <input type="checkbox" checked={focusKpIds.includes(id)} onChange={event => onChange({
                ...value, focusKpIds: event.target.checked ? [...focusKpIds, id] : focusKpIds.filter(item => item !== id),
              })}/>
              {points.find(p => p.id === id)?.title ?? id}
            </label>
          ))}
        </div>
      </details>}
      {tasks.map((task, index) => {
        const current: PlanMove = moves.find(m => m.index === index)
          ?? { index, day: task.day!, minutes: task.minutes!, startMinute: task.startMinute };
        return (
          <fieldset key={task.id} className="min-w-0 rounded-xl border p-2">
            <legend className="max-w-full px-1"><DocExcerpt text={task.after} /></legend>
            <div className="flex flex-wrap gap-2 [&>label]:min-w-0">
              <label className="flex-[2_1_11rem]">{t("workspaceAgent.day")}
                <Input type="date" className="mt-1 h-8 min-w-0" value={current.day} min={date(0)} max={date(minutes.length - 1)}
                  required onChange={event => move(current, { day: event.target.value })} />
              </label>
              <label className="flex-[1_1_9rem]">{t("workspaceAgent.startTime")}
                <Input type="time" className="mt-1 h-8 min-w-0" value={current.startMinute == null ? "" : clockTime(current.startMinute)}
                  onChange={event => move(current, { startMinute: toMinute(event.target.value) })} />
              </label>
              <label className="flex-[1_1_6rem]">{t("workspaceAgent.duration")}
                <Input type="number" className="mt-1 h-8" required min="1" max="1440" value={current.minutes || ""}
                  onChange={event => move(current, { minutes: Number(event.target.value) })} />
              </label>
            </div>
          </fieldset>
        );
      })}
    </div>
  );
}
