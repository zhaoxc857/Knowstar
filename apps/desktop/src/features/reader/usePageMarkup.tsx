import {
  createContext, useContext, useEffect, useEffectEvent, useRef, useState, type ReactNode,
} from "react";
import { useTranslation } from "react-i18next";
import { useErrorText } from "@/lib/errors";
import {
  normalizeAnnotationColor, type AnnotationColor, type MaterialAnnotation,
  type MaterialAnnotationCreateInput,
} from "@/lib/materialAnnotationsIpc";
import type { MarkupTool, PageMarkup } from "./pageMarkup";

interface MarkupProps {
  materialId: string;
  annotations: MaterialAnnotation[];
  create: (input: MaterialAnnotationCreateInput) => Promise<MaterialAnnotation>;
  remove: (id: string) => Promise<boolean>;
  inspect: (annotation: MaterialAnnotation) => void;
  openList: () => void;
}

type Change = { action: "add" | "erase"; item: MaterialAnnotation };
type History = { past: Change[]; future: Change[] };
type PendingMark = { page: number; mark: PageMarkup; color: AnnotationColor; text: string };

function useMarkupController({ materialId, annotations, create, remove, inspect, openList }: MarkupProps) {
  const [open, setOpen] = useState(false);
  const [tool, setTool] = useState<MarkupTool>("pen");
  const [inkColor, setInkColor] = useState<AnnotationColor>("rose");
  const [markerColor, setMarkerColor] = useState<AnnotationColor>("amber");
  const [width, setWidth] = useState<PageMarkup["width"]>(2);
  const [editingPage, setEditingPage] = useState<number | null>(null);
  const [history, setHistory] = useState<History>({ past: [], future: [] });
  const [pending, setPending] = useState<PendingMark[]>([]);
  const [saving, setSaving] = useState(false);
  const [failure, setFailure] = useState<{ error: unknown; resolve: (retry: boolean) => void } | null>(null);
  const queue = useRef(Promise.resolve());
  const busy = useRef(false);
  const color = tool === "marker" ? markerColor : inkColor;

  // Accept the next stroke immediately, but keep storage and undo order deterministic.
  function enqueue(write: () => Promise<void>, settled?: () => void) {
    busy.current = true;
    setSaving(true);
    const next = queue.current.then(async () => {
      // Pause on the first failed write. Subsequent strokes keep their previews and
      // cannot overwrite an unsaved note or run ahead of an undo awaiting a retry.
      for (;;) {
        try {
          await write();
          break;
        } catch (error) {
          const retry = await new Promise<boolean>(resolve => setFailure({ error, resolve }));
          if (!retry) break;
        }
      }
      settled?.();
    });
    queue.current = next;
    void next.then(() => {
      if (queue.current === next) {
        busy.current = false;
        setSaving(false);
      }
    });
  }

  function record(change: Change) {
    setHistory(h => ({ past: [...h.past.slice(-99), change], future: [] }));
  }

  function add(draft: PendingMark) {
    setPending(prev => [...prev, draft]);
    enqueue(async () => {
      const item = await create({
        materialId, page: draft.page, kind: draft.mark.tool === "text" ? "note" : "highlight",
        color: draft.color, noteText: draft.text, rectsJson: JSON.stringify(draft.mark),
      });
      record({ action: "add", item });
    }, () => setPending(prev => prev.filter(p => p !== draft)));
  }

  function erase(item: MaterialAnnotation) {
    enqueue(async () => {
      if (await remove(item.id)) record({ action: "erase", item });
    });
  }

  function replay(undoing: boolean) {
    if (busy.current) return;
    const from = undoing ? "past" : "future";
    const to = undoing ? "future" : "past";
    const change = history[from].at(-1);
    if (!change) return;
    const { item, action } = change;
    enqueue(async () => {
      let result: MaterialAnnotation;
      if ((action === "add") === undoing) {
        // Preserve edits made in the sidebar. A separately deleted item stays deleted.
        const current = annotations.find(a => a.id === item.id);
        if (!current || !(await remove(item.id))) {
          setHistory(h => ({
            past: h.past.filter(c => c.item.id !== item.id),
            future: h.future.filter(c => c.item.id !== item.id),
          }));
          return;
        }
        result = current;
      } else {
        result = await create({
          materialId, page: item.page, kind: item.kind, color: normalizeAnnotationColor(item.color),
          rectsJson: item.rectsJson, noteText: item.noteText, quoteText: item.quoteText,
        });
      }
      // Restoring an annotation allocates a fresh database id. Retarget both stacks.
      const retarget = (c: Change) => c.item.id === item.id ? { ...c, item: result } : c;
      const updated = { ...history };
      updated[from] = history[from].slice(0, -1).map(retarget);
      updated[to] = [...history[to], change].map(retarget);
      setHistory(updated);
    });
  }

  const canUndo = !saving && history.past.length > 0;
  const canRedo = !saving && history.future.length > 0;
  const undo = () => replay(true);
  const redo = () => replay(false);

  const shortcut = useEffectEvent((redoing: boolean) => replay(!redoing));
  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.isComposing || e.altKey ||
          document.querySelector('[role="dialog"], [data-quick-note-capture]')) return;
      if (e.target instanceof HTMLElement &&
          (e.target.isContentEditable || e.target.matches("textarea, input, select") ||
            e.target.closest("[data-quick-note-window],[data-pinned-figure]"))) return;
      if (e.key === "Escape") {
        if (document.querySelector("[data-pdf-find-bar]")) return;
        e.preventDefault();
        setOpen(false);
        return;
      }
      if (!e.ctrlKey && !e.metaKey) return;
      const key = e.key.toLowerCase();
      if (key !== "z" && key !== "y") return;
      e.preventDefault();
      shortcut(key === "y" || e.shiftKey);
    };
    // Handle Escape before the tutor drawer so leaving annotation mode keeps it open.
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [open]);

  return {
    open, setOpen, tool, setTool, width, setWidth, color, editingPage, setEditingPage,
    setColor: tool === "marker" ? setMarkerColor : setInkColor,
    canUndo, canRedo, undo, redo, pending, add, erase, inspect, openList,
    saving: saving && !failure, saved: !failure && !saving && (canUndo || canRedo), failure, setFailure,
  };
}

const PageMarkupContext = createContext<ReturnType<typeof useMarkupController> | null>(null);

export function usePageMarkup() {
  return useContext(PageMarkupContext);
}

export function PageMarkupProvider({ children, ...props }: MarkupProps & { children: ReactNode }) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const controls = useMarkupController(props);
  const { failure, setFailure } = controls;
  return (
    <PageMarkupContext.Provider value={controls}>
      {children}
      {failure && (
        <div role="alert" className="absolute inset-x-0 bottom-0 z-20 flex items-center justify-center gap-3 border-t bg-background px-3 py-2 text-xs">
          <span className="truncate text-destructive" title={errorText(failure.error)}>
            {t("reader.markup.failed")} · {errorText(failure.error)}
          </span>
          <button type="button" className="shrink-0 text-primary-text" onClick={() => {
            setFailure(null);
            failure.resolve(true);
          }}>{t("reader.markup.retry")}</button>
          <button type="button" className="shrink-0" onClick={() => {
            setFailure(null);
            failure.resolve(false);
          }}>
            {t("reader.markup.discard")}
          </button>
        </div>
      )}
    </PageMarkupContext.Provider>
  );
}
