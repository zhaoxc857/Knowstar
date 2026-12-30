import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { BookOpenCheck, CalendarDays, FilePlus2, Layers, ListChecks, NotebookPen, ScanText, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { MathInputPreview } from "@/components/DocExcerpt";
import { Card } from "@/components/ui/card";
import { StudySelect } from "@/components/StudySelect";
import { Textarea } from "@/components/ui/form";
import { api, type Material } from "@/lib/ipc";
import { useErrorText } from "@/lib/errors";
import type { AgentContext, AgentIntent, AgentKind, AgentSelector } from "@/lib/workspaceAgentIpc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { NoteComparison } from "./AgentCard";
import { PlanEditor, today } from "./PlanEditor";
import type { Draft } from "./agentDraft";

const ReviewDocGeneratorModal = lazy(() => import("@/components/ReviewDocGeneratorModal")
  .then(mod => ({ default: mod.ReviewDocGeneratorModal })));
const tools = [
  ["read", ScanText], ["plan", CalendarDays], ["note", NotebookPen], ["addNote", FilePlus2],
  ["practice", ListChecks], ["flashcard", Layers],
] as const;

interface Props {
  value: Draft;
  update: (patch: Partial<Draft>) => void;
  selector: AgentSelector;
  planTitle?: string | null;
  data: AgentContext;
  busy: boolean;
  send: (text: string, intent: AgentIntent, direct?: boolean) => void;
  onEdit: () => void;
  onGuide?: (taskId: string) => void;
}

export function AgentTools({ value, update, selector, planTitle, data, busy, send, onEdit, onGuide }: Props) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const [review, setReview] = useState<Material[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const { materialId, planId, selection } = selector;
  const single = data.courses.length === 1;
  const course = data.courses[0];
  const { editing, plan, note, front, back, mistakeId } = value;
  const noteSource = data.note;
  const title = (kind: AgentKind) => t("workspaceAgent.kind." + kind);

  function choose(kind: AgentKind) {
    if (kind === "read") return send(title(kind), { kind });
    update({ editing: kind,
      ...(kind === "plan" && !plan && {
        plan: { kind: "plan", title: planTitle ?? "", startDay: today(), minutes: [0] },
      }),
      ...(kind === "note" && !note && noteSource && {
        note: { kind: "note", expectedRevision: noteSource.revision,
          blocks: noteSource.blocks.map(b => ({ ...b, after: b.before })) },
      }),
      ...(!front && selection && { front: selection.text }),
    });
    onEdit();
  }

  async function openReview() {
    if (!single || loading) return;
    setLoading(true);
    setError("");
    try {
      const materials = (await api.materialList({ courseId: course.id })).filter(m =>
        m.courseId === course.id && (!materialId || materialId === m.id) && m.parseStatus === "ready");
      if (!materials.length) setError(t("workspaceAgent.noReady"));
      else setReview(materials);
    } catch (cause) { setError(errorText(cause)); }
    finally { setLoading(false); }
  }

  function buildIntent(): AgentIntent | null {
    if (editing === "plan" && plan?.title.trim() && plan.minutes.length && plan.minutes.every(m => m > 0)) return plan;
    if (editing === "note" && note && note.expectedRevision === noteSource?.revision) {
      const blocks = note.blocks.filter(b => b.before !== b.after);
      if (blocks.length) return { ...note, blocks };
    }
    if (editing === "addNote" && front.trim()) return { kind: "addNote", text: front };
    if ((editing === "practice" || editing === "flashcard") && front.trim() && back.trim()) {
      return { kind: editing, front, back, ...(mistakeId && { mistakeId }) };
    }
    return null;
  }

  function submit(direct = false) {
    const intent = buildIntent();
    if (!intent) return;
    send(intent.kind === "plan" ? intent.title : title(intent.kind), intent, direct);
  }

  if (!editing) return <>
    <div className="flex flex-wrap gap-2">
      {tools.map(([kind, Icon]) => {
        if (kind === "note" && (!materialId || !noteSource?.blocks.length)) return null;
        if (kind === "addNote" && (!materialId || noteSource?.revision)) return null;
        if (!single && !["plan", "read"].includes(kind)) return null;
        return <Button type="button" size="sm" variant="outline" key={kind} className="text-xs"
          data-testid={"agent-tool-" + kind} disabled={busy} onClick={() => choose(kind)}>
          <Icon />{title(kind)}
        </Button>;
      })}
      {single && !planId && <Button type="button" size="sm" variant="outline" className="text-xs"
        disabled={loading || busy} onClick={() => void openReview()}>
        <BookOpenCheck />{t("workspaceAgent.guide")}
      </Button>}
    </div>
    {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
    {review && <Suspense fallback={<p>{t("common.loading")}</p>}>
      <ReviewDocGeneratorModal isOpen onClose={() => setReview(null)}
        scopeKind={materialId ? "material" : "course"} scopeId={materialId ?? course.id}
        scopeLabel={materialId ? review[0].title : course.title} materials={review}
        initialGoalHint={value.text} onTaskStarted={task => {
          useTaskDrawerStore.getState().openDrawer(task.id);
          if (task.kind === "review_v1" || task.skillId === "ks.review.study-guide") onGuide?.(task.id);
        }} />
    </Suspense>}
  </>;

  const canAdd = editing === "practice" || editing === "flashcard" || editing === "addNote";
  return <Card className="p-3" variant="flat">
    <form className="space-y-3 text-sm" onSubmit={e => { e.preventDefault(); submit(); }}>
      <div className="flex items-center justify-between gap-2">
        <h3 className="font-medium">{title(editing)} · {t("workspaceAgent.offline")}</h3>
        <Button type="button" size="icon" variant="ghost" className="size-7" aria-label={t("common.close")}
          onClick={() => update({ editing: null })}><X /></Button>
      </div>
      {editing === "plan" && plan &&
        <PlanEditor value={plan} courseIds={data.courses.map(c => c.id)} materialId={materialId} onChange={next => update({ plan: next })} />}
      {editing === "note" && note && <>
        {note.expectedRevision !== noteSource?.revision && <div role="alert">
          {t("workspaceAgent.changed")}
          <Button type="button" size="sm" variant="ghost" onClick={() => update({ note: undefined, editing: null })}>
            {t("workspaceAgent.discard")}
          </Button>
        </div>}
        <NoteComparison blocks={note.blocks} setBlocks={blocks => update({ note: { ...note, blocks } })} />
      </>}
      {canAdd && <>
        {editing !== "addNote" && !!data.mistakes.length && <label className="block">{t("workspaceAgent.mistake")}
          <StudySelect
            className="mt-1"
            value={mistakeId}
            onChange={event => update({ mistakeId: event.target.value })}
            items={data.mistakes}
            emptyLabel={t("workspaceAgent.noMistake")}
          />
        </label>}
        <Textarea aria-label={t(editing === "addNote" ? "workspaceAgent.body" : "workspaceAgent.front")}
          placeholder={t(editing === "addNote" ? "workspaceAgent.body" : "workspaceAgent.front")}
          required value={front} onChange={e => update({ front: e.target.value })} />
        <MathInputPreview text={front} />
        {editing !== "addNote" && <>
          <Textarea aria-label={t("workspaceAgent.back")} placeholder={t("workspaceAgent.back")}
            required value={back} onChange={e => update({ back: e.target.value })} />
          <MathInputPreview text={back} />
        </>}
      </>}
      <div className="flex flex-wrap gap-2">
        <Button type="submit" size="sm" disabled={busy || !buildIntent()}>{t("workspaceAgent.preview")}</Button>
        {canAdd && <Button type="button" variant="outline" size="sm"
          disabled={busy || !buildIntent()} onClick={() => submit(true)}>{t("workspaceAgent.addOne")}</Button>}
      </div>
    </form>
  </Card>;
}
