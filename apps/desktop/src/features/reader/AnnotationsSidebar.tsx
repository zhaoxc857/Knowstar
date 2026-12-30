import { DocExcerpt, MathInputPreview } from "@/components/DocExcerpt";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowUpRight,
  Bookmark,
  BookmarkPlus,
  Circle,
  Highlighter,
  Loader2,
  Pen,
  Pencil,
  Plus,
  Slash,
  Sparkles,
  Square,
  StickyNote,
  Trash2,
  Type,
  type LucideIcon,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Input, Label, Textarea } from "@/components/ui/form";
import {
  ANNOTATION_COLORS,
  isCustomColor,
  normalizeAnnotationColor,
  type AnnotationColor,
  type AnnotationKind,
  type MaterialAnnotation,
  type MaterialAnnotationCreateInput,
  type MaterialAnnotationUpdateInput,
} from "@/lib/materialAnnotationsIpc";
import { cn } from "@/lib/utils";
import { AnnotationColorPicker } from "./AnnotationColorPicker";
import { editDraft, sameOriginal, useAnnotationDrafts, type AnnotationDraft } from "./annotationDrafts";
import { annotationInk, markupFor, type PageMarkup } from "./pageMarkup";

type KindFilter = AnnotationKind | "all" | "drawings";

const ANNOTATION_ICONS: Record<AnnotationKind | PageMarkup["tool"], LucideIcon> = {
  highlight: Highlighter,
  note: StickyNote,
  bookmark: Bookmark,
  pen: Pen,
  marker: Highlighter,
  line: Slash,
  arrow: ArrowUpRight,
  rect: Square,
  ellipse: Circle,
  text: Type,
};

const KIND_FILTERS: readonly KindFilter[] = [
  "all",
  "highlight",
  "note",
  "drawings",
  "bookmark",
];

export interface AnnotationsSidebarProps {
  active?: boolean;
  draftKey?: string;
  onRecoverableChange?: (count: number) => void;
  onCheckOriginal?: (draft: AnnotationDraft) => Promise<boolean>;
  materialId: string;
  currentPage: number;
  totalPages?: number;
  annotations: MaterialAnnotation[];
  isLoading: boolean;
  focusedAnnotationId?: string | null;
  onJumpToPage: (page: number) => void;
  onCreateAnnotation: (input: MaterialAnnotationCreateInput) => Promise<unknown>;
  onUpdateAnnotation: (input: MaterialAnnotationUpdateInput) => Promise<unknown>;
  onDeleteAnnotation: (id: string) => Promise<unknown>;
  onToggleBookmark: (page: number) => Promise<unknown>;
  onTurnIntoFlashcard: (annotation: MaterialAnnotation) => void;
  onSendToTutor: (annotation: MaterialAnnotation) => void;
}

export function AnnotationsSidebar(props: AnnotationsSidebarProps) {
  // The first app_info response can arrive after typing starts. Once known,
  // a workspace change must remount the editors before they can write again.
  const [scope, setScope] = useState({ key: props.draftKey, revision: 0 });
  if (scope.key !== props.draftKey) {
    setScope({ key: props.draftKey, revision: scope.revision + (scope.key ? 1 : 0) });
  }
  return <AnnotationPanel key={props.materialId + ":" + scope.revision} {...props} />;
}

function AnnotationPanel({
  active = true,
  draftKey,
  onRecoverableChange,
  onCheckOriginal,
  materialId,
  currentPage,
  totalPages,
  annotations,
  isLoading,
  focusedAnnotationId = null,
  onJumpToPage,
  onCreateAnnotation,
  onUpdateAnnotation,
  onDeleteAnnotation,
  onToggleBookmark,
  onTurnIntoFlashcard,
  onSendToTutor,
}: AnnotationsSidebarProps) {
  const { t } = useTranslation();

  const [kindFilter, setKindFilter] = useState<KindFilter>("all");
  const [colorFilter, setColorFilter] = useState<AnnotationColor | "all">("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [creatingNote, setCreatingNote] = useState<AnnotationDraft | null>(null);
  const { page: pageInput, color: draftColor, quote: draftQuote, note: draftNote } =
    creatingNote ?? { page: "", color: "amber", quote: "", note: "" };
  const draftPage = Number(pageInput);
  const validPage = Number.isSafeInteger(draftPage) && draftPage >= 1 && (totalPages === undefined || draftPage <= totalPages);
  const [editingId, setEditingId] = useState<string | null>(null);
  const [edits, setEdits] = useState<Record<string, AnnotationDraft>>({});
  const drafts = useAnnotationDrafts(draftKey, creatingNote, edits);
  const draftCount = drafts.available.length + drafts.activeCount;
  useEffect(() => onRecoverableChange?.(draftCount), [draftCount, onRecoverableChange]);
  const editInput = useRef<HTMLTextAreaElement>(null);
  useEffect(() => {
    if (active && editingId) editInput.current?.focus();
  }, [active, editingId]);
  const [busyId, setBusyId] = useState<string | null>(null);
  const [formBusy, setFormBusy] = useState(false);
  const [panelError, setPanelError] = useState<string | null>(null);

  const focusedCard = useRef<HTMLDivElement>(null);

  const isCurrentPageBookmarked = useMemo(
    () => annotations.some((a) => a.kind === "bookmark" && a.page === currentPage),
    [annotations, currentPage],
  );

  // Keep stroke decoding out of the search and edit paths.
  const rows = useMemo(() => !active ? [] : annotations.map((ann) => {
    const tool = markupFor(ann)?.tool;
    const kind = tool && tool !== "text" ? "drawings" : ann.kind;
    const label = tool ? t(`reader.markup.${tool}`) : t(`reader.annotations.kinds.${ann.kind}`);
    return { ann, tool, kind, label };
  }), [active, annotations, t]);

  const colors = useMemo(() => Array.from(new Set<AnnotationColor>([
    ...ANNOTATION_COLORS, ...annotations.map(a => normalizeAnnotationColor(a.color)),
  ])), [annotations]);
  const colorLabel = (value: AnnotationColor) =>
    isCustomColor(value) ? value : t(`reader.annotations.colors.${value}`);
  useEffect(() => {
    if (colorFilter !== "all" && !colors.includes(colorFilter)) setColorFilter("all");
  }, [colorFilter, colors]);

  const filtered = useMemo(() => {
    const kw = searchQuery.trim().toLowerCase();
    return rows.filter(({ ann, kind, label }) => {
      if (kindFilter !== "all" && kind !== kindFilter) return false;
      if (colorFilter !== "all" && normalizeAnnotationColor(ann.color) !== colorFilter) {
        return false;
      }
      if (!kw) return true;
      return (
        label.toLowerCase().includes(kw) ||
        ann.quoteText.toLowerCase().includes(kw) ||
        ann.noteText.toLowerCase().includes(kw) ||
        String(ann.page).includes(kw)
      );
    });
  }, [rows, colorFilter, kindFilter, searchQuery]);

  // A click on the page should reveal a newly focused item even if filtered out.
  useEffect(() => {
    if (!active || !focusedAnnotationId || focusedCard.current) return;
    setKindFilter("all");
    setColorFilter("all");
    setSearchQuery("");
  }, [active, focusedAnnotationId]);

  const focusVisible = !isLoading && filtered.some(({ ann }) => ann.id === focusedAnnotationId);
  useEffect(() => {
    if (focusVisible) focusedCard.current?.scrollIntoView?.({ block: "nearest" });
  }, [focusedAnnotationId, focusVisible]);

  // Keep drafts in the material's reader while the learner checks the search tab.
  if (!active) return null;

  const openCreateNoteForm = () => {
    setCreatingNote({ slot: crypto.randomUUID(), page: String(Math.max(1, currentPage)), color: "amber", quote: "", note: "" });
    setPanelError(null);
  };

  const discardNewNote = () => {
    drafts.remove(creatingNote);
    setCreatingNote(null);
  };

  const recover = (item: AnnotationDraft, existing: boolean) => {
    if (existing && item.original) {
      setSearchQuery("");
      setColorFilter("all");
      setKindFilter("all");
      setEdits({ ...edits, [item.original.id]: item });
      setEditingId(item.original.id);
    } else {
      setCreatingNote({ ...item, original: undefined });
    }
    drafts.take(item);
    setPanelError(null);
  };

  const handleSaveNewNote = async () => {
    if (!validPage || (!draftNote.trim() && !draftQuote.trim())) return;
    setFormBusy(true);
    setPanelError(null);
    try {
      await onCreateAnnotation({
        materialId,
        page: draftPage,
        kind: "note",
        color: draftColor,
        quoteText: draftQuote.trim() || null,
        noteText: draftNote.trim() || null,
      });
      discardNewNote();
    } catch (err) {
      setPanelError(err instanceof Error ? err.message : String(err));
    } finally {
      setFormBusy(false);
    }
  };

  const startEdit = (ann: MaterialAnnotation) => {
    setEditingId(ann.id);
    setPanelError(null);
  };

  const closeEdit = (id: string, keepCopy = false) => {
    if (keepCopy && edits[id]) drafts.putBack(edits[id]);
    else drafts.remove(edits[id]);
    setEditingId(current => current === id ? null : current);
    setEdits(current => {
      if (!current[id]) return current;
      const next = { ...current };
      delete next[id];
      return next;
    });
  };

  const handleSaveEdit = async (ann: MaterialAnnotation) => {
    setBusyId(ann.id);
    setPanelError(null);
    try {
      const draft = edits[ann.id] ?? editDraft(ann);
      if (!sameOriginal(draft, ann) || (onCheckOriginal && !await onCheckOriginal(draft))) {
        closeEdit(ann.id, true);
        if (!edits[ann.id]) setPanelError(t("reader.annotations.changedDraft"));
        return;
      }
      await onUpdateAnnotation({
        id: ann.id,
        color: edits[ann.id]?.color ?? normalizeAnnotationColor(ann.color),
        noteText: (edits[ann.id]?.note ?? ann.noteText).trim(),
      });
      closeEdit(ann.id);
    } catch (err) {
      setPanelError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  const handleDelete = async (id: string) => {
    setBusyId(id);
    setPanelError(null);
    try {
      await onDeleteAnnotation(id);
      closeEdit(id);
    } catch (err) {
      setPanelError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusyId(null);
    }
  };

  return (
    <div
      className="flex h-full flex-col gap-2.5 overflow-y-auto pr-0.5"
      data-testid="annotations-sidebar"
    >
      {drafts.available.map(item => {
        const id = item.original?.id;
        const original = id && annotations.find(ann => ann.id === id);
        const existing = !!original && sameOriginal(item, original);
        const changed = !!id && !isLoading && !existing;
        const blocked = existing && id ? !!edits[id] || busyId === id : !!creatingNote;
        return <section key={item.slot} className="space-y-1.5 rounded-lg border border-primary/25 bg-primary/5 p-2 text-xs">
          <p className="font-medium">{t("reader.annotations.pendingDraft", { page: item.page || "—" })}</p>
          <p className="line-clamp-2 break-words text-muted-foreground">{item.note || item.quote}</p>
          {changed && <p>{t("reader.annotations.changedDraft")}</p>}
          {blocked && <p>{t("reader.annotations.finishDraft")}</p>}
          <div className="flex flex-wrap items-center gap-3">
            <button type="button" className="py-1 text-primary-text disabled:opacity-50" data-testid="annotation-restore"
              disabled={blocked || (!!id && isLoading)} onClick={() => recover(item, existing)}>
              {t(changed ? "reader.annotations.restoreCopy" : "reader.annotations.restore")}
            </button>
            <button type="button" data-testid="annotation-discard" className="py-1 text-muted-foreground hover:text-destructive"
              onClick={() => drafts.remove(item)}>{t("reader.annotations.discard")}</button>
          </div>
        </section>;
      })}
      {(drafts.activeCount > 0 || drafts.failed) && <span role="status" data-testid="annotation-draft-status"
        className={cn("text-[11px]", drafts.failed ? "text-destructive" : "text-muted-foreground")}>
        {t(drafts.failed ? "reader.annotations.draftFailed" : "reader.annotations.draftStored")}
      </span>}
      {/* Quick Actions */}
      <div className="flex flex-wrap items-center justify-between gap-1.5">
        <Button
          type="button"
          size="sm"
          data-testid="annotations-add-note-btn"
          disabled={!!creatingNote}
          onClick={openCreateNoteForm}
          className="h-7 px-2.5 text-xs"
        >
          <Plus className="size-3.5" />
          {t("reader.annotations.addPageNoteBtn")}
        </Button>
        <Button
          type="button"
          variant={isCurrentPageBookmarked ? "secondary" : "outline"}
          size="sm"
          data-testid="annotations-toggle-bookmark-btn"
          onClick={() => void onToggleBookmark(currentPage)}
          className="h-7 px-2.5 text-xs"
        >
          <Bookmark
            className={cn(
              "size-3.5",
              isCurrentPageBookmarked && "fill-amber-500 text-amber-500",
            )}
          />
          {isCurrentPageBookmarked
            ? t("reader.annotations.bookmarkedBtn")
            : t("reader.annotations.bookmarkPageBtn", { page: currentPage })}
        </Button>
      </div>

      {panelError && (
        <div
          role="alert"
          data-testid="annotations-error"
          className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive"
        >
          {panelError}
        </div>
      )}

      {/* Search + Kind Filter + Color Filter */}
      <Input
        data-testid="annotations-search-input"
        value={searchQuery}
        onChange={(e) => setSearchQuery(e.target.value)}
        placeholder={t("reader.annotations.searchPlaceholder")}
        className="h-7 text-xs"
      />

      <div className="flex flex-wrap items-center justify-between gap-1.5">
        <div className="flex flex-wrap gap-1">
          {KIND_FILTERS.map((kind) => (
            <button
              key={kind}
              type="button"
              data-testid={`annotations-filter-${kind}`}
              aria-pressed={kindFilter === kind}
              onClick={() => setKindFilter(kind)}
              className={cn(
                "rounded-full border px-2 py-0.5 text-[11px] font-medium transition-colors",
                kindFilter === kind
                  ? "border-primary bg-primary/10 text-primary"
                  : "border-border text-muted-foreground hover:text-foreground",
              )}
            >
              {kind === "all"
                ? t("reader.annotations.filterAll")
                : kind === "drawings"
                  ? t("reader.markup.drawings")
                  : t(`reader.annotations.kinds.${kind}`)}
            </button>
          ))}
        </div>

        <div className="flex max-h-20 flex-wrap items-center gap-1.5 overflow-y-auto p-1">
          <button
            type="button"
            data-testid="annotations-color-filter-all"
            aria-pressed={colorFilter === "all"}
            aria-label={t("reader.annotations.colors.all")}
            title={t("reader.annotations.colors.all")}
            onClick={() => setColorFilter("all")}
            className={cn(
              "rounded-full border px-1.5 py-0.5 text-[10px]",
              colorFilter === "all"
                ? "border-primary bg-primary/10 text-primary"
                : "border-border text-muted-foreground",
            )}
          >
            {t("reader.annotations.filterAll")}
          </button>
          {colors.map((color) => (
            <button
              key={color}
              type="button"
              data-testid={`annotations-color-filter-${color}`}
              aria-pressed={colorFilter === color}
              aria-label={colorLabel(color)}
              title={colorLabel(color)}
              onClick={() => setColorFilter((prev) => (prev === color ? "all" : color))}
              style={{ backgroundColor: annotationInk(color) }}
              className={cn(
                "size-4 rounded-full border border-foreground/15 transition-transform",
                colorFilter === color && "scale-110 ring-2 ring-primary ring-offset-1",
              )}
            />
          ))}
        </div>
      </div>

      {/* Inline Add Page Note Form */}
      {creatingNote && (
        <div
          data-testid="annotations-create-form"
          className="ks-glass-surface space-y-2 rounded-xl border border-primary/40 p-2.5 text-xs"
        >
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <Label className="text-[11px]">{t("reader.annotations.pageInputLabel")}</Label>
              <Input
                type="number"
                min={1}
                max={totalPages}
                aria-label={t("reader.annotations.pageInputLabel")}
                aria-invalid={!validPage}
                data-testid="annotations-create-page-input"
                disabled={formBusy}
                value={pageInput}
                onChange={e => setCreatingNote({ ...creatingNote, page: e.target.value })}
                className="h-7 w-16 text-xs"
              />
            </div>
            <AnnotationColorPicker id="annotation-create-color" value={draftColor}
              onChange={color => setCreatingNote({ ...creatingNote, color })} disabled={formBusy} />
          </div>

          <div className="space-y-1">
            <Label className="text-[11px]">{t("reader.annotations.quoteInputLabel")}</Label>
            <Textarea
              rows={2}
              data-testid="annotations-create-quote-input"
              disabled={formBusy}
              value={draftQuote}
              onChange={e => setCreatingNote({ ...creatingNote, quote: e.target.value })}
              className="text-xs"
            />
            <MathInputPreview text={draftQuote} />
          </div>

          <div className="space-y-1">
            <Label className="text-[11px]">{t("reader.annotations.noteInputLabel")}</Label>
            <Textarea
              rows={3}
              data-testid="annotations-create-note-input"
              disabled={formBusy}
              value={draftNote}
              onChange={e => setCreatingNote({ ...creatingNote, note: e.target.value })}
              placeholder={t("reader.annotations.notePlaceholder")}
              className="text-xs"
            />
            <MathInputPreview text={draftNote} />
          </div>

          <div className="flex justify-end gap-1.5">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={formBusy}
              onClick={discardNewNote}
              className="h-7 px-2 text-xs"
            >
              {t("common.cancel")}
            </Button>
            <Button
              type="button"
              size="sm"
              data-testid="annotations-create-save-btn"
              disabled={!validPage || (!draftNote.trim() && !draftQuote.trim()) || formBusy}
              onClick={() => void handleSaveNewNote()}
              className="h-7 px-2.5 text-xs"
            >
              {formBusy ? <Loader2 className="size-3 animate-spin" /> : null}
              {t("reader.annotations.saveAction")}
            </Button>
          </div>
        </div>
      )}

      {/* Annotations List */}
      {isLoading ? (
        <div className="py-6 text-center text-xs text-muted-foreground">{t("common.loading")}</div>
      ) : filtered.length === 0 ? (
        <div
          data-testid="annotations-empty"
          className="p-4 text-center text-xs text-muted-foreground"
        >
          <Highlighter className="mx-auto mb-1.5 size-5 opacity-60" />
          <div className="font-medium text-foreground">{t("reader.annotations.empty")}</div>
          <p className="mt-1 text-[11px]">{t("reader.annotations.emptyDesc")}</p>
        </div>
      ) : (
        <div className="space-y-2" data-testid="annotations-list">
          {filtered.map(({ ann, tool, label }) => {
            const color = normalizeAnnotationColor(ann.color);
            const Icon = ANNOTATION_ICONS[tool ?? ann.kind];
            const hasText = Boolean(ann.noteText.trim() || ann.quoteText.trim());
            const isEditing = editingId === ann.id;
            const isFocused = focusedAnnotationId === ann.id;
            const isBusy = busyId === ann.id;
            const editNote = edits[ann.id]?.note ?? ann.noteText;
            const editColor = edits[ann.id]?.color ?? color;

            return (
              <div
                key={ann.id}
                ref={isFocused ? focusedCard : undefined}
                data-testid={`annotation-card-${ann.id}`}
                className={cn(
                  "ks-glass-surface space-y-1.5 rounded-xl border p-2.5 text-xs transition-colors",
                  isFocused && "border-primary ring-1 ring-primary",
                )}
              >
                <div className="flex items-center justify-between gap-2">
                  <div className="flex items-center gap-1.5">
                    <span
                      role="img"
                      aria-label={colorLabel(color)}
                      title={colorLabel(color)}
                      style={{ backgroundColor: annotationInk(color) }}
                      className="inline-block size-2.5 rounded-full border border-foreground/15"
                    />
                    <button
                      type="button"
                      data-testid={`annotation-jump-${ann.id}`}
                      title={t("reader.annotations.jumpToPage", { page: ann.page })}
                      onClick={() => onJumpToPage(ann.page)}
                      className="rounded bg-primary/10 px-1.5 py-0.5 font-mono text-[11px] font-semibold text-primary hover:bg-primary/20"
                    >
                      {t("reader.annotations.pageLabel", { page: ann.page })}
                    </button>
                    <Badge className="inline-flex items-center gap-1 bg-muted text-[10px]">
                      <Icon className={cn("size-3", ann.kind === "bookmark" && "fill-current")} />
                      {label}
                    </Badge>
                  </div>

                  <div className="flex items-center gap-0.5">
                    {ann.kind !== "bookmark" && (
                      <button
                        type="button"
                        aria-label={t("common.edit")}
                        data-testid={`annotation-edit-${ann.id}`}
                        disabled={isBusy || isEditing}
                        onClick={() => startEdit(ann)}
                        className={cn("rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground",
                          edits[ann.id] && "bg-primary/10 text-primary")}
                      >
                        <Pencil className="size-3" />
                      </button>
                    )}
                    <button
                      type="button"
                      aria-label={t("common.delete")}
                      data-testid={`annotation-delete-${ann.id}`}
                      disabled={busyId !== null}
                      onClick={() => void handleDelete(ann.id)}
                      className="rounded p-1 text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
                    >
                      <Trash2 className="size-3" />
                    </button>
                  </div>
                </div>

                {ann.quoteText && (
                  <blockquote
                    className="overflow-x-auto border-l-2 py-1 pl-2 text-xs text-muted-foreground"
                    style={{ borderLeftColor: annotationInk(color) }}
                  >
                    <DocExcerpt text={ann.quoteText} />
                  </blockquote>
                )}

                {ann.kind === "bookmark" && !ann.noteText && !ann.quoteText && (
                  <div className="text-[11px] text-muted-foreground">
                    {t("reader.annotations.bookmarkTitle", { page: ann.page })}
                  </div>
                )}

                {isEditing ? (
                  <div className="space-y-1.5 pt-1" data-testid={`annotation-edit-form-${ann.id}`}>
                    <div className="flex items-center gap-1">
                      <span className="text-[10px] text-muted-foreground">
                        {t("reader.annotations.colorInputLabel")}:
                      </span>
                      <AnnotationColorPicker id="annotation-edit-color" value={editColor} disabled={isBusy}
                        onChange={color => setEdits({ ...edits, [ann.id]: { ...(edits[ann.id] ?? editDraft(ann)), color } })} />
                    </div>
                    <Textarea
                      ref={editInput}
                      rows={2}
                      data-testid={`annotation-edit-input-${ann.id}`}
                      aria-label={tool === "text" ? label : t("reader.annotations.noteInputLabel")}
                      required={tool === "text"}
                      disabled={isBusy}
                      value={editNote}
                      onChange={e => setEdits({ ...edits, [ann.id]: { ...(edits[ann.id] ?? editDraft(ann)), note: e.target.value } })}
                      placeholder={t("reader.annotations.notePlaceholder")}
                      className="text-xs"
                    />
                    <MathInputPreview text={editNote} />
                    <div className="flex justify-end gap-1">
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        disabled={isBusy}
                        onClick={() => closeEdit(ann.id)}
                        className="h-6 px-2 text-[11px]"
                      >
                        {t("common.cancel")}
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        data-testid={`annotation-edit-save-${ann.id}`}
                        disabled={busyId !== null || (tool === "text" && !editNote.trim())}
                        onClick={() => void handleSaveEdit(ann)}
                        className="h-6 px-2 text-[11px]"
                      >
                        {isBusy ? <Loader2 className="size-3 animate-spin" /> : null}
                        {t("reader.annotations.saveAction")}
                      </Button>
                    </div>
                  </div>
                ) : (
                  ann.noteText && (
                    <p className="overflow-x-auto whitespace-pre-wrap py-1 text-xs leading-relaxed text-foreground">
                      <DocExcerpt text={ann.noteText} />
                    </p>
                  )
                )}

                {/* 1-click study actions */}
                {ann.kind !== "bookmark" && hasText && !isEditing && (
                  <div className="flex flex-wrap items-center gap-1.5 pt-1">
                    <button
                      type="button"
                      data-testid={`annotation-flashcard-${ann.id}`}
                      onClick={() => onTurnIntoFlashcard(ann)}
                      className="inline-flex items-center gap-1 rounded-md border border-border px-1.5 py-0.5 text-[11px] font-medium text-foreground transition-colors hover:bg-accent"
                    >
                      <BookmarkPlus className="size-3 text-primary" />
                      {t("reader.annotations.toFlashcard")}
                    </button>
                    <button
                      type="button"
                      data-testid={`annotation-tutor-${ann.id}`}
                      onClick={() => onSendToTutor(ann)}
                      className="inline-flex items-center gap-1 rounded-md border border-border px-1.5 py-0.5 text-[11px] font-medium text-foreground transition-colors hover:bg-accent"
                    >
                      <Sparkles className="size-3 text-primary" />
                      {t("reader.annotations.sendToTutor")}
                    </button>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </div>
  );
}
