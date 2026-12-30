import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ArrowRight, PanelRight, ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Badge } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type ModelRole } from "@/lib/ipc";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { cn } from "@/lib/utils";
import { workspaceAgent, type AgentEstimate, type AgentIntent, type AgentSelector, type AgentStart } from "@/lib/workspaceAgentIpc";
import { estimateText } from "./AgentUsage";
import type { TutorContext } from "@/stores/tutorDrawerStore";
import { noteDirty } from "../quickNotes/noteSession";
import { TutorComposer } from "../tutor/TutorComposer";
import { useConversationScroll } from "../tutor/useConversationScroll";
import { AgentCard } from "./AgentCard";
import { AgentContextPanel } from "./AgentContextPanel";
import { AgentTools } from "./AgentTools";
import { AgentGuides } from "./AgentGuides";
import { agentDraft, draftKey, dropAgentDraft } from "./agentDraft";
import { syncAgentRun, useAgentRuns } from "./agentQueries";

interface AgentProps {
  context: TutorContext;
  drawer?: boolean;
  sessionId: string | null;
  taskId?: string | null;
  disabled?: boolean;
  onCreated: (id: string) => void;
  onChooseTarget?: () => void;
}

export function WorkspaceAgent(props: AgentProps) {
  const { generation, restoring } = useStore(materialImportQueue(useQueryClient()).workspace);
  return restoring ? null : <AgentPanel key={generation} {...props} generation={generation} />;
}

const roles: ModelRole[] = ["main", "reasoner", "vision", "fast"];

function AgentPanel({ context, sessionId, taskId, drawer, disabled, onCreated, onChooseTarget, generation }: AgentProps & { generation: number }) {
  const qc = useQueryClient();
  const { t } = useTranslation();
  const errorText = useErrorText();
  const draftId = draftKey(sessionId, context);
  const store = agentDraft(qc, draftId);
  const value = useStore(store);
  const [role, setRole] = useState<ModelRole | "">("");
  const [tokens, setTokens] = useState("8192");
  const [cost, setCost] = useState("");
  const [error, setError] = useState("");
  const busy = !!value.busy;
  const [review, setReview] = useState<{ input: AgentStart; estimate: AgentEstimate; scope: string }>();
  const active = useRef(true);
  const composer = useRef<HTMLTextAreaElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const toggle = useRef<HTMLButtonElement>(null);
  const aside = useRef<HTMLElement>(null);
  const courseSearch = useRef<HTMLInputElement>(null);
  const [compact, setCompact] = useState(!!drawer);
  const [pinned, setPinned] = useState(true);
  const [overlay, setOverlay] = useState(false);
  const visible = compact ? overlay : pinned;
  const { viewport, syncScroll, jumpToLatest, handleScroll, jumpButton } = useConversationScroll();

  useEffect(() => {
    active.current = true;
    return () => { active.current = false; };
  }, []);
  useLayoutEffect(() => {
    const el = panel.current;
    if (drawer || !el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => {
      const narrow = entry.contentRect.width < 740;
      setCompact(narrow);
      if (!narrow) setOverlay(false);
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [drawer]);
  useLayoutEffect(() => {
    if (overlay) aside.current?.querySelector("button")?.focus({ preventScroll: true });
  }, [overlay]);

  function revealContext(show: boolean) {
    if (compact) setOverlay(show);
    else setPinned(show);
    if (!show) requestAnimationFrame(() => toggle.current?.focus({ preventScroll: true }));
  }

  const { runs, error: historyError } = useAgentRuns(sessionId, taskId);
  const last = runs.at(-1);
  const focusedTask = runs.find(run => run.taskId === taskId)?.taskId;
  useLayoutEffect(() => {
    if (!focusedTask) syncScroll();
  }, [focusedTask, last?.taskId, last?.seq, syncScroll]);
  useLayoutEffect(() => {
    if (!focusedTask || !viewport.current) return;
    const container = viewport.current;
    const target = [...container.querySelectorAll<HTMLElement>("[data-agent-task]")].find(el => el.dataset.agentTask === focusedTask);
    if (target) container.scrollTop += target.getBoundingClientRect().top - container.getBoundingClientRect().top;
  }, [focusedTask, viewport]);

  const settings = useQuery({ queryKey: ["settings"], queryFn: api.settingsGet });
  const { scopeType, scopeId } = context;
  const global = scopeType === "global";
  const chooseLabel = t(global ? "workspaceAgent.choose" : "playground.scopeTargetPlaceholder");
  function chooseScope() {
    if (!global && onChooseTarget) return onChooseTarget();
    revealContext(true);
    // The panel can already be pinned or scrolled down. Focus the actual picker
    // after the compact overlay has mounted and moved focus into the panel.
    requestAnimationFrame(() => {
      const input = courseSearch.current;
      if (!input) return;
      input.scrollIntoView?.({ block: "center" });
      input.focus({ preventScroll: true });
      input.select();
    });
  }
  const supported = global || scopeType === "course" || scopeType === "material" || scopeType === "plan";
  const reader = !drawer && value.reader?.materialId === context.materialId && value.reader ? value.reader : context;
  const courseIds = global ? value.courseIds : scopeType === "course" && scopeId ? [scopeId] : [];
  const materialId = scopeType === "material" ? context.materialId ?? scopeId : value.materialId || null;
  const selector: AgentSelector = {
    courseIds, materialId, planId: scopeType === "plan" ? scopeId : null,
    page: materialId ? reader.page ?? null : null,
    materialRevision: materialId ? reader.materialRevision ?? null : null,
  };
  const selected = supported && !!(courseIds.length || materialId || selector.planId);
  const records = useQuery({
    queryKey: ["workspaceAgentContext", selector], queryFn: () => workspaceAgent.context(selector),
    enabled: selected && !disabled, retry: false, staleTime: 0,
  });
  const data = records.data;
  const selection = materialId && reader.selectionText?.trim()
    ? { text: reader.selectionText, rect: reader.selectionRect } : null;
  const names = new Map(data?.courses.map(course => [course.id, course.title]));
  const scopeName = [context.label, ...courseIds.map(id => names.get(id) ?? id),
    data?.materials.find(m => m.id === materialId)?.title,
    selector.page && t("tutor.pageBadge", { page: selector.page }),
    selection && t("tutor.selectionLabel")].filter(Boolean);
  const model = role ? settings.data?.roles[role] : null;
  const workspace = materialImportQueue(qc).workspace;
  const current = () => workspace.getState().generation === generation && !workspace.getState().restoring;

  async function start(input: AgentStart) {
    if (store.getState().busy || !current()) return;
    store.setState({ busy: true });
    setError("");
    try {
      let id = input.sessionId || store.getState().creatingSessionId;
      if (!id) {
        const session = await api.tutorSessionCreate({
          title: input.userText.slice(0, 80), scopeType, scopeId: scopeId ?? null,
          materialId: scopeType === "material" ? input.materialId : null,
        });
        if (!current()) return;
        id = session.id;
        store.setState({ creatingSessionId: id });
        qc.setQueryData(["tutorSession", id], { session, messages: [] });
      }
      const run = await workspaceAgent.start({ ...input, sessionId: id });
      if (!current()) return;
      syncAgentRun(qc, run);
      store.setState({ request: undefined, creatingSessionId: undefined });
      if (!input.intent && store.getState().text.trim() === input.userText) store.setState({ text: "" });
      if (input.intent) store.setState({ editing: null, plan: undefined, note: undefined, front: "", back: "", mistakeId: "" });
      if (!sessionId) {
        agentDraft(qc, id).setState({ ...store.getState(), busy: false });
        dropAgentDraft(qc, draftId);
        if (active.current) onCreated(id);
      }
      void qc.invalidateQueries({ queryKey: ["tutorSessions"] });
      requestAnimationFrame(jumpToLatest);
    } catch (cause) {
      if (current()) setError(errorText(cause));
    } finally {
      setReview(undefined);
      store.setState({ busy: false });
    }
  }

  async function linkGuide(taskId: string) {
    if (!current()) return;
    try {
      const id = sessionId ?? (await api.tutorSessionCreate({
        title: value.text.trim().slice(0, 80) || t("workspaceAgent.guide"),
        scopeType, scopeId: scopeId ?? null, materialId: scopeType === "material" ? materialId : null,
      })).id;
      if (!current()) return;
      await workspaceAgent.bindGuide(id, taskId);
      if (!current()) return;
      if (!sessionId && active.current) {
        agentDraft(qc,id).setState({...store.getState(), busy:false});
        dropAgentDraft(qc,draftId);
        onCreated(id);
      }
      for (const key of ["workspaceAgentGuides","workspaceAgentSessions","tutorSessions","tasks"]) {
        void qc.invalidateQueries({ queryKey: [key] });
      }
    } catch (cause) {
      if (current()) setError(errorText(cause));
    }
  }

  async function send(text: string, intent: AgentIntent | null, direct = false) {
    if (busy || disabled || !text.trim() || review || !current()) return;
    if (!selected) {
      setError(chooseLabel);
      chooseScope();
      return;
    }
    if (records.isError) return;
    const useModel = !intent && !!role;
    const dirty = noteDirty(materialId);
    if (dirty && (useModel || intent?.kind === "note" || intent?.kind === "addNote")) {
      setError(t("workspaceAgent.dirty"));
      return;
    }
    if (useModel && (!model || !Number.isInteger(+tokens) || +tokens < 1024 || +tokens > 32768
      || (cost && (!Number.isFinite(+cost) || +cost < 0 || +cost > 100)))) {
      setError(t("workspaceAgent.invalidBudget"));
      return;
    }
    const params = {
      ...selector, selection, materialRevision: selector.materialRevision ?? data?.materialRevision ?? null,
      sessionId: sessionId ?? "", userText: text.trim(), intent, modelRole: useModel && role ? role : null,
      ...(useModel && { maxTokens: +tokens, maxCostCny: cost ? +cost : null }),
      directAdd: direct, noteDirty: dirty,
    };
    const signature = JSON.stringify(params);
    const prior = store.getState().request;
    const request = prior?.signature === signature ? prior : { signature, id: crypto.randomUUID() };
    store.setState({ request });
    const input = { ...params, clientRequestId: request.id };
    setError("");
    if (!useModel || !role) return void start(input);
    if (store.getState().busy) return;
    store.setState({ busy: true });
    try {
      const estimate = await workspaceAgent.estimate(role, +tokens);
      if (!active.current || !current()) return;
      if (estimate.model !== model?.model) {
        setError(t("errors.provider_unavailable"));
        void qc.invalidateQueries({ queryKey: ["settings"] });
      } else if (cost && !["local","mock"].includes(estimate.mode) &&
        (estimate.estimatedCostCny == null || estimate.estimatedCostCny > +cost)) {
        setError(t("errors.budget_exceeded") + " " + estimateText(estimate, t));
      } else {
        setReview({ input: { ...input, expectedTarget: estimate.target }, estimate, scope: scopeName.join(" · ") });
      }
    } catch (cause) {
      if (active.current && current()) setError(errorText(cause));
    } finally {
      store.setState({ busy: false });
    }
  }

  return (
    <div className="group/workspace-agent relative flex min-h-0 min-w-0 flex-1 overflow-hidden" ref={panel}>
      <div className="@container/agent flex min-h-0 min-w-0 flex-1 flex-col" inert={overlay}>
        <div className="flex min-w-0 items-center gap-2 border-b border-border/50 px-3 py-2">
          <Badge className="text-primary-text"><ShieldCheck className="mr-1 size-3.5" />{role ? t("workspaceAgent.model") : t("workspaceAgent.offline")}</Badge>
          <span className="min-w-0 flex-1 truncate text-xs text-muted-foreground" title={scopeName.join(" · ")}>
            {[...new Set(scopeName)].join(" · ") || chooseLabel}
          </span>
          {jumpButton && <span className="flex shrink-0 [&>button]:static [&>button]:mb-0 [&>button]:size-7 [&>button]:translate-x-0">
            {jumpButton}
          </span>}
          <Button type="button" ref={toggle} size="icon" variant="ghost" className="size-7 shrink-0" aria-expanded={visible}
            aria-haspopup={compact ? "dialog" : undefined}
            title={t("workspaceAgent.context")} aria-label={t("workspaceAgent.context")} onClick={() => revealContext(!visible)}>
            <PanelRight />
          </Button>
        </div>
        <div className="min-h-0 flex-1 overflow-auto overscroll-contain p-3 @min-[480px]/agent:p-5" ref={viewport} onScroll={handleScroll}>
          <div className="mx-auto flex min-h-full w-full max-w-3xl flex-col gap-5 [overflow-wrap:anywhere]">
            {historyError && <p role="alert" className="text-sm text-destructive">{errorText(historyError)}</p>}
            {sessionId && <AgentGuides sessionId={sessionId}/>}
            {runs.map(run => <AgentCard key={[run.taskId, run.revision, run.phase, run.digest].join(":")} run={run} names={names} />)}
            {!disabled && <div className={cn("space-y-3", !runs.length && !value.editing && "my-auto py-4")}>
              {!runs.length && !value.editing && <>
                <h2 className="ks-prompt-title text-lg">{t("workspaceAgent.welcome")}</h2>
                <p className="text-sm leading-relaxed text-muted-foreground">{t("workspaceAgent.intro")}</p>
              </>}
              {!supported ? <p className="text-sm">{t("workspaceAgent.unsupported")}</p> :
                !selected ? <div className="flex flex-wrap items-center gap-3">
                  <Button size="sm" variant="subtle" onClick={chooseScope}>{chooseLabel}</Button>
                  {global && !compact && <span className="hidden items-center gap-1.5 text-sm text-primary-text group-has-[aside_input[type=search]:focus]/workspace-agent:inline-flex">
                    {t("workspaceAgent.pickInPanel")}<ArrowRight className="size-4" aria-hidden />
                  </span>}
                </div> : records.isError ? <div role="alert" className="text-sm text-destructive">
                  {errorText(records.error)}
                  <Button size="sm" variant="ghost" onClick={() => void records.refetch()}>{t("workspaceAgent.refresh")}</Button>
                </div> : data ? (
                  <AgentTools key={materialId ?? courseIds.join(",")} data={data} selector={{ ...selector, selection }} busy={busy} onGuide={linkGuide}
                    planTitle={scopeType === "plan" ? context.label : undefined}
                    value={value} update={store.setState} send={send} onEdit={() => requestAnimationFrame(jumpToLatest)} />
                ) : <p role="status" className="text-xs">{t("common.loading")}</p>}
            </div>}
          </div>
        </div>
        {!disabled && supported && <div data-quick-note-tutor-composer className="relative mx-auto w-full max-w-[51rem] shrink-0 px-3 pt-1 pb-3">
          {error && <p className="mb-2 max-h-20 overflow-auto text-xs text-destructive [overflow-wrap:anywhere]" role="alert">{error}</p>}
          {role && <div className="mb-1.5 flex flex-wrap items-end gap-2 px-1 text-xs text-muted-foreground">
            <label className="min-w-0 flex-1">{t("workspaceAgent.tokens")}
              <Input type="number" required min="1024" max="32768" className="h-7" value={tokens} onChange={e => setTokens(e.target.value)} />
            </label>
            <label className="min-w-0 flex-1">{t("workspaceAgent.cost")}
              <Input type="number" min="0" max="100" step="any" className="h-7" placeholder={t("workspaceAgent.noCap")}
                value={cost} onChange={e => setCost(e.target.value)} />
            </label>
          </div>}
          <TutorComposer field={composer} input={value.text} onInput={text => store.setState({ text })}
            placeholder={t(role ? "workspaceAgent.prompt" : "workspaceAgent.localPrompt")}
            hasModel streaming={false} submitting={busy} onSend={() => send(value.text, null)} onCancel={() => {}}
            modelPicker={
              <Select variant="inline" className="h-8 min-w-0 max-w-full truncate rounded-lg bg-muted/50 px-2 text-xs"
                aria-label={t("workspaceAgent.engine")} value={role} onChange={e => setRole(e.target.value as ModelRole | "")}>
                <option value="">{t("workspaceAgent.offline")}</option>
                {roles.map(r => {
                  const ref = settings.data?.roles[r];
                  return ref && <option value={r} key={r}>{t("settings.models.role." + r)} · {ref.model}</option>;
                })}
              </Select>
            } />
        </div>}
      </div>
      {overlay && <div className="absolute inset-0 z-10 bg-foreground/10" aria-hidden onClick={() => revealContext(false)} />}
      {visible && <aside ref={aside} role={overlay ? "dialog" : undefined} tabIndex={-1} aria-label={t("workspaceAgent.context")}
        className={cn("w-[17rem] max-w-full shrink-0 overflow-y-auto overscroll-contain border-l border-border/60 outline-none",
          overlay ? "absolute inset-y-0 right-0 z-20 bg-sidebar shadow-xl" : "ks-glass-sidebar-right")}
        onKeyDown={e => {
          if (e.defaultPrevented || e.nativeEvent.isComposing || e.keyCode === 229) return;
          if (e.key === "Escape") { e.stopPropagation(); revealContext(false); }
          if (!overlay || e.key !== "Tab") return;
          // Collapsed preferences and the custom select's internal button are outside the tab order.
          const controls = [...e.currentTarget.querySelectorAll<HTMLElement>("button:enabled,input:enabled,select:enabled,summary")]
            .filter(el => !el.closest("details:not([open]) > :not(summary), select button"));
          const first = controls[0];
          const last = controls.at(-1);
          if (e.target === (e.shiftKey ? first : last) || e.target === e.currentTarget) {
            e.preventDefault();
            (e.shiftKey ? last : first)?.focus();
          }
        }}>
        <AgentContextPanel global={global} drawer={drawer} selector={{ ...selector, selection }} data={data}
          courseSearch={courseSearch} overlay={overlay}
          canChooseMaterial={courseIds.length === 1 && (global || scopeType === "course")}
          onClose={() => revealContext(false)}
          onRefresh={() => {
            if (selected) void records.refetch();
            if (global) void qc.invalidateQueries({ queryKey: ["courses"] });
          }}
          onSelect={(ids, material) => {
            store.setState({ courseIds: ids, materialId: material, plan: undefined, note: undefined,
              editing: null, front: "", back: "", mistakeId: "" });
            setError("");
          }}
        />
      </aside>}
      <ConfirmModal isOpen={!!review} title={t("workspaceAgent.modelConfirm")}
        description={review ? t("workspaceAgent.modelDisclosure", {
          model: review.estimate.model, scope: review.scope, tokens: review.estimate.maxTokens,
          cost: review.input.maxCostCny == null ? t("workspaceAgent.noCap") : "¥" + review.input.maxCostCny,
        }) + " " + estimateText(review.estimate, t) : ""}
        variant="default" isPending={busy} confirmLabel={t("common.send")}
        onCancel={() => setReview(undefined)} onConfirm={() => { if (review) void start(review.input); }} />
    </div>
  );
}
