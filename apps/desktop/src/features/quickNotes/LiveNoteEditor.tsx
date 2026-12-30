import { useLayoutEffect, useRef, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { defaultKeymap, history, historyKeymap, isolateHistory, redo } from "@codemirror/commands";
import { deleteMarkupBackward, insertNewlineContinueMarkupCommand } from "@codemirror/lang-markdown";
import { Annotation, EditorState, Transaction } from "@codemirror/state";
import { EditorView, keymap, placeholder } from "@codemirror/view";
import type { QuickNoteRef } from "@/lib/quickNotesIpc";
import type { NoteSession, NoteState } from "./noteSession";
import { deleteInlineChar, finishFormula, noteMarkup, refreshNoteMarkup } from "./noteMarkup";

type Format = "bold" | "list" | "math";

export interface PaperEditor {
  focus(): void;
  format(kind: Format): void;
  insert(text: string, source: QuickNoteRef): boolean;
}

interface Props {
  session: NoteSession;
  state: NoteState;
  control: RefObject<PaperEditor | null>;
  onJump: (source: QuickNoteRef) => void;
  onLimit: () => void;
  focusRef?: { id: string };
  onFocused?: () => void;
}

const sourceInserted = Annotation.define<QuickNoteRef>();
const fromSession = Annotation.define<boolean>();

function format(view: EditorView, kind: Format) {
  const { doc, selection } = view.state;
  const { from, to } = selection.main;
  if (kind === "list") {
    const start = doc.lineAt(from), end = doc.lineAt(to);
    const lines = doc.sliceString(start.from, end.to).split("\n");
    const remove = lines.every(text => /^[-+*] /.test(text));
    const insert = lines.map(text => remove ? text.slice(2) : "- " + text).join("\n");
    view.dispatch({
      changes: { from: start.from, to: end.to, insert },
      selection: { anchor: start.from + insert.length }, scrollIntoView: true,
    });
  } else {
    const marker = kind === "bold" ? "**" : "$";
    const size = marker.length;
    const wrapped = from >= size && doc.sliceString(from - size, from) === marker &&
      doc.sliceString(to, to + size) === marker;
    const content = doc.sliceString(from, to);
    const diff = wrapped ? -size : size;
    view.dispatch({
      changes: wrapped ? { from: from - size, to: to + size, insert: content }
        : { from, to, insert: marker + content + marker },
      selection: { anchor: from + diff, head: to + diff }, scrollIntoView: true,
    });
  }
  view.focus();
  return true;
}

export default function LiveNoteEditor({ session, state, control, onJump, onLimit, focusRef, onFocused }: Props) {
  const { t } = useTranslation();
  const client = useQueryClient();
  const host = useRef<HTMLDivElement>(null);
  const editor = useRef<EditorView | null>(null);
  const callbacks = useRef({ onJump, onLimit });
  useLayoutEffect(() => { callbacks.current = { onJump, onLimit }; });

  useLayoutEffect(() => {
    let hasCaret = false;
    const view = new EditorView({
      parent: host.current!,
      doc: session.links.compact(session.state.getState().bodyMarkdown),
      extensions: [
        EditorView.contentAttributes.of({
          "aria-label": t("quickNotes.body"), "aria-multiline": "true", "data-testid": "quick-note-editor",
          "data-quick-note-editor": "", spellcheck: "false",
        }),
        EditorView.lineWrapping,
        placeholder(t("quickNotes.placeholder")),
        noteMarkup(session, { client, t, jump: item => callbacks.current.onJump(item) }),
        history(),
        // WebView2 can send lowercase "z" with Shift. Resolve it before the
        // ordinary keymap tries Mod-z and consumes a second undo step.
        EditorView.domEventHandlers({
          keydown(event, view) {
            if (event.isComposing || view.composing || event.altKey || !event.shiftKey ||
                !(event.ctrlKey || event.metaKey) || event.key.toLowerCase() !== "z") return false;
            redo(view);
            return true;
          },
        }),
        keymap.of([
          { key: "Mod-b", run: view => format(view, "bold") },
          { key: "Mod-s", run: () => { void session.flush(); return true; } },
          { key: "Escape", run: finishFormula },
          { key: "Enter", run: finishFormula },
          { key: "Enter", run: insertNewlineContinueMarkupCommand({ nonTightLists: false }) },
          { key: "Backspace", run: deleteMarkupBackward },
          { key: "Backspace", run: view => deleteInlineChar(view, false) },
          { key: "Delete", run: view => deleteInlineChar(view, true) },
          ...historyKeymap, ...defaultKeymap,
        ]),
        EditorState.changeFilter.of(tr => {
          if (!tr.docChanged || tr.annotation(fromSession)) return true;
          if (session.links.expand(tr.newDoc.toString()).length <= 1_000_000) return true;
          queueMicrotask(() => callbacks.current.onLimit());
          return false;
        }),
        EditorView.updateListener.of(update => {
          if (update.view.hasFocus || update.selectionSet) hasCaret = true;
          if (!update.docChanged || update.transactions.some(tr => tr.annotation(fromSession))) return;
          const source = update.transactions.find(tr => tr.annotation(sourceInserted))?.annotation(sourceInserted);
          session.edit({ bodyMarkdown: session.links.expand(update.state.doc.toString()) }, source);
        }),
      ],
    });
    editor.current = view;
    control.current = {
      focus: () => view.focus(),
      format: kind => format(view, kind),
      insert(text, source) {
        const current = view.state.doc.toString();
        if (session.links.expand(current) !== session.state.getState().bodyMarkdown) return false;
        const at = source.kind === "page" && hasCaret
          ? session.links.insertionPoint(current, view.state.selection.main.to) : current.length;
        const insert = session.links.compact(text, current);
        // History maps the starting selection through a redo. Collapse it first so
        // a subsequent Backspace removes the reference, never the quoted text.
        if (!view.state.selection.main.empty || at !== view.state.selection.main.head) {
          view.dispatch({ selection: { anchor: at } });
        }
        view.dispatch({
          changes: { from: at, insert }, selection: { anchor: at + insert.length },
          annotations: [sourceInserted.of(source), isolateHistory.of("full")], scrollIntoView: true,
        });
        if (!host.current?.closest("[hidden]")) view.focus();
        return true;
      },
    };
    return () => {
      control.current = null;
      editor.current = null;
      view.destroy();
    };
  }, [session, control, client, t]);

  // Only external changes (cold insertion or loading a newer revision) replace text.
  // An autosave, a color change or a page turn must not reset selection or history.
  useLayoutEffect(() => {
    const view = editor.current;
    if (!view || session.links.expand(view.state.doc.toString()) === state.bodyMarkdown) return;
    view.dispatch({
      changes: { from: 0, to: view.state.doc.length, insert: session.links.compact(state.bodyMarkdown) },
      annotations: [fromSession.of(true), Transaction.addToHistory.of(false)],
    });
  }, [session, state.bodyMarkdown]);

  useLayoutEffect(() => {
    editor.current?.dispatch({ effects: refreshNoteMarkup.of() });
  }, [state.note?.refs, state.pending.length]);

  useLayoutEffect(() => {
    const view = editor.current;
    if (!view || !focusRef) return;
    for (const ref of session.links.references(view.state.doc.toString())) {
      if (ref.id !== focusRef.id) continue;
      view.dispatch({ selection: { anchor: ref.from, head: ref.to }, effects: EditorView.scrollIntoView(ref.from, { y: "center" }) });
      view.focus();
      break;
    }
    onFocused?.();
  }, [focusRef, onFocused, session]);

  return <div ref={host} className="ks-note-editor h-full" />;
}
