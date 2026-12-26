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
  normalizeAnnotationColor,
  type AnnotationColor,
  type AnnotationKind,
  type MaterialAnnotation,
  type MaterialAnnotationCreateInput,
  type MaterialAnnotationUpdateInput,
} from "@/lib/materialAnnotationsIpc";
import { cn } from "@/lib/utils";
import { markupFor, type PageMarkup } from "./pageMarkup";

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

const COLOR_BORDER_CLASSES: Record<AnnotationColor, string> = {
  amber: "border-amber-500/70",
  emerald: "border-emerald-500/70",
  sky: "border-sky-500/70",
  rose: "border-rose-500/70",
};

const COLOR_DOT_CLASSES: Record<AnnotationColor, string> = {
  amber: "bg-amber-400 border-amber-600",
  emerald: "bg-emerald-400 border-emerald-600",
  sky: "bg-sky-400 border-sky-600",
  rose: "bg-rose-400 border-rose-600",
};

export interface AnnotationsSidebarProps {
  materialId: string;
  currentPage: number;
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

export function AnnotationsSidebar({
  materialId,
  currentPage,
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
  const [creatingNote, setCreatingNote] = useState(false);
  const [draftPage, setDraftPage] = useState(currentPage);
  const [draftColor, setDraftColor] = useState<AnnotationColor>("amber");
  const [draftQuote, setDraftQuote] = useState("");
  const [draftNote, setDraftNote] = useState("");
  const [editingId, setEditingId] = useState<string | null>(null);
  const [editColor, setEditColor] = useState<AnnotationColor>("amber");
  const [editNote, setEditNote] = useState("");
  const [busyId, setBusyId] = useState<string | null>(null);
  const [formBusy, setFormBusy] = useState(false);
  const [panelError, setPanelError] = useState<string | null>(null);

  const focusedCard = useRef<HTMLDivElement>(null);

  const isCurrentPageBookmarked = useMemo(
    () => annotations.some((a) => a.kind === "bookmark" && a.page === currentPage),
    [annotations, currentPage],
  );

  // Keep stroke decoding out of the search and edit paths.
  const rows = useMemo(() => annotations.map((ann) => {
    const tool = markupFor(ann)?.tool;
    const kind = tool && tool !== "text" ? "drawings" : ann.kind;
    const label = tool ? t(`reader.markup.${tool}`) : t(`reader.annotations.kinds.${ann.kind}`);
    return { ann, tool, kind, label };
  }), [annotations, t]);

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
    if (!focusedAnnotationId || focusedCard.current) return;
    setKindFilter("all");
    setColorFilter("all");
    setSearchQuery("");
  }, [focusedAnnotationId]);

  const focusVisible = !isLoading && filtered.some(({ ann }) => ann.id === focusedAnnotationId);
  useEffect(() => {
    if (focusVisible) focusedCard.current?.scrollIntoView?.({ block: "nearest" });
  }, [focusedAnnotationId, focusVisible]);

  const openCreateNoteForm = () => {
    setEditingId(null);
    setCreatingNote(true);
    setDraftPage(Math.max(1, currentPage));
    setDraftColor("amber");
    setDraftQuote("");
    setDraftNote("");
    setPanelError(null);
  };

  const handleSaveNewNote = async () => {
    if (!draftNote.trim() && !draftQuote.trim()) return;
    setFormBusy(true);
    setPanelError(null);
    try {
      await onCreateAnnotation({
        materialId,
        page: Math.max(1, draftPage || 1),
        kind: "note",
        color: draftColor,
        quoteText: draftQuote.trim() || null,
        noteText: draftNote.trim() || null,
      });
      setCreatingNote(false);
      setDraftQuote("");
      setDraftNote("");
    } catch (err) {
      setPanelError(err instanceof Error ? err.message : String(err));
    } finally {
      setFormBusy(false);
    }
  };

  const startEdit = (ann: MaterialAnnotation) => {
    setCreatingNote(false);
    setEditingId(ann.id);
    setEditColor(normalizeAnnotationColor(ann.color));
    setEditNote(ann.noteText);
    setPanelError(null);
  };

  const handleSaveEdit = async (ann: MaterialAnnotation) => {
    setBusyId(ann.id);
    setPanelError(null);
    try {
      await onUpdateAnnotation({
        id: ann.id,
        color: editColor,
        noteText: editNote.trim(),
      });
      setEditingId(null);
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
      if (editingId === id) {
        setEditingId(null);
      }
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
      {/* Quick Actions */}
      <div className="flex flex-wrap items-center justify-between gap-1.5">
        <Button
          type="button"
          size="sm"
          data-testid="annotations-add-note-btn"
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

        <div className="flex items-center gap-1">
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
          {ANNOTATION_COLORS.map((color) => (
            <button
              key={color}
              type="button"
              data-testid={`annotations-color-filter-${color}`}
              aria-pressed={colorFilter === color}
              aria-label={t(`reader.annotations.colors.${color}`)}
              title={t(`reader.annotations.colors.${color}`)}
              onClick={() => setColorFilter((prev) => (prev === color ? "all" : color))}
              className={cn(
                "size-4 rounded-full border-2 transition-transform",
                COLOR_DOT_CLASSES[color],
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
          <div className="flex items-center justify-between gap-2">
            <div className="flex items-center gap-1.5">
              <Label className="text-[11px]">{t("reader.annotations.pageInputLabel")}</Label>
              <Input
                type="number"
                min={1}
                data-testid="annotations-create-page-input"
                value={draftPage}
                onChange={(e) => setDraftPage(Math.max(1, Number(e.target.value) || 1))}
                className="h-7 w-16 text-xs"
              />
            </div>
            <div className="flex items-center gap-1">
              {ANNOTATION_COLORS.map((c) => (
                <button
                  key={c}
                  type="button"
                  aria-label={t(`reader.annotations.colors.${c}`)}
                  onClick={() => setDraftColor(c)}
                  className={cn(
                    "size-4 rounded-full border-2",
                    COLOR_DOT_CLASSES[c],
                    draftColor === c && "ring-2 ring-primary ring-offset-1",
                  )}
                />
              ))}
            </div>
          </div>

          <div className="space-y-1">
            <Label className="text-[11px]">{t("reader.annotations.quoteInputLabel")}</Label>
            <Textarea
              rows={2}
              data-testid="annotations-create-quote-input"
              value={draftQuote}
              onChange={(e) => setDraftQuote(e.target.value)}
              className="text-xs"
            />
          </div>

          <div className="space-y-1">
            <Label className="text-[11px]">{t("reader.annotations.noteInputLabel")}</Label>
            <Textarea
              rows={3}
              data-testid="annotations-create-note-input"
              value={draftNote}
              onChange={(e) => setDraftNote(e.target.value)}
              placeholder={t("reader.annotations.notePlaceholder")}
              className="text-xs"
            />
          </div>

          <div className="flex justify-end gap-1.5">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={formBusy}
              onClick={() => setCreatingNote(false)}
              className="h-7 px-2 text-xs"
            >
              {t("common.cancel")}
            </Button>
            <Button
              type="button"
              size="sm"
              data-testid="annotations-create-save-btn"
              disabled={(!draftNote.trim() && !draftQuote.trim()) || formBusy}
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
                      aria-label={t(`reader.annotations.colors.${color}`)}
                      title={t(`reader.annotations.colors.${color}`)}
                      className={cn("inline-block size-2.5 rounded-full border", COLOR_DOT_CLASSES[color])}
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
                        disabled={isBusy}
                        onClick={() => startEdit(ann)}
                        className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                      >
                        <Pencil className="size-3" />
                      </button>
                    )}
                    <button
                      type="button"
                      aria-label={t("common.delete")}
                      data-testid={`annotation-delete-${ann.id}`}
                      disabled={isBusy}
                      onClick={() => void handleDelete(ann.id)}
                      className="rounded p-1 text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
                    >
                      <Trash2 className="size-3" />
                    </button>
                  </div>
                </div>

                {ann.quoteText && (
                  <blockquote
                    className={cn(
                      "border-l-2 pl-2 text-[11px] italic text-muted-foreground",
                      COLOR_BORDER_CLASSES[color],
                    )}
                  >
                    {ann.quoteText}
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
                      {ANNOTATION_COLORS.map((c) => (
                        <button
                          key={c}
                          type="button"
                          data-testid={`annotation-edit-color-${c}`}
                          aria-pressed={editColor === c}
                          aria-label={t(`reader.annotations.colors.${c}`)}
                          onClick={() => setEditColor(c)}
                          className={cn(
                            "size-4 rounded-full border-2",
                            COLOR_DOT_CLASSES[c],
                            editColor === c && "ring-2 ring-primary ring-offset-1",
                          )}
                        />
                      ))}
                    </div>
                    <Textarea
                      rows={2}
                      data-testid={`annotation-edit-input-${ann.id}`}
                      aria-label={tool === "text" ? label : t("reader.annotations.noteInputLabel")}
                      required={tool === "text"}
                      value={editNote}
                      onChange={(e) => setEditNote(e.target.value)}
                      placeholder={t("reader.annotations.notePlaceholder")}
                      className="text-xs"
                    />
                    <div className="flex justify-end gap-1">
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        disabled={isBusy}
                        onClick={() => setEditingId(null)}
                        className="h-6 px-2 text-[11px]"
                      >
                        {t("common.cancel")}
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        data-testid={`annotation-edit-save-${ann.id}`}
                        disabled={isBusy || (tool === "text" && !editNote.trim())}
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
                    <p className="whitespace-pre-wrap text-xs leading-relaxed text-foreground">
                      {ann.noteText}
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
