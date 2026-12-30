import { useStudyArea } from "@/features/studyCapture/areas";
import { lazy, Suspense, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { ArchiveRestore, Bold, Camera, Check, Copy, Eye, List, NotebookPen, PenLine, Plus, Sigma } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { useErrorText } from "@/lib/errors";
import type { QuickNoteRef } from "@/lib/quickNotesIpc";
import type { PaperEditor } from "./LiveNoteEditor";
import { NotePreview } from "./NotePreview";
import type { NoteSession, NoteState } from "./noteSession";
import { useNoteNavigation } from "./useNoteNavigation";
import type { ReaderSource } from "./noteSources";
import { cn } from "@/lib/utils";

const LiveNoteEditor = lazy(() => import("./LiveNoteEditor"));

interface Props {
  editorRef?: RefObject<PaperEditor | null>;
  session: NoteSession;
  defaultTitle: string;
  reader?: ReaderSource;
  onCapture?: () => void;
  onReference?: () => void;
  focusRef?: { id: string };
  onFocused?: () => void;
  message?: string;
  onRefresh?: () => void;
}

function Tool({ title, children, onClick, id, edit }: {
  title: string; children: ReactNode; onClick: () => void; id?: string; edit?: boolean;
}) {
  return (
    <button type="button" title={title} aria-label={title} data-testid={id} data-quick-note-edit={edit || undefined}
      className="inline-flex h-7 min-w-7 shrink-0 items-center justify-center gap-1 rounded-md px-1.5 text-xs text-foreground/80 hover:bg-foreground/8 hover:text-foreground [&_svg]:size-[15px]"
      onMouseDown={e => e.preventDefault()} onClick={onClick}>{children}</button>
  );
}

export function QuickNoteEditor(props: Props) {
  const { session, defaultTitle } = props;
  const { t } = useTranslation();
  const errorText = useErrorText();
  const state = useStore(session.state);
  useEffect(() => { void session.load(defaultTitle); }, [session, defaultTitle]);
  useEffect(() => {
    const onBlur = () => { void session.flush(); };
    window.addEventListener("blur", onBlur);
    return () => window.removeEventListener("blur", onBlur);
  }, [session]);

  if (state.status === "initial" || state.status === "loading") {
    return <p className="p-3 text-sm text-muted-foreground">{t("common.loading")}</p>;
  }
  if (state.status === "loadError") {
    return <div role="alert" className="p-3 text-sm">{t("quickNotes.loadError")} {errorText(state.error)}
      <button className="ml-2 text-primary-text" onClick={() => void session.load(defaultTitle)}>{t("quickNotes.retry")}</button></div>;
  }
  return <NoteContent key={session.materialId} {...props} state={state} />;
}

function NoteContent({ session, editorRef, reader, onCapture, onReference, focusRef, onFocused, message, onRefresh, state }: Props & { state: NoteState }) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const openAfterSave = useNoteNavigation(session);
  const { note, status, pending, title, bodyMarkdown, backups } = state;
  const [preview, setPreview] = useState(false);
  const studyArea = useStudyArea(!preview && !note?.deletedAt && status !== "conflict" ? {
    kind: "note", entityId: note?.id, materialId: session.materialId,
  } : null);
  useLayoutEffect(() => {
    if (focusRef) setPreview(false);
  }, [focusRef]);
  const localControl = useRef<PaperEditor | null>(null);
  const control = editorRef ?? localControl;
  const [notice, setNotice] = useState("");
  const [restoring, setRestoring] = useState(false);
  const wasPreview = useRef(preview);
  useLayoutEffect(() => {
    if (wasPreview.current && !preview) control.current?.focus();
    wasPreview.current = preview;
  }, [control, preview]);

  async function jump(ref: QuickNoteRef) {
    const { sourceMaterialId: id, pageStart: page } = ref;
    if (!page || !id || (reader && id === reader.materialId && page > reader.pageCount)) {
      setNotice(t("quickNotes.changed"));
      return;
    }
    if (reader && reader.materialId === id) reader.jump(page);
    else await openAfterSave(`/reader/${encodeURIComponent(id)}?page=${page}`,
      reader ? { kind: "reader", page: reader.page } : { kind: "note", refId: ref.id });
  }

  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      setNotice(t("quickNotes.copied"));
    } catch { setNotice(t("quickNotes.copyFailed")); }
  };

  const failure = status === "error" || status === "conflict";
  const actions = failure && (
    <div role="alert" className="max-h-24 overflow-auto px-3 py-1 text-xs text-destructive">
      <span title={state.error ? errorText(state.error) : undefined}>
        {status !== "conflict" && !title.trim() ? t("quickNotes.needTitle") : t(`quickNotes.${status}`)}
        {state.recoveryFailed && t("quickNotes.recoveryFailed")}
      </span>
      <button type="button" className="ml-2 text-primary-text" onClick={() => void (status === "conflict" ? session.loadLatest() : session.flush())}>
        {t(status === "conflict" ? "quickNotes.loadLatest" : "quickNotes.retry")}
      </button>
      <button type="button" className="ml-2 text-primary-text" onClick={() => void copy(bodyMarkdown)}>{t("quickNotes.copy")}</button>
    </div>
  );
  const drafts = backups.length > 0 && (
    <details className="max-h-28 overflow-auto px-3 text-xs text-muted-foreground">
      <summary className="cursor-pointer py-1">{t("quickNotes.backup")}</summary>
      {backups.map((draft, index) => <div key={index} className="break-words border-t py-1">
        <strong>{draft.title}</strong>
        <Tool title={t("quickNotes.copy")} onClick={() => void copy(draft.bodyMarkdown)}><Copy /></Tool>
        <p className="whitespace-pre-wrap">{draft.bodyMarkdown}</p>
      </div>)}
    </details>
  );
  if (note?.deletedAt) {
    return <div className="min-h-0 overflow-auto p-4 text-sm">
      {t("quickNotes.trashed")}
      {status !== "conflict" && <button disabled={restoring}
        className="ml-2 inline-flex items-center gap-1 text-primary-text disabled:opacity-50"
        onClick={async () => {
          setRestoring(true);
          setNotice("");
          try { if (await session.setDeleted(false)) onRefresh?.(); }
          catch (error) { setNotice(errorText(error)); }
          finally { setRestoring(false); }
        }}>
        <ArchiveRestore className="size-3.5" />{t("quickNotes.restore")}
      </button>}
      {actions}
      {notice && <p role="status">{notice}</p>}
      {drafts}
      <h2 className="my-3 break-words font-semibold">{title}</h2>
      <p className="whitespace-pre-wrap break-words text-muted-foreground">{bodyMarkdown}</p>
    </div>;
  }
  const sourceStatus = note?.sourceStatus;
  return (
    <div data-study-area={studyArea} className="flex h-full min-h-0 flex-1 flex-col text-foreground"
      onBlur={e => { if (!e.currentTarget.contains(e.relatedTarget)) void session.flush(); }}>
      <div className="flex items-center gap-1 pb-1 pl-4 pr-2 pt-2">
        <input aria-label={t("quickNotes.title")} title={title} value={title} maxLength={200}
          placeholder={t("quickNotes.title")} data-testid="quick-note-title-input"
          className="min-w-0 flex-1 truncate bg-transparent py-1 text-base font-semibold outline-none focus:underline focus:decoration-current/25 focus:underline-offset-4"
          onChange={e => session.edit({ title: e.target.value })} />
        {reader && <Tool title={t("quickNotes.reference")} onClick={() => onReference?.()} id="quick-note-reference">
          <Plus />{t(reader.slides ? "quickNotes.slide" : "quickNotes.page", { page: reader.page })}
        </Tool>}
        <Tool title={t(preview ? "quickNotes.edit" : "quickNotes.preview")} id="quick-note-preview-toggle" edit={preview}
          onClick={() => setPreview(!preview)}>{preview ? <PenLine /> : <Eye />}</Tool>
      </div>
      {sourceStatus && sourceStatus !== "available" && (
        <p className="px-3 pt-1 text-xs text-amber-700 dark:text-amber-300">{t(`quickNotes.${sourceStatus}`)}</p>
      )}
      {state.titleDraft && <div className="flex items-center gap-2 px-4 py-1 text-xs text-muted-foreground">
        <span role="status">{t(state.recoveryFailed ? "quickNotes.titleTemporary" : "quickNotes.titleDraft")}</span>
        <button type="button" className="shrink-0 text-primary-text" onClick={() => session.discardTitle()}>
          {t("quickNotes.discardTitle")}
        </button>
      </div>}
      {drafts}
      <div className="min-h-0 flex-1">
        <div hidden={preview} className="h-full">
          <Suspense fallback={<p className="px-4 text-sm text-muted-foreground">{t("common.loading")}</p>}>
            <LiveNoteEditor session={session} state={state} control={control} onJump={ref => void jump(ref)}
              focusRef={preview ? undefined : focusRef} onFocused={onFocused}
              onLimit={() => setNotice(t("quickNotes.tooLong"))} />
          </Suspense>
        </div>
        {preview && <NotePreview body={bodyMarkdown} refs={[...note?.refs ?? [], ...pending]} noteId={note?.id} onJump={ref => void jump(ref)} />}
      </div>
      {(notice || message) && <button className="px-3 py-1 text-left text-xs text-primary-text" onClick={() => setNotice("")}>{message || notice}</button>}
      {actions}
      <div className={cn("ks-note-footer flex h-9 shrink-0 items-center gap-0.5 px-2", reader && "pr-5")}>
        {onCapture && <Tool title={t("quickNotes.capture")} id="quick-note-capture" onClick={onCapture}><Camera /></Tool>}
        {reader && <Tool title={t("learningSpace.tabs.notes")}
          onClick={() => void openAfterSave("/notes?material=" + encodeURIComponent(reader.materialId),
            { kind: "reader", page: reader.page })}><NotebookPen /></Tool>}
        {!preview && <div className="ks-note-format flex items-center gap-0.5">
          <Tool title={t("quickNotes.bold")} onClick={() => control.current?.format("bold")}><Bold /></Tool>
          <Tool title={t("quickNotes.list")} onClick={() => control.current?.format("list")}><List /></Tool>
          <Tool title={t("quickNotes.math")} onClick={() => control.current?.format("math")}><Sigma /></Tool>
        </div>}
        <span role="status" className="ml-auto inline-flex min-w-0 items-center gap-1 truncate px-1 text-[11px] text-muted-foreground">
          {status === "saved" && <Check className="size-3.5" />}
          {failure ? t("quickNotes.dirty") : t(`quickNotes.${status}`)}
        </span>
      </div>
    </div>
  );
}
