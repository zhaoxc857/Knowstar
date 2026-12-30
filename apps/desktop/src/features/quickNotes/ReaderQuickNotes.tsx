import { useCallback, useEffect, useImperativeHandle, useRef, useState, type Ref, type RefObject } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { NotebookPen, Pin } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { PageConnections } from "@/features/reader/PageConnections";
import { PinnedFigure } from "@/features/reader/PinnedFigure";
import { figureApi } from "@/lib/figureIpc";
import { invalidateAfterFlashcardCreate } from "@/lib/learningCacheSync";
import type { QuickNoteRef } from "@/lib/quickNotesIpc";
import { useNoteSession, unsaved } from "./noteSession";
import { referenceMarkdown, selectedAnswer, type ReaderSource } from "./noteSources";
import { QuickNoteHost, QuickNoteToggle } from "./QuickNoteHost";
import { useQuickNoteWindow } from "./quickNoteWindow";
import type { PaperEditor } from "./LiveNoteEditor";
import { QuickNoteEditor } from "./QuickNoteEditor";
import { PageCapture } from "./PageCapture";

export type AddQuote = (text: string, range: { pageStart: number; pageEnd: number } | null) => void;

function AnswerSelection({ add }: { add: (ref: QuickNoteRef) => void }) {
  const { t } = useTranslation();
  const [selection, setSelection] = useState<{ item: QuickNoteRef; top: number; left: number }>();
  useEffect(() => {
    const read = () => {
      const sel = window.getSelection();
      const item = sel && selectedAnswer(sel);
      if (!sel || !item) return setSelection(undefined);
      const rect = sel.getRangeAt(0).getBoundingClientRect();
      setSelection({ item, top: Math.max(4, rect.top - 40), left: Math.min(innerWidth - 150, Math.max(4, rect.left)) });
    };
    const hide = () => setSelection(undefined);
    const key = (e: KeyboardEvent) => {
      if (e.key === "Escape") hide();
      else if (e.shiftKey) read();
    };
    document.addEventListener("mouseup", read);
    document.addEventListener("keydown", hide);
    document.addEventListener("keyup", key);
    document.addEventListener("scroll", hide, true);
    return () => {
      document.removeEventListener("mouseup", read);
      document.removeEventListener("keydown", hide);
      document.removeEventListener("keyup", key);
      document.removeEventListener("scroll", hide, true);
    };
  }, []);
  if (!selection) return null;
  return createPortal(
    <button type="button" data-testid="quick-note-answer"
      className="fixed z-50 inline-flex items-center gap-1 rounded-lg border bg-background px-3 py-2 text-xs text-primary-text shadow-md"
      style={{ top: selection.top, left: selection.left }}
      onMouseDown={e => e.preventDefault()} onClick={() => { add(selection.item); setSelection(undefined); }}>
      <NotebookPen className="size-3.5" />{t("quickNotes.add")}
    </button>, document.body);
}

export function ReaderQuickNotes({ reader, region, canCapture, addQuote, sourceHash }: {
  reader: ReaderSource;
  sourceHash?: string;
  region: RefObject<HTMLElement | null>;
  canCapture: boolean;
  addQuote: Ref<AddQuote>;
}) {
  const { t, i18n } = useTranslation();
  const zh = i18n.language.startsWith("zh");
  const qc = useQueryClient();
  const session = useNoteSession(reader.materialId);
  const dirty = useStore(session.state, unsaved);
  const [message, setMessage] = useState("");
  const [capture, setCapture] = useState<{ page: number; kind: "note" | "pin" }>();
  const [pinned, setPinned] = useState<QuickNoteRef>();
  const [focusRef, setFocusRef] = useState<{ id: string }>();
  const [pinError, setPinError] = useState(false);
  const pinLabel = pinned ? (zh ? "已钉住，关闭浮窗后可重新框选" : "Close the pinned image to select another")
    : (zh ? "框选并钉住截图" : "Pin part of this page");
  const [unknownQuote, setUnknownQuote] = useState("");
  const [pageInput, setPageInput] = useState("");
  const defaultTitle = t("quickNotes.defaultTitle", { title: reader.title });
  const lastMessage = useRef<number>(undefined);
  const editor = useRef<PaperEditor | null>(null);

  const notify = useCallback((text: string) => {
    window.clearTimeout(lastMessage.current);
    setMessage(text);
    lastMessage.current = window.setTimeout(() => setMessage(""), 3500);
  }, []);
  useEffect(() => () => window.clearTimeout(lastMessage.current), []);

  const insert = useCallback(async (ref: QuickNoteRef) => {
    useQuickNoteWindow.getState().open();
    if (ref.kind === "quote" || ref.kind === "tutor") window.getSelection()?.removeAllRanges();
    await session.load(defaultTitle);
    const { bodyMarkdown, note, status } = session.state.getState();
    if (status === "loadError" || note?.deletedAt) return;
    const ai = ref.kind === "tutor";
    const page = ref.pageStart === ref.pageEnd || !ref.pageEnd ? ref.pageStart : `${ref.pageStart}–${ref.pageEnd}`;
    const label = ai ? t("quickNotes.aiSource") : t(reader.slides ? "quickNotes.slide" : "quickNotes.page", { page });
    const snapshot = ai ? ref : { ...ref, sourceMaterialId: reader.materialId, sourceTitleSnapshot: reader.title };
    const text = referenceMarkdown(snapshot, label);
    if (bodyMarkdown.length + text.length > 1000000 || (ref.quoteSnapshot?.length ?? 0) > 100000) {
      notify(t("quickNotes.tooLong"));
      return;
    }
    // When opening a cold note the editor may not have mounted yet.
    if (!editor.current?.insert(text, snapshot)) session.edit({ bodyMarkdown: bodyMarkdown + text }, snapshot);
    if (editor.current) notify(t("quickNotes.inserted", { label }));
  }, [defaultTitle, notify, reader.materialId, reader.slides, reader.title, session, t]);

  useImperativeHandle(addQuote, () => (text, range) => {
    if (!range) {
      setPageInput("");
      setUnknownQuote(text);
      useQuickNoteWindow.getState().open();
      window.getSelection()?.removeAllRanges();
    } else {
      void insert({ id: crypto.randomUUID(), kind: "quote", quoteSnapshot: text, ...range });
    }
  }, [insert]);

  const finish = useCallback((result?: QuickNoteRef, error?: boolean) => {
    setCapture(undefined);
    if (capture?.kind === "pin") {
      if (result) setPinned(result);
      setPinError(!!error);
      return;
    }
    useQuickNoteWindow.getState().open();
    if (error) notify(t("quickNotes.captureError"));
    if (result) void insert(result);
  }, [capture, insert, notify, t]);

  useEffect(() => {
    if (capture && capture.page !== reader.page) finish();
  }, [capture, reader.page, finish]);

  return <>
    {(canCapture || pinned) && <Button type="button" size="sm" data-testid="reader-pin"
      title={pinLabel} aria-label={pinLabel} aria-pressed={!!pinned || capture?.kind === "pin"}
      variant={pinned || capture?.kind === "pin" ? "subtle" : "ghost"} disabled={!!capture || !!pinned}
      className="shrink-0 gap-1 disabled:opacity-100"
      onClick={() => { setPinError(false); setCapture({ page: reader.page, kind: "pin" }); }}>
      <Pin /><span className="hidden @min-[760px]/reader:inline">{zh ? "钉图" : "Pin"}</span>
    </Button>}
    {sourceHash && <PageConnections session={session} page={reader.page} study={reader.study} sourceHash={sourceHash} defaultTitle={defaultTitle}
      openNote={id => { setFocusRef({ id }); useQuickNoteWindow.getState().open(); }} />}
    <QuickNoteToggle dirty={dirty} />
    <AnswerSelection add={insert} />
    {pinError && <div role="alert" className="absolute right-2 top-full z-30 mt-2 rounded-lg border bg-background p-3 text-xs shadow-md">
      {t("quickNotes.captureError")}
      <button type="button" onClick={() => setPinError(false)} className="ml-2 text-primary-text">{zh ? "关闭" : "Close"}</button>
    </div>}
    {capture?.page === reader.page && <PageCapture region={region} page={capture.page} finish={finish} />}
    {pinned && <PinnedFigure capture={pinned} onJump={() => reader.jump(pinned.pageStart!)} onClose={() => setPinned(undefined)}
      onSave={sourceHash ? async (masks, answers = masks.map(() => "")) => {
        await figureApi.save({
          materialId: reader.materialId, source: { page: pinned.pageStart!, sourceHash },
          crop: pinned.rect!, pngBase64: pinned.pngBase64!, masks, answers,
        });
        await invalidateAfterFlashcardCreate(qc);
      } : undefined} />}
    <QuickNoteHost materialId={reader.materialId} onMinimize={() => void session.flush()}>
      <div className="flex h-full min-h-0 flex-col">
        {unknownQuote && <form className="flex items-center gap-1 p-2 text-xs" onSubmit={e => {
          e.preventDefault();
          void insert({ id: crypto.randomUUID(), kind: "quote", quoteSnapshot: unknownQuote,
            pageStart: Number(pageInput), pageEnd: Number(pageInput) });
          setUnknownQuote("");
        }}>
          <label>{t("quickNotes.pickPage")} <input type="number" min={1} max={reader.pageCount} required
            className="w-14 rounded border p-1" value={pageInput} onChange={e => setPageInput(e.target.value)} /></label>
          <button type="submit" className="text-primary-text">{t("quickNotes.add")}</button>
          <button type="button" onClick={() => setUnknownQuote("")}>{t("common.cancel")}</button>
        </form>}
        <QuickNoteEditor editorRef={editor} session={session} defaultTitle={defaultTitle} reader={reader} message={message}
          focusRef={focusRef} onFocused={() => setFocusRef(undefined)}
          onReference={() => void insert({ id: crypto.randomUUID(), kind: "page", pageStart: reader.page, pageEnd: reader.page })}
          onCapture={canCapture && !capture ? () => { setCapture({ page: reader.page, kind: "note" }); useQuickNoteWindow.getState().minimize(); } : undefined} />
      </div>
    </QuickNoteHost>
  </>;
}
