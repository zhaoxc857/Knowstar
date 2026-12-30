import type { NoteState } from "./noteSession";

export type NoteAnchor = { kind: "note"; id: string; page: number; end: number; title: string; image: boolean };

export function noteAnchors({ note, bodyMarkdown, pending }: Pick<NoteState, "note" | "bodyMarkdown" | "pending">, materialId: string) {
  if (note && (note.materialId !== materialId || note.deletedAt != null || note.sourceStatus !== "available")) return [];
  const active = activeReferenceIds(bodyMarkdown);
  const anchors: NoteAnchor[] = [];
  for (const item of [...note?.refs ?? [], ...pending]) {
    if (item.sourceMaterialId !== materialId || !item.pageStart ||
        item.kind === "tutor" || (item.sourceStatus && item.sourceStatus !== "available")) continue;
    if (!active.delete(item.id)) continue;
    anchors.push({ kind: "note", id: item.id, page: item.pageStart, end: item.pageEnd ?? item.pageStart,
      title: item.quoteSnapshot?.trim() || "", image: item.kind === "image" });
  }
  return anchors;
}

// Keep the editor and its undo stack in display coordinates. The
// autosave queue, preview, recovery drafts and exports always see real URLs.
// Aliases live as long as the session, even after cutting or undoing a link.
const linkPattern = /!?\[([^\]\n〔〕]{1,100})\]\(ks-note-ref:[\da-f-]{1,64}\)/gi;
const labelPattern = /〔[^〔〕\n]{1,100}·\d+〕/g;

export function activeReferenceIds(markdown: string) {
  const visible = new Set<string>();
  for (const [link] of markdown.matchAll(linkPattern)) {
    visible.add(link.slice(link.lastIndexOf(":") + 1, -1));
  }
  return visible;
}

// Literal text from a PDF or tutor can itself contain a label. Markdown
// decodes the middle dot in preview without treating it as an editor alias.
export function escapeNoteLabels(text: string) {
  return text.replace(labelPattern, label => label.replace(/·(?=\d+〕$)/, "&#183;"));
}

export class NoteLinks {
  private readonly labels = new Map<string, string>();
  private readonly originals = new Map<string, string>();
  private next = 1;

  compact(markdown: string, existingText = "") {
    if (!markdown.includes("(ks-note-ref:")) return markdown;
    let reserved: Set<string> | undefined;
    return markdown.replace(linkPattern, (link: string, title: string) => {
      const known = this.labels.get(link);
      if (known) return known;
      reserved ??= new Set([...markdown.match(labelPattern) ?? [], ...existingText.match(labelPattern) ?? []]);
      let label: string;
      do {
        label = `〔${title}·${this.next++}〕`;
      } while (reserved.has(label));
      this.labels.set(link, label);
      this.originals.set(label, link);
      return label;
    });
  }

  expand(text: string) {
    return text.replace(labelPattern, label => this.originals.get(label) ?? label);
  }

  *references(text: string) {
    for (const item of text.matchAll(labelPattern)) {
      const original = this.originals.get(item[0]);
      if (!original) continue;
      const match = /^!?\[([^\]]+)\]\(ks-note-ref:([^)]+)\)$/.exec(original);
      if (match) yield { from: item.index, to: item.index + item[0].length, label: match[1], id: match[2] };
    }
  }

  insertionPoint(text: string, cursor: number) {
    for (const item of text.matchAll(labelPattern)) {
      if (item.index >= cursor) break;
      const end = item.index + item[0].length;
      if (end > cursor && this.originals.has(item[0])) return end;
    }
    return cursor;
  }
}
