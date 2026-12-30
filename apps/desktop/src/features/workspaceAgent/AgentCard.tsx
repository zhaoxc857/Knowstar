import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useStore } from "zustand";
import { CalendarDays, CheckCheck, ExternalLink, ListChecks, NotebookPen, RotateCcw } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link, useNavigate } from "react-router";
import { ConfirmModal } from "@/components/ConfirmModal";
import { DocExcerpt, MathInputPreview } from "@/components/DocExcerpt";
import { mayContainMath } from "@/components/studyMath";
import { Badge, Card, CardTitle } from "@/components/ui/card";
import { Button, buttonVariants } from "@/components/ui/button";
import { Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import { workspaceAgent, type AgentAction, type AgentRun, type NoteBlock } from "@/lib/workspaceAgentIpc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { noteDirty } from "../quickNotes/noteSession";
import { syncAgentRun } from "./agentQueries";
import { AgentUsage } from "./AgentUsage";
import { PlanEditor, clockTime } from "./PlanEditor";
import { agentDraft, proposalEdit } from "./agentDraft";

// Only render text and math. Keep the exact proposed content inspectable,
// including Markdown links and images that are inert in a preview.
function ChangeText({ text, raw }: { text: string; raw: boolean }) {
  return raw ? <span className="whitespace-pre-wrap">{text}</span> :
    <span className="ks-agent-change"><DocExcerpt text={text} /></span>;
}

function SourceToggle({ raw, onChange }: { raw: boolean; onChange: (raw: boolean) => void }) {
  const { t } = useTranslation();
  return <button type="button" className="rounded text-xs text-primary-text hover:underline"
    onClick={() => onChange(!raw)}>{t(raw ? "workspaceAgent.showPreview" : "workspaceAgent.showSource")}</button>;
}

export function NoteComparison({ blocks, setBlocks, checked, setChecked }: {
  blocks: NoteBlock[];
  setBlocks: (blocks: NoteBlock[]) => void;
  checked?: string[];
  setChecked?: (ids: string[]) => void;
}) {
  const { t } = useTranslation();
  const [raw, setRaw] = useState(false);
  return <div className="space-y-3">
    {checked && setChecked && <label className="flex items-center gap-2 text-xs">
      <input type="checkbox" checked={checked.length === blocks.length}
        onChange={e => setChecked(e.target.checked ? blocks.map(b => b.id) : [])} />
      {t("workspaceAgent.selectBlocks", { checked: checked.length, total: blocks.length })}
    </label>}
    {blocks.some(b => mayContainMath(b.before)) && <SourceToggle raw={raw} onChange={setRaw} />}
    {blocks.map((block, index) => <div key={block.id} className="space-y-1.5 text-xs">
      <label className="flex items-center gap-2 font-medium text-muted-foreground">
        {checked && setChecked && <input type="checkbox" data-testid={"agent-block-" + block.id}
          checked={checked.includes(block.id)} onChange={event => setChecked(event.target.checked
            ? [...checked, block.id] : checked.filter(id => id !== block.id))} />}
        {t("workspaceAgent.original", { index: index + 1 })}
      </label>
      <div className="max-h-36 overflow-auto rounded-lg bg-muted/60 px-3 py-2 text-sm whitespace-pre-wrap">
        <ChangeText text={block.before} raw={raw} />
      </div>
      <Textarea aria-label={t("workspaceAgent.replacement", { index: index + 1 })} rows={2}
        className="max-h-48 border-primary/20 bg-primary/5 [field-sizing:content]"
        disabled={!!checked && !checked.includes(block.id)} value={block.after}
        onChange={e => setBlocks(blocks.map(item => item.id === block.id ? { ...item, after: e.target.value } : item))} />
      <MathInputPreview text={block.after} />
    </div>)}
  </div>;
}

function Progress({ run }: { run: AgentRun }) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const detail = useQuery({
    queryKey: ["task", run.taskId], queryFn: () => api.taskGet(run.taskId), enabled: open,
    refetchInterval: run.phase === "running" ? 2000 : false,
  });
  return <details className="text-xs text-muted-foreground" onToggle={event => setOpen(event.currentTarget.open)}>
    <summary className="cursor-pointer">{t("tasks.stepsTitle")} · {new Date(run.createdAt).toLocaleString(i18n.language)}</summary>
    <p className="mt-2">{run.taskId}</p>
    {detail.isError && <p role="alert">{t("errors.unknown")}</p>}
    {detail.data?.steps?.map(step => (
      <div key={step.id} className="mt-2 border-l-2 pl-2">
        <p>{t("workspaceControl." + step.stepKey, {defaultValue:step.title})} · {t("tasks.stepStatus." + step.status)}</p>
        <p>{new Date(step.updatedAt).toLocaleString(i18n.language)} · {step.id}</p>
      </div>
    ))}
  </details>;
}

function Results({ run }: { run: AgentRun }) {
  const { t } = useTranslation();
  if (!run.receiptId) return null;
  const { courseIds, materialId } = run.scope;
  const course = courseIds[0] && "/courses/" + encodeURIComponent(courseIds[0]);
  const links: { type: string; href: string }[] = [];
  for (const ref of run.refs) {
    const id = encodeURIComponent(ref.id);
    if (ref.type === "plan") links.push({ type: "plan", href: "/plans/" + id });
    if (ref.type === "artifact") links.push({ type: "artifact", href: "/artifacts/" + id });
    if (ref.type === "note" && materialId) links.push({ type: "note", href: "/notes?material=" + encodeURIComponent(materialId) });
    if (course && (ref.type === "practice" || ref.type === "question")) links.push({ type: "practice", href: course + "?tab=practice&questionId=" + id });
    if (course && ref.type === "flashcard") links.push({ type: "flashcard", href: course + "?tab=review&flashcardId=" + id });
  }
  return <div className="space-y-2 text-xs">
    <p className="text-muted-foreground">{t("workspaceAgent.receipt")} {run.receiptId}</p>
    {run.undoReceiptId ? <p>{t("workspaceAgent.undoReceipt")} {run.undoReceiptId}</p> :
      <div className="flex flex-wrap gap-2">{links.map(({ type, href }) =>
        <Link key={href} to={href} className={buttonVariants({ variant: "subtle", size: "sm" })}>
          <ExternalLink />{t("workspaceAgent.open." + type)}
        </Link>)}</div>}
  </div>;
}

function Source({ run }: { run: AgentRun }) {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const [problem, setProblem] = useState("");
  const { materialId, materialRevision, page } = run.scope;
  if (!materialId) return null;
  async function openMaterial(id: string) {
    try {
      const { material } = await api.materialGet(id);
      if (id !== material.id || !materialRevision || material.sha256 !== materialRevision ||
        (page && material.pageCount > 0 && page > material.pageCount)) {
        setProblem(t("quickNotes.changed"));
        return;
      }
      navigate("/reader/" + encodeURIComponent(id) + (page ? "?page=" + page : ""));
    } catch { setProblem(t("quickNotes.missing")); }
  }
  return <>
    <button type="button" className="rounded text-xs text-primary-text hover:underline"
      onClick={() => void openMaterial(materialId)} title={materialId}>
      {t("quickNotes.source")} {page && t("tutor.pageBadge", { page })} · {materialRevision?.slice(0, 10)}
    </button>
    {problem && <span role="alert" className="text-xs text-destructive">{problem}</span>}
  </>;
}

function DayList({ run, raw }: { run: AgentRun; raw: boolean }) {
  const { t } = useTranslation();
  return <div className="space-y-2">
    {run.days.map(day => <div key={day.day} className="space-y-2 rounded-xl bg-muted/50 p-3">
      <div className="flex flex-wrap items-center justify-between gap-1">
        <strong className="font-medium tabular-nums">{day.day}</strong>
        <span className="text-xs text-muted-foreground">{t("workspaceAgent.dayBudget", { ...day })}</span>
      </div>
      <div className="flex h-1.5 overflow-hidden rounded-full bg-foreground/10" aria-hidden>
        <div className="shrink-0 bg-muted-foreground/50" style={{width: day.occupied / Math.max(day.budget, 1) * 100 + "%"}} />
        <div className="shrink-0 bg-primary/70" style={{width: day.minutes / Math.max(day.budget, 1) * 100 + "%"}} />
      </div>
      {run.changes.filter(c => c.day === day.day).map((c, index) => <div key={index} className="flex flex-wrap items-baseline gap-1.5">
        {c.startMinute != null && <time className="text-xs tabular-nums">{clockTime(c.startMinute)}</time>}
        <span className="min-w-0 flex-[1_1_8rem]">
          {c.before && <del className="mr-2 text-muted-foreground"><ChangeText text={c.before} raw={raw} /></del>}
          <ChangeText text={c.after} raw={raw} />
        </span>
        {c.minutes != null && <span className="text-xs text-primary-text">{c.minutes} min</span>}
      </div>)}
    </div>)}
  </div>;
}

export function AgentCard({ run, names }: { run: AgentRun; names: Map<string, string> }) {
  const { t, i18n } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [raw, setRaw] = useState(false);
  const sending = useRef(false);
  const draft = agentDraft(qc, run.sessionId);
  useStore(draft, state => state.edits?.[run.taskId]);
  const { value: { plan, instruction, blocks, checked }, update } = proposalEdit(draft, run);
  const [confirm, setConfirm] = useState<"resume" | "retry" | null>(null);
  const { intent, phase, expiresAt, conflicts } = run;
  const note = intent?.kind === "note" ? intent : null;
  const [expired, setExpired] = useState(() => expiresAt != null && expiresAt <= Date.now());
  useEffect(() => {
    if (expiresAt == null || expired) return;
    const timer = window.setTimeout(() => setExpired(true), Math.max(0, expiresAt - Date.now()));
    return () => window.clearTimeout(timer);
  }, [expiresAt, expired]);
  const diff = note && (checked.length !== blocks.length || blocks.some((b, i) => b.after !== note.blocks[i].after));
  const waiting = phase === "awaiting_approval";
  const editing = waiting || phase === "stale";
  const withMath = (intent?.kind === "plan" && mayContainMath(intent.title)) ||
    run.changes.some(c => mayContainMath(c.before ?? "") || mayContainMath(c.after));
  const missingReceipt = (phase === "applied" && !run.receiptId || phase === "undone" && !run.undoReceiptId);
  const noteAction = note || intent?.kind === "addNote";
  const blocked = !!(busy || expired || conflicts.length || !run.digest || diff || plan || instruction.trim());
  const icon = intent?.kind === "plan" ? <CalendarDays /> : noteAction ? <NotebookPen /> : run.receiptId ? <CheckCheck /> : <ListChecks />;
  const selected = blocks.filter(block => checked.includes(block.id) && block.after !== block.before);

  async function act(action: AgentAction["action"], edit?: Pick<AgentAction, "intent" | "userText">) {
    if (sending.current) return;
    const checkNote = !!noteAction && ["apply", "undo", "undoPreview", "revise"].includes(action);
    if (checkNote && noteDirty(run.scope.materialId)) {
      setError(t("workspaceAgent.dirty"));
      return;
    }
    setBusy(true);
    sending.current = true;
    setError("");
    try {
      const next = await workspaceAgent.action({
        taskId: run.taskId, action, revision: run.revision, digest: run.digest,
        ...(checkNote && { noteDirty: false }), ...edit,
      });
      syncAgentRun(qc, next);
    } catch (cause) {
      setError(errorText(cause));
      // A timeout can follow a durable commit. Read it back without resubmitting.
      try {
        const persisted = await workspaceAgent.get(run.taskId);
        if (persisted.seq > run.seq) syncAgentRun(qc, persisted);
      } catch { /* retain the original error and the unsent edits */ }
    } finally {
      setBusy(false);
      sending.current = false;
      setConfirm(null);
    }
  }

  return <article data-testid={"agent-card-" + run.taskId} data-agent-task={run.taskId}
    className="space-y-3 text-sm [overflow-wrap:anywhere]">
    <p className="ml-auto w-fit max-w-[92%] rounded-2xl bg-foreground/6 px-4 py-2.5 whitespace-pre-wrap">
      <DocExcerpt text={run.userText} />
    </p>
    <Card variant="flat" className="space-y-3 p-3 @min-[480px]/agent:p-5">
      <div className="flex flex-wrap items-center gap-2">
        <span className="rounded-xl bg-primary/10 p-2 text-primary-text [&_svg]:size-4">{icon}</span>
        <CardTitle className="min-w-0 flex-[1_1_8rem]">
          {intent?.kind === "plan" ? <ChangeText text={intent.title} raw={raw} /> : intent ? t("workspaceAgent.kind." + intent.kind) : "Agent"}
        </CardTitle>
        <Badge role="status">{missingReceipt ? t("workspaceAgent.unverified")
          : expired && (waiting || phase === "undo_preview") ? t("workspaceAgent.expired") : t("workspaceAgent.phase." + phase)}</Badge>
      </div>
      <div className="flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
        <span>{run.risk} · v{run.revision}</span>
        {run.scope.courseIds.map(id => <span title={id} key={id}><DocExcerpt text={names.get(id) || id} /></span>)}
        <Source run={run} />
        {note && <span>{t("workspaceAgent.noteVersion", { revision: note.expectedRevision })}</span>}
        {run.scope.selection && <span>{t("tutor.selectionLabel")}</span>}
      </div>
      {run.message && <p className="whitespace-pre-line"><DocExcerpt text={run.message} /></p>}
      <Progress run={run} />
      {run.model && <AgentUsage run={run}/>}
      {run.errorCode && <p role="alert" className="text-destructive">{run.errorCode === "rate_limited"
        ? t("workspaceUsage.quota") : errorText({code:run.errorCode,message:""})}</p>}
      {withMath && !(note && editing) && <SourceToggle raw={raw} onChange={setRaw} />}
      {!!run.days.length && <DayList run={run} raw={raw} />}
      {note && editing ? (
        <NoteComparison blocks={blocks} setBlocks={next => update({ blocks: next })}
          checked={checked} setChecked={next => update({ checked: next })} />
      ) : run.changes.filter(c => !c.day || !run.days.some(d => d.day === c.day)).map((c, index) =>
        <div key={index} className="rounded-lg bg-muted/50 p-3 whitespace-pre-wrap">
          {c.before && <del className="block text-muted-foreground"><ChangeText text={c.before} raw={raw} /></del>}
          <ChangeText text={c.after} raw={raw} />
        </div>)}
      {(intent?.kind === "practice" || intent?.kind === "flashcard") &&
        <p className="text-xs text-muted-foreground">{t("workspaceAgent.unanswered")}</p>}
      {run.omitted.map((item, i) => <p className="text-xs text-muted-foreground" key={i}>{t("workspaceAgent.omitted")} · <DocExcerpt text={item} /></p>)}
      {conflicts.map((item, i) => <p role="alert" key={i} className="rounded-lg bg-destructive/10 p-2 text-destructive"><DocExcerpt text={item} /></p>)}
      {editing && plan && (
        <form className="space-y-3" onSubmit={event => {
          event.preventDefault();
          void act("revise", { intent: plan });
        }}>
          <PlanEditor value={plan} onChange={next => update({ plan: next })} changes={run.changes} courseIds={run.scope.courseIds} materialId={run.scope.materialId} />
          <Button type="submit" size="sm" disabled={busy || !plan.title.trim()}>{t("workspaceAgent.revise")}</Button>
          <Button type="button" variant="ghost" size="sm" onClick={() => update({ plan: undefined })}>{t("common.cancel")}</Button>
        </form>
      )}
      {editing && intent?.kind === "plan" && !plan && (
        <>
        <div className="flex flex-wrap items-end gap-2">
          <Textarea className="min-w-0 flex-[1_1_13rem]" rows={2} aria-label={t("workspaceAgent.adjust")}
            placeholder={t("workspaceAgent.adjustHint")} value={instruction} onChange={event => update({ instruction: event.target.value })} />
          <Button size="sm" variant="outline" disabled={busy} onClick={() => instruction.trim()
            ? void act("revise", { userText: instruction.trim() }) : update({ plan: intent })}>
            {t(instruction.trim() ? "workspaceAgent.revise" : "workspaceAgent.adjust")}
          </Button>
        </div>
        <MathInputPreview text={instruction} />
        </>
      )}
      <Results run={run} />
      {error && <p role="alert" className="text-xs text-destructive">{error}</p>}
      {waiting && expiresAt != null && <p className="text-xs text-muted-foreground">
        {t("workspaceAgent.validUntil", { date: new Date(expiresAt).toLocaleString(i18n.language) })}</p>}
      <div className="flex flex-wrap items-center gap-2">
        {editing && <>
          <Button size="sm" variant="ghost" disabled={busy} onClick={() => void act("reject")}>{t("workspaceAgent.reject")}</Button>
          {note && (diff || !waiting || expired) && <Button size="sm" variant="outline" disabled={busy || !selected.length}
            data-testid="agent-revise" onClick={() => void act("revise", { intent: { ...note, blocks: selected } })}>
            {t("workspaceAgent.revise")}
          </Button>}
          {(!waiting || expired) && !note && intent && !plan && <Button size="sm" variant="outline" disabled={busy}
            onClick={() => void act("revise", { intent })}>{t("workspaceAgent.revise")}</Button>}
          {waiting && <Button size="sm" disabled={blocked} data-testid="agent-apply"
            onClick={() => void act("apply")}>{t("workspaceAgent.apply")}</Button>}
        </>}
        {phase === "applied" && run.receiptId && !run.undoReceiptId && (
          <Button size="sm" variant="outline" data-testid="agent-undo-preview" disabled={busy} onClick={() => void act("undoPreview")}>
            <RotateCcw />{t("workspaceAgent.undoPreview")}
          </Button>
        )}
        {phase === "undo_preview" && run.receiptId && !run.undoReceiptId && <>
          <Button variant="outline" size="sm" disabled={busy} onClick={() => void act("undoPreview")}>{t("workspaceAgent.revise")}</Button>
          <Button size="sm" disabled={blocked} data-testid="agent-undo" onClick={() => void act("undo")}>{t("workspaceAgent.undo")}</Button>
        </>}
        {(phase === "running" || phase === "queued") && <Button size="sm" variant="outline" disabled={busy}
          onClick={() => void act("pause")}>{t("workspaceAgent.pause")}</Button>}
        {(phase === "paused" || phase === "failed") && <Button size="sm" variant="outline" disabled={busy}
          onClick={() => setConfirm(phase === "paused" ? "resume" : "retry")}>
          {t(phase === "paused" ? "tasks.actions.resume" : "tasks.actions.retryFailed")}
        </Button>}
        {["running", "queued", "paused"].includes(phase) && <Button variant="ghost" size="sm" disabled={busy}
          onClick={() => void act("cancel")}>{t("tasks.actions.cancel")}</Button>}
        <Button className="ml-auto text-xs text-muted-foreground" variant="ghost" size="sm"
          onClick={() => useTaskDrawerStore.getState().openDrawer(run.taskId)}>
          <ListChecks />{t("workspaceAgent.locate")}
        </Button>
      </div>
    </Card>
    <ConfirmModal isOpen={!!confirm} title={t(confirm === "resume" ? "tasks.actions.resume" : "tasks.actions.retryFailed")}
      description={t("workspaceAgent.retryCost")} isPending={busy} variant="default" confirmLabel={t("common.confirm")}
      onCancel={() => setConfirm(null)} onConfirm={() => { if (confirm) void act(confirm); }} />
  </article>;
}
