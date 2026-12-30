import { useCallback, useEffect, useState } from "react";
import { DocExcerpt } from "@/components/DocExcerpt";
import { Check, ListOrdered, Pause, Pencil, Play, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import type { TutorSendInput, TutorSendResult } from "@/lib/ipc";
import type { TutorResendContext } from "./TutorChatPane";
import { studyPrefix } from "./tutorCommands";
import type { tutorDraft } from "./tutorDrafts";
import type { PendingTutorTurn } from "./useTutorStream";

export interface FollowUps {
  buildInput: (sessionId: string, text: string, targetPage?: number, resend?: TutorResendContext) => TutorSendInput;
  send: (input: TutorSendInput, run: symbol) => Promise<TutorSendResult | null>;
}

type Draft = ReturnType<typeof tutorDraft>;

export function enqueueFollowUp(draft: Draft, input: TutorSendInput, run: symbol) {
  draft.setState(({ queue, queueAfter }) => ({
    queue: [...queue, input],
    queueAfter: queue.length ? queueAfter : run,
    input: "",
    recalled: null,
  }));
}

interface Props {
  draft: Draft;
  sessionId: string;
  pending: PendingTutorTurn | null;
  streaming: boolean;
  blocked: boolean;
  send: FollowUps["send"];
}

export function TutorFollowUps({ draft, sessionId, pending, streaming, blocked, send }: Props) {
  const { t } = useTranslation();
  const { queue, queueAfter, queueSending } = useStore(draft);
  const [editor, setEdit] = useState<{ item: TutorSendInput; text: string } | null>(null);
  const edit = editor && queue.includes(editor.item) ? editor : null;
  const run = pending?.sessionId === sessionId ? pending.run : undefined;
  const active = !!run && queueAfter === run;

  // The other tutor surface may share the draft, but it cannot advance this run.
  // Leaving the conversation keeps its questions and revokes automatic delivery.
  useEffect(() => () => {
    if (run && draft.getState().queueAfter === run) draft.setState({ queueAfter: null });
  }, [draft, run]);

  const dispatch = useCallback(async (after: symbol | null) => {
    const state = draft.getState();
    const head = state.queue[0];
    if (!head || head.sessionId !== sessionId || state.queueSending || state.queueAfter !== after) return;
    const next = Symbol();
    draft.setState({ queueSending: true, queueAfter: next });
    let accepted = false;
    try {
      accepted = !!(await send(head, next));
    } finally {
      // Keep the question until IPC accepted it. A validation failure is recoverable.
      draft.setState(({ queue, queueAfter }) => ({
        queue: accepted ? queue.filter(item => item !== head) : queue,
        queueSending: false,
        queueAfter: accepted && queue.length > 1 ? queueAfter : null,
      }));
    }
  }, [draft, send, sessionId]);

  useEffect(() => {
    if (!active || queueSending || !pending?.done || streaming) return;
    if (pending.stopped || pending.stopping || pending.error || !pending.assistantContent.trim()) {
      draft.setState({ queueAfter: null });
    } else if (!blocked) {
      void dispatch(queueAfter);
    }
  }, [active, blocked, dispatch, draft, pending, queueAfter, queueSending, streaming]);

  if (!queue.length) return null;
  const pause = () => draft.setState({ queueAfter: null });
  const resume = () => {
    if (streaming && run) draft.setState({ queueAfter: run });
    else if (!streaming) void dispatch(null);
  };
  const save = () => {
    if (!edit?.text.trim()) return;
    draft.setState(({ queue }) => ({
      queue: queue.map(item => item === edit.item ? {
        ...item,
        content: edit.text.trim(),
        ...(studyPrefix(edit.text) ? { targetPage: undefined } : {}),
      } : item),
    }));
    setEdit(null);
  };
  const button = "inline-flex size-6 shrink-0 items-center justify-center rounded-md hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40 [&_svg]:size-3.5";
  return (
    <section className="mb-1.5 rounded-xl border bg-muted/30 px-2.5 py-1.5 text-xs" aria-label={t("tutor.queue.label")}>
      <div className="flex items-center gap-1.5 text-muted-foreground">
        <ListOrdered className="size-3.5" aria-hidden />
        <span role="status" className="min-w-0 flex-1">
          {t(queueSending ? "tutor.queue.sending" : queueAfter ? "tutor.queue.waiting" : "tutor.queue.paused", { count: queue.length })}
        </span>
        <button type="button" className={button} onClick={queueAfter ? pause : resume}
          data-testid={queueAfter ? "tutor-queue-pause" : "tutor-queue-resume"}
          disabled={queueSending || !!edit || (!queueAfter && blocked)}
          title={t(queueAfter ? "tutor.queue.pause" : "tutor.queue.resume")}
          aria-label={t(queueAfter ? "tutor.queue.pause" : "tutor.queue.resume")}>
          {queueAfter ? <Pause /> : <Play />}
        </button>
      </div>
      <ol className="max-h-[min(8rem,18vh)] overflow-y-auto overscroll-contain">
        {queue.map((item, index) => {
          const info = [item.modelId, ...(item.addonSkillIds ?? []),
            item.smartSkillMode && !studyPrefix(item.content) && t("tutor.smartSkillMode"),
            item.contextSnippet].filter(Boolean).join(" · ");
          return (
            <li key={index} data-testid="tutor-queued-item" className="flex items-center gap-1 py-0.5">
              <span className="min-w-4 text-center tabular-nums text-muted-foreground">{index + 1}</span>
              {edit?.item === item ? (
                <>
                  <textarea autoFocus rows={2} className="min-w-0 flex-1 resize-none rounded-md border bg-background p-1.5"
                    value={edit.text} aria-label={t("tutor.queue.edit")} data-testid="tutor-queue-editor"
                    onChange={event => setEdit({ item, text: event.target.value })}
                    onKeyDown={event => {
                      if (event.key === "Escape") event.stopPropagation();
                      if (event.nativeEvent.isComposing || event.keyCode === 229) return;
                      if (event.key === "Escape") setEdit(null);
                      if (event.key === "Enter" && !event.shiftKey) {
                        event.preventDefault();
                        save();
                      }
                    }} />
                  <button type="button" className={button} onClick={save} disabled={!edit.text.trim()}
                    aria-label={t("common.save")} title={t("common.save")}><Check /></button>
                  <button type="button" className={button} onClick={() => setEdit(null)}
                    aria-label={t("common.cancel")} title={t("common.cancel")}><X /></button>
                </>
              ) : (
                <>
                  <span className="min-w-0 flex-1" title={[item.content, info].filter(Boolean).join("\n")}>
                    <span className="block truncate"><DocExcerpt text={item.content} /></span>
                    {info && <span className="block truncate text-[11px] text-muted-foreground">{info}</span>}
                  </span>
                  <button type="button" className={button} disabled={queueSending || !!edit}
                    data-testid="tutor-queue-edit" title={t("tutor.queue.edit")} aria-label={t("tutor.queue.edit")}
                    onClick={() => { pause(); setEdit({ item, text: item.content }); }}><Pencil /></button>
                  <button type="button" className={button} disabled={queueSending}
                    data-testid="tutor-queue-remove" title={t("tutor.queue.remove")} aria-label={t("tutor.queue.remove")}
                    onClick={() => draft.setState(({ queue, queueAfter }) => ({
                      queue: queue.filter(other => other !== item), queueAfter: queue.length > 1 ? queueAfter : null,
                    }))}><X /></button>
                </>
              )}
            </li>
          );
        })}
      </ol>
    </section>
  );
}
