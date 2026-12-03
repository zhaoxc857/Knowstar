import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  Camera,
  CheckCircle2,
  Download,
  Eye,
  FolderOpen,
  Play,
  Sparkles,
  Wand2,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/common";
import { DocRenderer } from "@/components/DocRenderer";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type ExportFormat,
  type ExportResult,
  type KnowledgePointView,
  type Material,
  type MistakeErrorType,
  type MistakeStatus,
  type MistakeView,
  type QuestionSource,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

export interface MistakesPanelProps {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  materials: Material[];
  onOpenPractice?: (opts?: { source?: QuestionSource; questionId?: string }) => void;
}

const MISTAKE_STATUSES: readonly MistakeStatus[] = ["open", "reviewed", "resolved"] as const;
const MISTAKE_ERROR_TYPES: readonly MistakeErrorType[] = [
  "concept_unclear",
  "misread_question",
  "calculation_error",
  "method_unknown",
  "knowledge_gap",
] as const;

const EXPORT_FORMATS: readonly ExportFormat[] = ["markdown", "markdown_zip", "docx", "pdf"] as const;
const EXPORT_EXT: Record<ExportFormat, string> = {
  markdown: "md",
  markdown_zip: "zip",
  docx: "docx",
  pdf: "pdf",
};

function statusBadgeClass(status: MistakeStatus): string {
  switch (status) {
    case "open":
      return "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300";
    case "reviewed":
      return "border-sky-500/40 bg-sky-500/10 text-sky-800 dark:text-sky-300";
    case "resolved":
      return "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300";
  }
}

function localizeMistakeReason(
  raw: string,
  t: (key: string) => string,
): string {
  const trimmed = raw.trim();
  const key = trimmed.toLowerCase();
  if (key === "wrong_attempt" || key === "photo_ocr" || key === "manual_entry") {
    return t(`mistakes.reasons.${key}`);
  }
  return trimmed;
}

export function MistakesPanel({
  scopeKind,
  scopeId,
  courseId,
  materialId,
  planId,
  materials,
  onOpenPractice,
}: MistakesPanelProps) {
  const { t, i18n } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const effectiveCourseId = courseId ?? materials[0]?.courseId ?? null;
  const effectiveOutLang = i18n.language.startsWith("zh") ? "zh-CN" : "en-US";

  const [statusFilter, setStatusFilter] = useState<MistakeStatus | "">("");
  const [errorTypeFilter, setErrorTypeFilter] = useState<MistakeErrorType | "">("");

  // Photo/OCR capture state
  const [imagePath, setImagePath] = useState("");
  const [photoKpId, setPhotoKpId] = useState("");
  const [photoNotes, setPhotoNotes] = useState("");
  const [photoError, setPhotoError] = useState<string | null>(null);
  const [photoWarnings, setPhotoWarnings] = useState<string[]>([]);

  // Per-mistake notes draft, image preview, and error feedback
  const [noteDrafts, setNoteDrafts] = useState<Record<string, string>>({});
  const [imagePreviews, setImagePreviews] = useState<Record<string, string>>({});
  const [actionError, setActionError] = useState<string | null>(null);

  // Export modal state
  const [exportOpen, setExportOpen] = useState(false);
  const [exportFormat, setExportFormat] = useState<ExportFormat>("markdown");
  const [exportPath, setExportPath] = useState("mistakes-notebook.md");
  const [exportResult, setExportResult] = useState<ExportResult | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);

  const mistakesQuery = useQuery({
    queryKey: [
      "mistakes",
      {
        courseId: planId ? null : effectiveCourseId,
        planId: planId ?? null,
        status: statusFilter || null,
        errorType: errorTypeFilter || null,
      },
    ],
    queryFn: async () =>
      (await api.mistakesList({
        courseId: planId ? null : effectiveCourseId,
        planId: planId ?? null,
        status: statusFilter || null,
        errorType: errorTypeFilter || null,
      })) ?? [],
    enabled: Boolean(effectiveCourseId || planId),
  });

  const kpQuery = useQuery({
    queryKey: ["knowledgePoints", { courseId: effectiveCourseId, materialId: materialId ?? null }],
    queryFn: async () =>
      (await api.knowledgePointsList({
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
      })) ?? [],
    enabled: Boolean(effectiveCourseId || materialId),
  });

  const toolsQuery = useQuery({
    queryKey: ["exportToolsStatus"],
    queryFn: api.exportCheckTools,
    enabled: exportOpen,
  });

  const photoMutation = useMutation({
    mutationFn: () => {
      if (!effectiveCourseId) {
        throw new Error(t("mistakes.photo.noCourseError"));
      }
      return api.mistakeCreateFromImage({
        courseId: effectiveCourseId,
        imagePath: imagePath.trim(),
        kpId: photoKpId || null,
        notes: photoNotes.trim() || null,
      });
    },
    onMutate: () => {
      setPhotoError(null);
      setPhotoWarnings([]);
    },
    onSuccess: async (res) => {
      setImagePath("");
      setPhotoKpId("");
      setPhotoNotes("");
      setPhotoWarnings(res.warnings ?? []);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["mistakes"] }),
        qc.invalidateQueries({ queryKey: ["knowledgeGraph"] }),
        qc.invalidateQueries({ queryKey: ["questions"] }),
      ]);
    },
    onError: (err) => setPhotoError(errorText(err)),
  });

  const updateMutation = useMutation({
    mutationFn: (req: {
      mistakeId: string;
      status?: MistakeStatus | null;
      notes?: string | null;
      errorType?: MistakeErrorType | null;
    }) => api.mistakeUpdateStatus(req),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["mistakes"] }),
        qc.invalidateQueries({ queryKey: ["knowledgeGraph"] }),
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const classifyAllMutation = useMutation({
    mutationFn: () =>
      api.taskStartSkill(
        {
          skillId: "ks.mistakes.classify",
          scopeKind,
          scopeId,
          outLang: effectiveOutLang,
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => setActionError(null),
    onSuccess: (task) => {
      openDrawer(task.id);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const classifyOneMutation = useMutation({
    mutationFn: (mistakeId: string) =>
      api.mistakeClassify(
        {
          mistakeId,
          outLang: effectiveOutLang,
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => setActionError(null),
    onSuccess: (task) => {
      openDrawer(task.id);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const variantMutation = useMutation({
    mutationFn: (mistakeId: string) =>
      api.mistakeGenerateVariants(
        {
          mistakeId,
          count: 2,
          difficulty: "intermediate",
          outLang: effectiveOutLang,
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => setActionError(null),
    onSuccess: (task) => {
      openDrawer(task.id);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const exportMutation = useMutation({
    mutationFn: () =>
      api.mistakeExport({
        courseId: planId ? null : effectiveCourseId,
        planId: planId ?? null,
        status: statusFilter || null,
        errorType: errorTypeFilter || null,
        format: exportFormat,
        outputPath: exportPath.trim(),
        includeCitations: true,
        title: null,
      }),
    onMutate: () => {
      setExportError(null);
      setExportResult(null);
    },
    onSuccess: (res) => {
      setExportResult(res);
    },
    onError: (err) => setExportError(errorText(err)),
  });

  const handleBrowsePhoto = async () => {
    setPhotoError(null);
    const selected = await open({
      multiple: false,
      filters: [
        {
          name: t("mistakes.photo.filterName"),
          extensions: ["png", "jpg", "jpeg", "webp", "bmp", "gif", "tiff"],
        },
      ],
    });
    if (typeof selected === "string" && selected) {
      setImagePath(selected);
    }
  };

  const handleToggleImagePreview = async (m: MistakeView) => {
    if (imagePreviews[m.id]) {
      setImagePreviews((prev) => {
        const copy = { ...prev };
        delete copy[m.id];
        return copy;
      });
      return;
    }
    try {
      const dataUri = await api.mistakeReadImage(m.id);
      setImagePreviews((prev) => ({ ...prev, [m.id]: dataUri }));
    } catch (err) {
      setActionError(errorText(err));
    }
  };

  const handlePickExportPath = async () => {
    const ext = EXPORT_EXT[exportFormat];
    const picked = await save({
      defaultPath: exportPath || `mistakes-notebook.${ext}`,
      filters: [{ name: exportFormat.toUpperCase(), extensions: [ext] }],
    });
    if (typeof picked === "string" && picked) {
      setExportPath(picked);
    }
  };

  const mistakes = useMemo(() => mistakesQuery.data ?? [], [mistakesQuery.data]);
  const knowledgePoints: KnowledgePointView[] = useMemo(() => kpQuery.data ?? [], [kpQuery.data]);

  const tools = toolsQuery.data;
  const formatUnavailable =
    (exportFormat === "docx" && tools && !tools.pandocAvailable) ||
    (exportFormat === "pdf" && tools && (!tools.pandocAvailable || !tools.typstAvailable));

  return (
    <div className="space-y-6" data-testid="mistakes-panel">
      {/* Header & Top Action Bar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold">{t("mistakes.title")}</h2>
          <p className="text-sm text-muted-foreground">{t("mistakes.desc")}</p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="mistakes-classify-all-btn"
            disabled={mistakes.length === 0 || classifyAllMutation.isPending}
            onClick={() => classifyAllMutation.mutate()}
          >
            <Sparkles className="size-4" />
            {classifyAllMutation.isPending ? t("mistakes.classifying") : t("mistakes.classifyAll")}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="mistakes-export-btn"
            disabled={mistakes.length === 0}
            onClick={() => {
              setExportError(null);
              setExportResult(null);
              setExportOpen(true);
            }}
          >
            <Download className="size-4" />
            {t("mistakes.export.action")}
          </Button>
        </div>
      </div>

      {/* Photo / OCR Capture Card */}
      <Card data-testid="mistake-photo-upload-card">
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-2 text-base">
            <Camera className="size-4 text-primary" />
            {t("mistakes.photo.title")}
          </CardTitle>
          <CardDescription>{t("mistakes.photo.desc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <div className="grid gap-3 md:grid-cols-3">
            <div className="space-y-1.5 md:col-span-2">
              <Label htmlFor="mistake-photo-path">{t("mistakes.photo.pathLabel")}</Label>
              <div className="flex gap-2">
                <Input
                  id="mistake-photo-path"
                  data-testid="mistake-photo-path-input"
                  value={imagePath}
                  onChange={(e) => setImagePath(e.target.value)}
                  placeholder={t("mistakes.photo.pathPlaceholder")}
                />
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  data-testid="mistake-photo-browse-btn"
                  onClick={() => void handleBrowsePhoto()}
                >
                  <FolderOpen className="size-4" />
                  {t("mistakes.photo.browse")}
                </Button>
              </div>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="mistake-photo-kp">{t("mistakes.photo.kpLabel")}</Label>
              <Select
                id="mistake-photo-kp"
                value={photoKpId}
                onChange={(e) => setPhotoKpId(e.target.value)}
              >
                <option value="">{t("mistakes.photo.kpNone")}</option>
                {knowledgePoints.map((kp) => (
                  <option key={kp.id} value={kp.id}>
                    {kp.title}
                  </option>
                ))}
              </Select>
            </div>
          </div>

          <div className="flex flex-wrap items-end gap-3">
            <div className="min-w-[220px] flex-1 space-y-1.5">
              <Label htmlFor="mistake-photo-notes">{t("mistakes.card.notesLabel")}</Label>
              <Input
                id="mistake-photo-notes"
                value={photoNotes}
                onChange={(e) => setPhotoNotes(e.target.value)}
                placeholder={t("mistakes.photo.notesPlaceholder")}
              />
            </div>

            <Button
              type="button"
              size="sm"
              data-testid="mistake-photo-submit-btn"
              disabled={!imagePath.trim() || !effectiveCourseId || photoMutation.isPending}
              onClick={() => photoMutation.mutate()}
            >
              <Camera className="size-4" />
              {photoMutation.isPending ? t("mistakes.photo.submitting") : t("mistakes.photo.submit")}
            </Button>
          </div>

          {photoError && (
            <div
              role="alert"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
            >
              {photoError}
            </div>
          )}

          {photoWarnings.length > 0 && (
            <div className="flex items-center gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-2.5 text-xs text-amber-800 dark:text-amber-300">
              <AlertTriangle className="size-4 shrink-0" />
              <span>{t("mistakes.photo.ocrOnlyNotice")}</span>
            </div>
          )}
        </CardContent>
      </Card>

      {/* Filters */}
      <div className="flex flex-wrap items-center gap-3">
        <Select
          aria-label={t("mistakes.filters.allStatus")}
          data-testid="mistakes-filter-status"
          value={statusFilter}
          onChange={(e) => setStatusFilter(e.target.value as MistakeStatus | "")}
          className="h-9 max-w-[180px]"
        >
          <option value="">{t("mistakes.filters.allStatus")}</option>
          {MISTAKE_STATUSES.map((st) => (
            <option key={st} value={st}>
              {t(`mistakes.status.${st}`)}
            </option>
          ))}
        </Select>

        <Select
          aria-label={t("mistakes.filters.allErrorTypes")}
          data-testid="mistakes-filter-error-type"
          value={errorTypeFilter}
          onChange={(e) => setErrorTypeFilter(e.target.value as MistakeErrorType | "")}
          className="h-9 max-w-[220px]"
        >
          <option value="">{t("mistakes.filters.allErrorTypes")}</option>
          {MISTAKE_ERROR_TYPES.map((et) => (
            <option key={et} value={et}>
              {t(`mistakes.errorTypes.${et}`)}
            </option>
          ))}
        </Select>
      </div>

      {actionError && (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
        >
          {actionError}
        </div>
      )}

      {/* Mistake List */}
      {mistakesQuery.isLoading ? (
        <div className="py-10 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
      ) : mistakesQuery.error ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
          {errorText(mistakesQuery.error)}
        </div>
      ) : mistakes.length === 0 ? (
        <EmptyState
          icon={AlertTriangle}
          title={t("mistakes.empty")}
          description={t("mistakes.emptyDesc")}
        />
      ) : (
        <div className="space-y-4">
          {mistakes.map((m) => {
            const draftNotes = noteDrafts[m.id] ?? m.notes ?? "";
            const previewUri = imagePreviews[m.id];

            return (
              <Card key={m.id} data-testid={`mistake-card-${m.id}`}>
                <CardHeader className="pb-3">
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Badge className={statusBadgeClass(m.status)}>
                        {t(`mistakes.status.${m.status}`)}
                      </Badge>
                      <Badge className="bg-muted">
                        {MISTAKE_ERROR_TYPES.includes(m.errorType as MistakeErrorType)
                          ? t(`mistakes.errorTypes.${m.errorType}`)
                          : m.errorType}
                      </Badge>
                      {m.kpTitle && <Badge className="bg-primary/10 text-primary">{m.kpTitle}</Badge>}
                      {m.sourceImagePath && (
                        <Badge className="bg-muted">
                          <Camera className="mr-1 size-3" />
                          {t("mistakes.card.photoSource")}
                        </Badge>
                      )}
                    </div>

                    <div className="flex flex-wrap items-center gap-1.5">
                      <Select
                        aria-label={t("mistakes.card.statusSelect")}
                        data-testid={`mistake-status-select-${m.id}`}
                        value={m.status}
                        onChange={(e) =>
                          updateMutation.mutate({
                            mistakeId: m.id,
                            status: e.target.value as MistakeStatus,
                          })
                        }
                        className="h-8 w-auto text-xs"
                      >
                        {MISTAKE_STATUSES.map((st) => (
                          <option key={st} value={st}>
                            {t(`mistakes.status.${st}`)}
                          </option>
                        ))}
                      </Select>

                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        data-testid={`mistake-classify-${m.id}`}
                        disabled={classifyOneMutation.isPending}
                        onClick={() => classifyOneMutation.mutate(m.id)}
                      >
                        <Sparkles className="size-3.5" />
                        {t("mistakes.card.classifyOne")}
                      </Button>

                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        data-testid={`mistake-variant-${m.id}`}
                        disabled={variantMutation.isPending}
                        onClick={() => variantMutation.mutate(m.id)}
                      >
                        <Wand2 className="size-3.5" />
                        {variantMutation.isPending
                          ? t("mistakes.card.generatingVariant")
                          : t("mistakes.card.generateVariant")}
                      </Button>
                    </div>
                  </div>
                </CardHeader>

                <CardContent className="space-y-3">
                  <div className="rounded-lg border border-border bg-background/60 p-3 text-sm">
                    <DocRenderer content={m.stem} autoResolveCitations={false} />
                  </div>

                  {m.sourceImagePath && (
                    <div className="space-y-2">
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        onClick={() => void handleToggleImagePreview(m)}
                      >
                        <Eye className="size-3.5" />
                        {previewUri ? t("mistakes.card.hidePhoto") : t("mistakes.card.showPhoto")}
                      </Button>
                      {previewUri && (
                        <img
                          src={previewUri}
                          alt={t("mistakes.card.photoSource")}
                          className="max-h-64 rounded-lg border border-border object-contain"
                        />
                      )}
                    </div>
                  )}

                  {(m.errorReason || m.diagnosis) && (
                    <div className="space-y-2 rounded-lg border border-amber-500/30 bg-amber-500/5 p-3.5 text-xs">
                      {m.errorReason && (
                        <div className="flex flex-wrap items-baseline gap-1.5 leading-relaxed">
                          <span className="shrink-0 font-semibold text-foreground">
                            {t("mistakes.card.reason")}:
                          </span>
                          <div className="min-w-0 flex-1">
                            <DocRenderer
                              content={localizeMistakeReason(m.errorReason, t)}
                              autoResolveCitations={false}
                              inline
                              className="text-xs"
                            />
                          </div>
                        </div>
                      )}
                      {m.diagnosis && (
                        <div className="space-y-1 border-t border-amber-500/20 pt-2">
                          <div className="font-semibold text-foreground">
                            {t("mistakes.card.diagnosis")}
                          </div>
                          <DocRenderer
                            content={m.diagnosis}
                            autoResolveCitations={false}
                            inline
                            className="text-xs"
                          />
                        </div>
                      )}
                    </div>
                  )}

                  {(m.answerKey || m.explanation) && (
                    <details className="rounded-lg border border-border bg-muted/30 p-3 text-xs">
                      <summary className="cursor-pointer font-medium">
                        {t("mistakes.card.referenceAnswer")}
                      </summary>
                      <div className="mt-2 space-y-1.5">
                        {m.answerKey && <DocRenderer content={m.answerKey} autoResolveCitations={false} />}
                        {m.explanation && (
                          <DocRenderer content={m.explanation} autoResolveCitations={false} />
                        )}
                      </div>
                    </details>
                  )}

                  {/* User notes */}
                  <div className="space-y-1.5">
                    <Label htmlFor={`mistake-notes-${m.id}`}>{t("mistakes.card.notesLabel")}</Label>
                    <div className="flex flex-col gap-2 sm:flex-row sm:items-start">
                      <Textarea
                        id={`mistake-notes-${m.id}`}
                        data-testid={`mistake-notes-input-${m.id}`}
                        rows={2}
                        value={draftNotes}
                        onChange={(e) =>
                          setNoteDrafts((prev) => ({ ...prev, [m.id]: e.target.value }))
                        }
                        placeholder={t("mistakes.card.notesPlaceholder")}
                        className="text-xs"
                      />
                      <Button
                        type="button"
                        size="sm"
                        variant="secondary"
                        data-testid={`mistake-notes-save-${m.id}`}
                        disabled={updateMutation.isPending}
                        onClick={() =>
                          updateMutation.mutate({
                            mistakeId: m.id,
                            notes: draftNotes,
                          })
                        }
                      >
                        {updateMutation.isPending
                          ? t("mistakes.card.savingNotes")
                          : t("mistakes.card.saveNotes")}
                      </Button>
                    </div>
                  </div>

                  {/* Variant practice links */}
                  {m.variantQuestionIds.length > 0 && (
                    <div className="flex flex-wrap items-center gap-2 border-t border-border pt-2.5">
                      <span className="text-xs font-medium text-muted-foreground">
                        {t("mistakes.card.variantsTitle", { count: m.variantQuestionIds.length })}
                      </span>
                      {m.variantQuestionIds.map((qId, idx) => (
                        <Button
                          key={qId}
                          type="button"
                          size="sm"
                          variant="outline"
                          data-testid={`mistake-practice-variant-${qId}`}
                          onClick={() =>
                            onOpenPractice?.({ source: "variant", questionId: qId })
                          }
                        >
                          <Play className="size-3.5" />
                          {t("mistakes.card.practiceVariant", { index: idx + 1 })}
                        </Button>
                      ))}
                    </div>
                  )}
                </CardContent>
              </Card>
            );
          })}
        </div>
      )}

      {/* Export Mistake Notebook Modal */}
      {exportOpen && (
        <div
          className="fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4"
          data-testid="mistake-export-modal"
          onClick={(e) => {
            if (e.target === e.currentTarget) setExportOpen(false);
          }}
        >
          <div className="w-full max-w-md rounded-xl border border-border bg-background p-5 shadow-2xl space-y-4">
            <div className="flex items-center justify-between">
              <h3 className="text-base font-semibold">{t("mistakes.export.title")}</h3>
              <Button
                type="button"
                variant="ghost"
                size="icon"
                aria-label={t("common.close")}
                onClick={() => setExportOpen(false)}
              >
                <X className="size-4" />
              </Button>
            </div>
            <p className="text-xs text-muted-foreground">{t("mistakes.export.desc")}</p>

            <div className="grid grid-cols-2 gap-2">
              {EXPORT_FORMATS.map((fmt) => (
                <button
                  key={fmt}
                  type="button"
                  onClick={() => {
                    setExportFormat(fmt);
                    setExportPath((prev) =>
                      prev.replace(/\.(md|zip|docx|pdf)$/i, `.${EXPORT_EXT[fmt]}`),
                    );
                  }}
                  className={cn(
                    "rounded-lg border px-3 py-2 text-left text-xs font-medium transition-colors",
                    exportFormat === fmt
                      ? "border-primary bg-primary/10 text-foreground"
                      : "border-border hover:bg-accent/50",
                  )}
                >
                  {fmt.toUpperCase()}
                </button>
              ))}
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="mistake-export-path">{t("export.outputPath")}</Label>
              <div className="flex gap-2">
                <Input
                  id="mistake-export-path"
                  data-testid="mistake-export-path-input"
                  value={exportPath}
                  onChange={(e) => setExportPath(e.target.value)}
                />
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => void handlePickExportPath()}
                >
                  <FolderOpen className="size-4" />
                </Button>
              </div>
            </div>

            {formatUnavailable && (
              <div className="rounded-lg border border-amber-500/40 bg-amber-500/10 p-2.5 text-xs text-amber-800 dark:text-amber-300">
                {t("errors.export_tool_missing")}
              </div>
            )}

            {exportError && (
              <div
                role="alert"
                className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
              >
                {exportError}
              </div>
            )}

            {exportResult && (
              <div
                data-testid="mistake-export-success"
                className="flex items-center gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-2.5 text-xs text-emerald-700 dark:text-emerald-300"
              >
                <CheckCircle2 className="size-4 shrink-0" />
                <span className="truncate">{exportResult.outputPath}</span>
              </div>
            )}

            <div className="flex justify-end gap-2">
              <Button type="button" variant="ghost" size="sm" onClick={() => setExportOpen(false)}>
                {t("common.close")}
              </Button>
              <Button
                type="button"
                size="sm"
                data-testid="mistake-export-submit-btn"
                disabled={!exportPath.trim() || exportMutation.isPending || Boolean(formatUnavailable)}
                onClick={() => exportMutation.mutate()}
              >
                <Download className="size-4" />
                {exportMutation.isPending ? t("export.exporting") : t("mistakes.export.submit")}
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
