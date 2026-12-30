import { useLayoutEffect, useMemo, useState } from "react";
import { normalizeAnnotationColor, type AnnotationColor, type MaterialAnnotation } from "@/lib/materialAnnotationsIpc";

export interface AnnotationDraft {
  slot: string;
  page: string;
  color: AnnotationColor;
  note: string;
  quote: string;
  original?: Pick<MaterialAnnotation, "id" | "updatedAt" | "color" | "noteText">;
}

export function sameOriginal(draft: AnnotationDraft, item?: MaterialAnnotation) {
  const base = draft.original;
  return !!base && !!item && item.kind !== "bookmark" && item.id === base.id &&
    item.updatedAt === base.updatedAt && item.color === base.color && item.noteText === base.noteText &&
    item.page === Number(draft.page) && item.quoteText === draft.quote;
}

export function editDraft({ id, updatedAt, color, page, noteText, quoteText }: MaterialAnnotation): AnnotationDraft {
  return {
    slot: crypto.randomUUID(), page: String(page), color: normalizeAnnotationColor(color),
    note: noteText, quote: quoteText, original: { id, updatedAt, color, noteText },
  };
}

function decode(raw: string): AnnotationDraft | null {
  try {
    const item: AnnotationDraft = JSON.parse(raw);
    const original = item.original;
    if (!item.slot || typeof item.slot !== "string" || typeof item.page !== "string" ||
        typeof item.note !== "string" || typeof item.quote !== "string" ||
        typeof item.color !== "string" || normalizeAnnotationColor(item.color) !== item.color) return null;
    if (original && (!original.id || typeof original.id !== "string" || !Number.isFinite(original.updatedAt) ||
        typeof original.color !== "string" || typeof original.noteText !== "string")) return null;
    return item;
  } catch { return null; }
}

/** One slot per draft. A concurrent window may have edited or discarded a slot
 * between recovery and save, so only replace our exact copy. */
export function useAnnotationDrafts(
  key: string | undefined,
  creating: AnnotationDraft | null,
  edits: Record<string, AnnotationDraft>,
) {
  const { prefix, copies } = useMemo(() => ({
    prefix: key && "knowstar.annotation.v1:" + key + ":",
    copies: new Map<string, string>(),
  }), [key]);
  const [available, setAvailable] = useState<AnnotationDraft[]>([]);
  const [failed, setFailed] = useState(false);
  const current = useMemo(() => [
    ...(creating ? [creating] : []), ...Object.values(edits),
  ], [creating, edits]);
  const activeCount = current.filter(draft => draft.original || draft.note.trim() || draft.quote.trim()).length;

  useLayoutEffect(() => {
    const found: AnnotationDraft[] = [];
    if (prefix) {
      try {
        for (let i = 0; i < localStorage.length; i++) {
          const name = localStorage.key(i);
          if (!name?.startsWith(prefix)) continue;
          const raw = localStorage.getItem(name);
          if (!raw) continue;
          const item = decode(raw);
          if (!item || name !== prefix + item.slot) continue;
          copies.set(item.slot, raw);
          found.push(item);
        }
      } catch { setFailed(true); }
    }
    setAvailable(found);
    // A late save from the previous reader can finish after this one mounted.
    const completed = (event: Event) => {
      const name = event instanceof StorageEvent ? event.key : (event as CustomEvent<string>).detail;
      if (!prefix || !name?.startsWith(prefix)) return;
      if (event instanceof StorageEvent && event.newValue !== null) return;
      setAvailable(items => items.filter(item => prefix + item.slot !== name));
    };
    window.addEventListener("storage", completed);
    window.addEventListener("knowstar:annotation-draft-cleared", completed);
    return () => {
      window.removeEventListener("storage", completed);
      window.removeEventListener("knowstar:annotation-draft-cleared", completed);
    };
  }, [copies, prefix]);

  useLayoutEffect(() => {
    if (!prefix || !current.length) return;
    let failed = false;
    for (const item of current) {
      const name = prefix + item.slot;
      const before = copies.get(item.slot) ?? null;
      const next = item.original || item.note.trim() || item.quote.trim() ? JSON.stringify(item) : null;
      if (next === before) continue;
      try {
        if (localStorage.getItem(name) !== before) {
          failed = true;
          continue;
        }
        if (next) {
          localStorage.setItem(name, next);
          copies.set(item.slot, next);
        } else {
          localStorage.removeItem(name);
          copies.delete(item.slot);
        }
      } catch { failed = true; }
    }
    setFailed(failed);
  }, [copies, current, prefix]);

  const take = (draft: AnnotationDraft) => setAvailable(items => items.filter(item => item.slot !== draft.slot));
  const putBack = (draft: AnnotationDraft) => setAvailable(items => [draft, ...items]);
  const remove = (draft?: AnnotationDraft | null) => {
    if (!draft) return;
    const raw = copies.get(draft.slot);
    try {
      if (prefix && raw && localStorage.getItem(prefix + draft.slot) === raw) {
        localStorage.removeItem(prefix + draft.slot);
        window.dispatchEvent(new CustomEvent("knowstar:annotation-draft-cleared", { detail: prefix + draft.slot }));
      }
      copies.delete(draft.slot);
      take(draft);
    } catch { setFailed(true); }
  };
  return { available, take, putBack, remove, activeCount, failed: failed || (activeCount > 0 && !prefix) };
}
