import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { save } from "@tauri-apps/plugin-dialog";
import {
  CheckCircle2,
  Download,
  ExternalLink,
  FileText,
  Loader2,
  Pencil,
  Plus,
  Sparkles,
  Trash2,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { ConfirmModal } from "@/components/ConfirmModal";
import { DocRenderer } from "@/components/DocRenderer";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type PaperNoteKind,
  type PaperNoteView,
  type PaperTldrCard,
  type PaperView,
} from "@/lib/ipc";
import {
  buildResearchProjectUrl,
  invalidateResearchNotesMutation,
  invalidateResearchTaskOutput,
} from "@/lib/researchCacheSync";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

const NOTE_KINDS: readonly PaperNoteKind[] = [
  "insight",
  "method",
  "question",
  "critique",
  "equation",
  "todo",
] as const;

export function parsePaperTldrJson(raw: string | null | undefined): PaperTldrCard | null {
  if (!raw || !raw.trim()) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<PaperTldrCard>;
    if (!parsed || typeof parsed !== "object") return null;
    return {
      researchQuestion: typeof parsed.researchQuestion === "string" ? parsed.researchQuestion : "",
      coreHypothesis: typeof parsed.coreHypothesis === "string" ? parsed.coreHypothesis : "",
      methodology: typeof parsed.methodology === "string" ? parsed.methodology : "",
      datasetsAndBaselines: Array.isArray(parsed.datasetsAndBaselines)
        ? parsed.datasetsAndBaselines.map(String)
        : [],
      keyFindings: Array.isArray(parsed.keyFindings) ? parsed.keyFindings.map(String) : [],
      novelty: Array.isArray(parsed.novelty) ? parsed.novelty.map(String) : [],
      limitations: Array.isArray(parsed.limitations) ? parsed.limitations.map(String) : [],
      codeAndDataLinks: Array.isArray(parsed.codeAndDataLinks)
        ? parsed.codeAndDataLinks.map(String)
        : [],
      generatedAt: typeof parsed.generatedAt === "number" ? parsed.generatedAt : 0,
    };
  } catch {
    return null;
  }
}

export interface PaperNotesPanelProps {
  paper: PaperView;
  currentPage: number;
  onJumpToPage: (page: number) => void;
}

export function PaperNotesPanel({ paper, currentPage, onJumpToPage }: PaperNotesPanelProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const [kindFilter, setKindFilter] = useState<PaperNoteKind | "all">("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [editingNote, setEditingNote] = useState<PaperNoteView | null>(null);
  const [creatingNote, setCreatingNote] = useState(false);
  const [draftPage, setDraftPage] = useState<number>(currentPage);
  const [draftKind, setDraftKind] = useState<PaperNoteKind>("insight");
  const [draftQuote, setDraftQuote] = useState("");
  const [draftContent, setDraftContent] = useState("");
  const [confirmDelete, setConfirmDelete] = useState<PaperNoteView | null>(null);
  const [panelError, setPanelError] = useState<string | null>(null);
  const [exportNotice, setExportNotice] = useState<string | null>(null);
  const [startingTldr, setStartingTldr] = useState(false);
  const [tldrExpanded, setTldrExpanded] = useState(true);

  const notesQuery = useQuery({
    queryKey: ["paperNotes", paper.id],
    queryFn: async () => (await api.researchNoteList(paper.id, null)) ?? [],
    retry: false,
  });

  const tldr = useMemo(() => parsePaperTldrJson(paper.tldrJson), [paper.tldrJson]);
  const hasTldrContent = useMemo(
    () =>
      Boolean(
        tldr &&
          (tldr.researchQuestion ||
            tldr.coreHypothesis ||
            tldr.methodology ||
            tldr.datasetsAndBaselines.length > 0 ||
            tldr.keyFindings.length > 0 ||
            tldr.novelty.length > 0 ||
            tldr.limitations.length > 0 ||
            tldr.codeAndDataLinks.length > 0),
      ),
    [tldr],
  );

  const upsertMutation = useMutation({
    mutationFn: () =>
      api.researchNoteUpsert({
        id: editingNote?.id ?? null,
        paperId: paper.id,
        pageNumber: Math.max(1, draftPage || 1),
        quoteText: draftQuote.trim() || null,
        contentMd: draftContent.trim(),
        noteKind: draftKind,
      }),
    onMutate: () => setPanelError(null),
    onSuccess: async () => {
      setCreatingNote(false);
      setEditingNote(null);
      setDraftQuote("");
      setDraftContent("");
      await invalidateResearchNotesMutation(qc, {
        paperId: paper.id,
        materialId: paper.materialId,
      });
    },
    onError: (err) => setPanelError(errorText(err)),
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.researchNoteDelete(id),
    onMutate: () => setPanelError(null),
    onSuccess: async () => {
      setConfirmDelete(null);
      await invalidateResearchNotesMutation(qc, {
        paperId: paper.id,
        materialId: paper.materialId,
      });
    },
    onError: (err) => {
      setPanelError(errorText(err));
      setConfirmDelete(null);
    },
  });

  const exportMutation = useMutation({
    mutationFn: async () => {
      const safeTitle =
        paper.title
          .replace(/[<>:"/\\|?*]/g, "-")
          .trim()
          .slice(0, 60) || "paper-notes";
      const outputPath = await save({
        defaultPath: `${safeTitle}-notes.md`,
        filters: [{ name: "Markdown", extensions: ["md"] }],
      });
      if (typeof outputPath !== "string" || !outputPath.trim()) return null;
      return api.researchNoteExportMd(paper.id, outputPath.trim());
    },
    onMutate: () => {
      setPanelError(null);
      setExportNotice(null);
    },
    onSuccess: (res) => {
      if (res) {
        setExportNotice(t("research.notes.exportSuccess", { path: res.outputPath }));
      }
    },
    onError: (err) => setPanelError(errorText(err)),
  });

  const handleGenerateTldr = async () => {
    if (startingTldr) return;
    setStartingTldr(true);
    setPanelError(null);
    try {
      const task = await api.taskStartSkill(
        {
          skillId: "ks.research.quick-card",
          scopeKind: "paper",
          scopeId: paper.id,
          paperId: paper.id,
          outLang: i18n.language,
        },
        (ev) => {
          applyTaskEventToCache(qc, ev);
          if (ev.type === "completed") {
            void invalidateResearchTaskOutput(qc, {
              skillId: "ks.research.quick-card",
              status: "completed",
              scopeKind: "paper",
              scopeId: paper.id,
              artifactId: ev.artifactId,
            });
          }
        },
      );
      openDrawer(task.id);
    } catch (err) {
      setPanelError(errorText(err));
    } finally {
      setStartingTldr(false);
    }
  };

  const openCreateForm = () => {
    setEditingNote(null);
    setCreatingNote(true);
    setDraftPage(currentPage);
    setDraftKind("insight");
    setDraftQuote("");
    setDraftContent("");
    setPanelError(null);
  };

  const openEditForm = (note: PaperNoteView) => {
    setCreatingNote(false);
    setEditingNote(note);
    setDraftPage(note.pageNumber);
    setDraftKind(note.noteKind);
    setDraftQuote(note.quoteText ?? "");
    setDraftContent(note.contentMd);
    setPanelError(null);
  };

  const allNotes = useMemo(() => notesQuery.data ?? [], [notesQuery.data]);
  const totalNotesCount = allNotes.length;
  const notes = useMemo(() => {
    const kw = searchQuery.trim().toLowerCase();
    return allNotes.filter((n) => {
      if (kindFilter !== "all" && n.noteKind !== kindFilter) return false;
      if (!kw) return true;
      return (
        n.contentMd.toLowerCase().includes(kw) ||
        (n.quoteText ?? "").toLowerCase().includes(kw) ||
        String(n.pageNumber).includes(kw)
      );
    });
  }, [allNotes, kindFilter, searchQuery]);

  return (
    <div className="flex h-full flex-col gap-3 overflow-y-auto pr-0.5" data-testid="paper-notes-panel">
      {/* TL;DR Quick Card Section */}
      <div className="ks-glass-surface rounded-xl border p-2.5 text-xs">
        <div className="flex items-center justify-between gap-2">
          <button
            type="button"
            onClick={() => setTldrExpanded((v) => !v)}
            className="flex items-center gap-1.5 font-semibold text-foreground"
          >
            <Sparkles className="size-3.5 text-primary" />
            <span>{t("research.notes.tldrSummary")}</span>
          </button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="paper-notes-generate-tldr-btn"
            disabled={startingTldr}
            onClick={() => void handleGenerateTldr()}
            className="h-6 px-2 text-[11px]"
          >
            {startingTldr ? <Loader2 className="size-3 animate-spin" /> : null}
            {t("research.notes.generateTldr")}
          </Button>
        </div>

        {tldrExpanded && (
          <div className="mt-2 space-y-1.5" data-testid="paper-notes-tldr-card">
            {!tldr || !hasTldrContent ? (
              <p className="text-[11px] text-muted-foreground">
                {t("research.workspace.reading.tldrEmpty")}
              </p>
            ) : (
              <div className="space-y-1.5 text-[11px] leading-relaxed">
                {tldr.researchQuestion && (
                  <div>
                    <span className="font-semibold text-foreground">
                      {t("research.workspace.reading.tldrFields.researchQuestion")}:{" "}
                    </span>
                    <span className="text-muted-foreground">{tldr.researchQuestion}</span>
                  </div>
                )}
                {tldr.coreHypothesis && (
                  <div>
                    <span className="font-semibold text-foreground">
                      {t("research.workspace.reading.tldrFields.coreHypothesis")}:{" "}
                    </span>
                    <span className="text-muted-foreground">{tldr.coreHypothesis}</span>
                  </div>
                )}
                {tldr.methodology && (
                  <div>
                    <span className="font-semibold text-foreground">
                      {t("research.workspace.reading.tldrFields.methodology")}:{" "}
                    </span>
                    <span className="text-muted-foreground">{tldr.methodology}</span>
                  </div>
                )}
                {(
                  [
                    "datasetsAndBaselines",
                    "keyFindings",
                    "novelty",
                    "limitations",
                    "codeAndDataLinks",
                  ] as const
                ).map((fieldKey) => {
                  const list = tldr[fieldKey];
                  if (!list || list.length === 0) return null;
                  return (
                    <div key={fieldKey}>
                      <div className="font-semibold text-foreground">
                        {t(`research.workspace.reading.tldrFields.${fieldKey}`)}:
                      </div>
                      <ul className="list-disc space-y-0.5 pl-4 text-muted-foreground">
                        {list.map((item, idx) => (
                          <li key={idx}>{item}</li>
                        ))}
                      </ul>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        )}
      </div>

      {/* Actions Row */}
      <div className="flex flex-wrap items-center justify-between gap-1.5">
        <div className="flex flex-wrap items-center gap-1.5">
          <Button
            type="button"
            size="sm"
            data-testid="paper-notes-add-btn"
            onClick={openCreateForm}
            className="h-7 px-2.5 text-xs"
          >
            <Plus className="size-3.5" />
            {t("research.notes.addBtn")}
          </Button>
          {paper.projectIds.length > 0 && (
            <Link
              to={buildResearchProjectUrl(paper.projectIds[0], {
                tab: "reading",
                paperId: paper.id,
              })}
              data-testid="paper-notes-open-project-reading-link"
              className={cn(buttonVariants({ variant: "outline", size: "sm" }), "h-7 px-2 text-xs")}
            >
              <ExternalLink className="size-3" />
              {t("researchFlow.handoffs.openProjectWorkspace")}
            </Link>
          )}
        </div>
        <Button
          type="button"
          variant="outline"
          size="sm"
          data-testid="paper-notes-export-btn"
          disabled={exportMutation.isPending || totalNotesCount === 0}
          onClick={() => exportMutation.mutate()}
          className="h-7 px-2.5 text-xs"
        >
          <Download className="size-3.5" />
          {t("research.notes.exportMd")}
        </Button>
      </div>

      {panelError && (
        <div
          role="alert"
          data-testid="paper-notes-error"
          className="rounded-md border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive"
        >
          {panelError}
        </div>
      )}

      {exportNotice && (
        <div
          role="status"
          data-testid="paper-notes-export-success"
          className="flex items-center gap-1.5 rounded-md border border-emerald-500/40 bg-emerald-500/10 p-2 text-xs text-emerald-700 dark:text-emerald-300"
        >
          <CheckCircle2 className="size-3.5 shrink-0" />
          <span className="truncate">{exportNotice}</span>
        </div>
      )}

      {/* Search + Kind Filter Pills */}
      <Input
        data-testid="paper-notes-search-input"
        value={searchQuery}
        onChange={(e) => setSearchQuery(e.target.value)}
        placeholder={t("common.search")}
        className="h-7 text-xs"
      />

      <div className="flex flex-wrap gap-1">
        <button
          type="button"
          data-testid="paper-notes-filter-all"
          onClick={() => setKindFilter("all")}
          className={cn(
            "rounded-full border px-2 py-0.5 text-[11px] font-medium transition-colors",
            kindFilter === "all"
              ? "border-primary bg-primary/10 text-primary"
              : "border-border text-muted-foreground hover:text-foreground",
          )}
        >
          {t("research.notes.allKinds")}
        </button>
        {NOTE_KINDS.map((kind) => (
          <button
            key={kind}
            type="button"
            data-testid={`paper-notes-filter-${kind}`}
            onClick={() => setKindFilter(kind)}
            className={cn(
              "rounded-full border px-2 py-0.5 text-[11px] font-medium transition-colors",
              kindFilter === kind
                ? "border-primary bg-primary/10 text-primary"
                : "border-border text-muted-foreground hover:text-foreground",
            )}
          >
            {t(`research.notes.kinds.${kind}`)}
          </button>
        ))}
      </div>

      {/* Inline Create / Edit Form */}
      {(creatingNote || editingNote) && (
        <div
          data-testid="paper-note-form"
          className="ks-glass-surface space-y-2 rounded-xl border border-primary/40 p-2.5 text-xs"
        >
          <div className="grid grid-cols-2 gap-2">
            <div className="space-y-1">
              <Label className="text-[11px]">{t("reader.selection.noteKindLabel")}</Label>
              <Select
                data-testid="paper-note-kind-select"
                value={draftKind}
                onChange={(e) => setDraftKind(e.target.value as PaperNoteKind)}
                className="h-7 text-xs"
              >
                {NOTE_KINDS.map((k) => (
                  <option key={k} value={k}>
                    {t(`research.notes.kinds.${k}`)}
                  </option>
                ))}
              </Select>
            </div>
            <div className="space-y-1">
              <Label className="text-[11px]">{t("reader.selection.notePageLabel")}</Label>
              <Input
                type="number"
                min={1}
                data-testid="paper-note-page-input"
                value={draftPage}
                onChange={(e) => setDraftPage(Math.max(1, Number(e.target.value) || 1))}
                className="h-7 text-xs"
              />
            </div>
          </div>
          <div className="space-y-1">
            <Label className="text-[11px]">{t("reader.selection.noteQuoteLabel")}</Label>
            <Textarea
              rows={2}
              data-testid="paper-note-quote-input"
              value={draftQuote}
              onChange={(e) => setDraftQuote(e.target.value)}
              className="text-xs"
            />
          </div>
          <div className="space-y-1">
            <Label className="text-[11px]">{t("reader.selection.noteContentLabel")}</Label>
            <Textarea
              rows={3}
              data-testid="paper-note-content-input"
              value={draftContent}
              onChange={(e) => setDraftContent(e.target.value)}
              placeholder={t("reader.selection.noteContentPlaceholder")}
              className="text-xs"
            />
          </div>
          <div className="flex justify-end gap-1.5">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              onClick={() => {
                setCreatingNote(false);
                setEditingNote(null);
              }}
              className="h-7 px-2 text-xs"
            >
              {t("common.cancel")}
            </Button>
            <Button
              type="button"
              size="sm"
              data-testid="paper-note-save-btn"
              disabled={!draftContent.trim() || upsertMutation.isPending}
              onClick={() => upsertMutation.mutate()}
              className="h-7 px-2.5 text-xs"
            >
              {upsertMutation.isPending ? <Loader2 className="size-3 animate-spin" /> : null}
              {t("reader.selection.saveNoteAction")}
            </Button>
          </div>
        </div>
      )}

      {/* Notes List */}
      {notesQuery.isLoading ? (
        <div className="py-6 text-center text-xs text-muted-foreground">{t("common.loading")}</div>
      ) : notes.length === 0 ? (
        <div
          data-testid="paper-notes-empty"
          className="rounded-lg border border-dashed border-border p-4 text-center text-xs text-muted-foreground"
        >
          <FileText className="mx-auto mb-1.5 size-5 opacity-60" />
          <div className="font-medium text-foreground">{t("research.notes.empty")}</div>
          <p className="mt-1 text-[11px]">{t("research.notes.emptyDesc")}</p>
        </div>
      ) : (
        <div className="space-y-2" data-testid="paper-notes-list">
          {notes.map((note) => (
            <div
              key={note.id}
              data-testid={`paper-note-card-${note.id}`}
              className="ks-glass-surface space-y-1.5 rounded-xl border p-2.5 text-xs"
            >
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-1.5">
                  <button
                    type="button"
                    data-testid={`paper-note-jump-${note.id}`}
                    title={t("research.notes.jumpToPage", { page: note.pageNumber })}
                    onClick={() => onJumpToPage(note.pageNumber)}
                    className="rounded bg-primary/10 px-1.5 py-0.5 font-mono text-[11px] font-semibold text-primary hover:bg-primary/20"
                  >
                    {t("research.notes.pageLabel", { page: note.pageNumber })}
                  </button>
                  <Badge className="bg-muted text-[10px]">
                    {t(`research.notes.kinds.${note.noteKind}`)}
                  </Badge>
                </div>
                <div className="flex items-center gap-1">
                  <button
                    type="button"
                    aria-label={t("common.edit")}
                    data-testid={`paper-note-edit-${note.id}`}
                    onClick={() => openEditForm(note)}
                    className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                  >
                    <Pencil className="size-3" />
                  </button>
                  <button
                    type="button"
                    aria-label={t("common.delete")}
                    data-testid={`paper-note-delete-${note.id}`}
                    onClick={() => setConfirmDelete(note)}
                    className="rounded p-1 text-muted-foreground hover:bg-destructive/10 hover:text-destructive"
                  >
                    <Trash2 className="size-3" />
                  </button>
                </div>
              </div>

              {note.quoteText && (
                <blockquote className="border-l-2 border-primary/40 pl-2 text-[11px] italic text-muted-foreground">
                  {note.quoteText}
                </blockquote>
              )}
              <div
                data-testid={`paper-note-body-${note.id}`}
                className="text-xs leading-relaxed text-foreground"
              >
                <DocRenderer content={note.contentMd} autoResolveCitations={false} />
              </div>
            </div>
          ))}
        </div>
      )}

      <ConfirmModal
        isOpen={Boolean(confirmDelete)}
        title={t("common.delete")}
        description={t("research.notes.deleteConfirm")}
        isPending={deleteMutation.isPending}
        onCancel={() => setConfirmDelete(null)}
        onConfirm={() => {
          if (confirmDelete) deleteMutation.mutate(confirmDelete.id);
        }}
      />
    </div>
  );
}
