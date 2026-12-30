import { markdown, markdownLanguage } from "@codemirror/lang-markdown";
import { syntaxTree } from "@codemirror/language";
import { EditorSelection, StateEffect, StateField, type EditorState, type Range } from "@codemirror/state";
import { Decoration, EditorView, type WidgetType } from "@codemirror/view";
import { bareScriptEnd } from "@/components/studyMath";
import type { NoteSession } from "./noteSession";
import { CheckWidget, FormulaWidget, LiteralDot, ReferenceWidget, type NoteRendering } from "./noteWidgets";

// Parse math as one Markdown node so escapes, code spans and code fences stay literal.
// The rest of the document is editable text, including styled headings and lists.
const language = markdown({
  base: markdownLanguage,
  addKeymap: false,
  pasteURLAsLink: false,
  completeHTMLTags: false,
  extensions: {
    defineNodes: ["NoteMath", "NoteDisplayMath", "NoteScript"],
    parseInline: [{
      name: "NoteMath",
      parse(cx, next, pos) {
        if (next !== 36) { // No $ delimiter. Capture both scripts before Markdown parses emphasis.
          const end = bareScriptEnd(cx.text, pos - cx.offset);
          return end < 0 || cx.hasOpenLink ? -1 : cx.addElement(cx.elt("NoteScript", pos, end + cx.offset));
        }
        const display = cx.char(pos + 1) === 36;
        const start = pos + (display ? 2 : 1);
        for (let i = start; i < cx.end; i++) {
          const ch = cx.char(i);
          if (ch === 92) { i++; continue; }
          if (!display && ch === 10) return -1;
          if (ch !== 36 || (display && cx.char(i + 1) !== 36)) continue;
          if (i === start) return -1;
          return cx.addElement(cx.elt(display ? "NoteDisplayMath" : "NoteMath", pos, i + (display ? 2 : 1)));
        }
        return -1;
      },
    }],
  },
});

export const refreshNoteMarkup = StateEffect.define<void>();
const focus = StateEffect.define<boolean>();

function formulaAt(state: EditorState) {
  const { from, to } = state.selection.main;
  const node = syntaxTree(state).resolve(from, 1);
  if (node.name === "NoteScript" && to <= node.to && (from > node.from || to > from)) return node;
  return (node.name === "NoteMath" || node.name === "NoteDisplayMath") &&
    from > node.from && to < node.to ? node : null;
}

export function finishFormula(view: EditorView) {
  if (view.composing) return false;
  const formula = formulaAt(view.state);
  if (!formula) return false;
  view.dispatch({ selection: { anchor: formula.to }, scrollIntoView: true });
  return true;
}

const inlineTags = { StrongEmphasis: "strong", Emphasis: "em", Strikethrough: "s", InlineCode: "code" };

// CodeMirror treats each hidden marker as an atomic range. At the edge of
// **text**, delete the visible character, not just the pair of asterisks.
export function deleteInlineChar(view: EditorView, forward: boolean) {
  if (view.composing) return false;
  const tree = syntaxTree(view.state);
  const range = view.state.selection.main;
  let { from, to } = range;
  let handled = false;
  if (range.empty) {
    const side = forward ? 1 : -1;
    let pos = from;
    let token = tree.resolve(pos, side);
    while (token.name.endsWith("Mark") && token.parent && token.parent.name in inlineTags) {
      pos = forward ? token.to : token.from;
      token = tree.resolve(pos, side);
      handled = true;
    }
    if (token.name === "Escape") {
      from = token.from;
      to = token.to;
      handled = true;
    } else {
      if (!handled && !(token.name in inlineTags)) return false;
      const edge = view.moveByChar(EditorSelection.cursor(pos), forward).head;
      if (edge === pos) return handled;
      from = Math.min(pos, edge);
      to = Math.max(pos, edge);
    }
  }
  // Removing the last character or a full selection removes both delimiters.
  let node = tree.resolve(from, 1);
  while (node.parent) {
    if (node.name in inlineTags && node.firstChild && node.lastChild &&
        node.firstChild.to >= from && node.lastChild.from <= to) {
      from = node.from;
      to = Math.max(to, node.to);
      handled = true;
    }
    node = node.parent;
  }
  if (!handled) return false;
  view.dispatch({
    changes: { from, to }, selection: { anchor: from }, scrollIntoView: true,
    userEvent: !range.empty ? "delete.selection" : forward ? "delete.forward" : "delete.backward",
  });
  return true;
}

function renderPaper(state: EditorState, session: NoteSession, context: NoteRendering, active: number) {
  const { doc } = state;
  const marks: Range<Decoration>[] = [];
  const atoms: Range<Decoration>[] = [];
  const replace = (from: number, to: number, widget?: WidgetType) => {
    if (from < to) atoms.push(Decoration.replace({ widget }).range(from, to));
  };
  const line = (from: number, name: string) => {
    marks.push(Decoration.line({ class: "ks-note-" + name }).range(doc.lineAt(from).from));
  };
  const { note, pending } = session.state.getState();
  const index = new Map([...note?.refs ?? [], ...pending].map(item => [item.id, item]));
  if (index.size) {
    for (const ref of session.links.references(doc.toString())) {
      const item = index.get(ref.id);
      if (item) replace(ref.from, ref.to, new ReferenceWidget(item, ref.label, note?.id, context));
    }
  }

  syntaxTree(state).iterate({
    enter({ name, from, to, node }) {
      switch (name) {
        case "NoteScript":
        case "NoteMath":
        case "NoteDisplayMath": {
          if (from === active) {
            marks.push(Decoration.mark({ class: "ks-note-math-edit" }).range(from, to));
          } else {
            const edge = name === "NoteScript" ? 0 : name === "NoteDisplayMath" ? 2 : 1;
            const source = doc.sliceString(from + edge, to - edge);
            replace(from, to, new FormulaWidget(source, edge, context.t("quickNotes.editMath")));
          }
          break;
        }
        case "StrongEmphasis":
        case "Emphasis":
        case "Strikethrough":
        case "InlineCode": {
          marks.push(Decoration.mark({ tagName: inlineTags[name] }).range(from, to));
          break;
        }
        case "EmphasisMark":
        case "StrikethroughMark":
          replace(from, to);
          break;
        case "CodeMark":
          if (node.parent?.name === "InlineCode") replace(from, to);
          break;
        case "FencedCode":
        case "CodeBlock":
          for (let i = doc.lineAt(from).number; i <= doc.lineAt(to).number; i++) line(doc.line(i).from, "code");
          return false;
        case "Escape":
          replace(from, from + 1);
          break;
        case "Entity":
          if (doc.sliceString(from, to) === "&#183;") replace(from, to, new LiteralDot());
          break;
        case "HeaderMark":
          line(from, "heading");
          replace(from, to + Number(doc.sliceString(to, to + 1) === " "));
          break;
        case "ListMark":
          if (node.parent?.parent?.name === "BulletList") {
            const isTask = node.nextSibling?.name === "Task";
            line(from, isTask ? "task" : "bullet");
            replace(from, to + Number(doc.sliceString(to, to + 1) === " "));
          }
          break;
        case "TaskMarker":
          replace(from, to, new CheckWidget(doc.sliceString(from + 1, to - 1) !== " ", context.t("quickNotes.checkTask")));
          break;
        case "QuoteMark":
          line(from, "quote");
          if (doc.lineAt(from).to === to) line(from, "quote-gap");
          replace(from, to + Number(doc.sliceString(to, to + 1) === " "));
          break;
      }
    },
  });
  return { marks: Decoration.set(marks, true), atoms: Decoration.set(atoms, true), active };
}

export function noteMarkup(session: NoteSession, context: NoteRendering) {
  const paper = StateField.define({
    create: state => ({ ...renderPaper(state, session, context, -1), focused: false }),
    update(value, transaction) {
      const { state, effects } = transaction;
      const focused = effects.find(effect => effect.is(focus))?.value ?? value.focused;
      const active = focused ? formulaAt(state)?.from ?? -1 : -1;
      if (active !== value.active || transaction.docChanged || effects.some(effect => effect.is(refreshNoteMarkup)) ||
          syntaxTree(transaction.startState) !== syntaxTree(state)) {
        return { ...renderPaper(state, session, context, active), focused };
      }
      return focused === value.focused ? value : { ...value, focused };
    },
    provide: field => [
      EditorView.decorations.from(field, value => value.marks),
      EditorView.decorations.from(field, value => value.atoms),
      // Only replaced tokens are atomic. Every character in styled text remains selectable.
      EditorView.atomicRanges.of(view => view.state.field(field).atoms),
    ],
  });
  return [language, EditorView.focusChangeEffect.of((_, hasFocus) => focus.of(hasFocus)), paper];
}
