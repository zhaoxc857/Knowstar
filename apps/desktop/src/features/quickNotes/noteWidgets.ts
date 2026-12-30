import { WidgetType, type EditorView } from "@codemirror/view";
import type { QueryClient } from "@tanstack/react-query";
import type { TFunction } from "i18next";
import katex from "katex";
import "katex/dist/katex.min.css";
import { displayMathSource, groupedScripts, mathOptions } from "@/components/studyMath";
import { quickNotesApi, type QuickNoteRef } from "@/lib/quickNotesIpc";

export interface NoteRendering {
  client: QueryClient;
  t: TFunction;
  jump: (ref: QuickNoteRef) => void;
}

// escapeNoteLabels encodes the dot so a literal label can never become a link.
export class LiteralDot extends WidgetType {
  eq() { return true; }
  toDOM() {
    const span = document.createElement("span");
    span.textContent = "·";
    return span;
  }
}

export class ReferenceWidget extends WidgetType {
  constructor(
    readonly item: QuickNoteRef,
    readonly label: string,
    readonly noteId: string | undefined,
    readonly context: NoteRendering,
  ) { super(); }

  eq(other: ReferenceWidget) {
    return this.context === other.context && this.label === other.label &&
      this.item.id === other.item.id && this.item.sourceStatus === other.item.sourceStatus &&
      this.item.attachmentId === other.item.attachmentId && this.noteId === other.noteId;
  }

  toDOM(view: EditorView) {
    const { item, context: { t, jump } } = this;
    if (item.kind === "tutor") {
      const title = document.createElement("strong");
      title.textContent = t("quickNotes.aiSource") + (item.sourceStatus === "missing" ? ` · ${t("quickNotes.aiMissing")}` : "");
      return title;
    }
    const button = document.createElement("button");
    button.type = "button";
    button.className = "ks-note-source";
    button.textContent = this.label;
    if (item.sourceStatus === "missing" || item.sourceStatus === "changed") {
      button.disabled = true;
      button.append(` · ${t(`quickNotes.${item.sourceStatus}`)}`);
    } else {
      button.onclick = () => jump(item);
    }
    if (item.kind === "image") {
      button.classList.add("ks-note-snapshot");
      const frame = document.createElement("span");
      frame.textContent = t("common.loading");
      button.prepend(frame);
      void this.loadImage(view, frame);
    }
    return button;
  }

  private async loadImage(view: EditorView, frame: HTMLElement) {
    const { item, noteId, context: { t, client } } = this;
    let url: string | undefined;
    if (item.pngBase64) url = `data:image/png;base64,${item.pngBase64}`;
    else if (noteId && item.attachmentId) {
      const attachmentId = item.attachmentId;
      url = await client.fetchQuery({
        queryKey: ["note-image", noteId, attachmentId],
        queryFn: () => quickNotesApi.getAttachment(noteId, attachmentId),
        staleTime: Infinity,
      }).catch(() => undefined);
      if (!frame.isConnected) return;
    }
    const missing = () => {
      frame.textContent = t("quickNotes.imageMissing");
      if (frame.isConnected) view.requestMeasure();
    };
    if (!url?.startsWith("data:image/png;base64,")) return missing();
    const image = document.createElement("img");
    image.alt = this.label;
    image.draggable = false;
    image.onload = () => { if (frame.isConnected) view.requestMeasure(); };
    image.onerror = missing;
    image.src = url;
    frame.replaceChildren(image);
  }
}

export class FormulaWidget extends WidgetType {
  constructor(readonly source: string, readonly edge: 0 | 1 | 2, readonly label: string) { super(); }

  eq(other: FormulaWidget) {
    return this.source === other.source && this.edge === other.edge && this.label === other.label;
  }

  toDOM(view: EditorView) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "ks-note-formula";
    button.title = this.label;
    button.setAttribute("aria-label", `${this.label} ${this.source}`);
    try {
      const tex = this.edge ? displayMathSource(this.source) : groupedScripts(this.source);
      katex.render(tex, button, {
        ...mathOptions, displayMode: this.edge === 2,
      });
    } catch { button.textContent = this.source; }
    button.onclick = () => {
      // Resolve from the current DOM. Text before the formula may have changed.
      const start = view.posAtDOM(button) + this.edge;
      view.focus();
      view.dispatch({ selection: { anchor: start, head: start + this.source.length }, scrollIntoView: true });
    };
    return button;
  }
}

export class CheckWidget extends WidgetType {
  constructor(readonly checked: boolean, readonly label: string) { super(); }
  eq(other: CheckWidget) { return other.checked === this.checked && other.label === this.label; }
  toDOM(view: EditorView) {
    const box = document.createElement("input");
    box.type = "checkbox";
    box.className = "ks-note-check";
    box.checked = this.checked;
    box.setAttribute("aria-label", this.label);
    box.onclick = () => {
      const from = view.posAtDOM(box) + 1;
      view.dispatch({ changes: { from, to: from + 1, insert: this.checked ? " " : "x" } });
      view.focus();
    };
    return box;
  }
}
