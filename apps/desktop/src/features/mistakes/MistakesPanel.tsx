import { useStudyArea } from "@/features/studyCapture/areas";
import { useEffect, useId, useMemo, useRef, useState, type Dispatch, type Ref, type SetStateAction } from "react";
import { useSearchParams } from "react-router";
import { RetestControls, useRetestBatches } from "@/features/practice/RetestControls";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  ArrowRight,
  Camera,
  Download,
  Eye,
  FolderOpen,
  Play,
  Sparkles,
  Stethoscope,
  Wand2,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/common";
import { DocRenderer } from "@/components/DocRenderer";
import { DocExcerpt } from "@/components/DocExcerpt";
import { ExportDialog } from "@/components/ExportModal";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { VirtualizedList } from "@/components/VirtualizedList";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader } from "@/components/ui/card";
import { StudySelect } from "@/components/StudySelect";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { SpecializedAgentModal } from "@/features/tutor/SpecializedAgentModal";
import type { AgentSessionSnapshot } from "@/lib/agentIpc";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type KnowledgePointView,
  type Material,
  type MistakeErrorType,
  type MistakeStatus,
  type MistakeView,
  type QuestionSource,
} from "@/lib/ipc";
import {
  invalidateAfterMistakeMutation,
  invalidateHomeDashboard,
} from "@/lib/learningCacheSync";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";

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

function MistakeStudyCard({ mistake, busy, children, targetRef }: {
  mistake: MistakeView; busy: boolean; children: React.ReactNode;
  targetRef?: Ref<HTMLDivElement>;
}) {
  const studyArea = useStudyArea(!busy && mistake.questionId ? {
    kind: "practice", entityId: mistake.questionId, courseId: mistake.courseId,
  } : null);
  return (
    <Card ref={targetRef} tabIndex={targetRef ? -1 : undefined}
      className={targetRef ? "scroll-mt-4 ring-2 ring-primary/60 ring-inset" : undefined}
      data-study-area={studyArea} data-testid={`mistake-card-${mistake.id}`}>
      {children}
    </Card>
  );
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
  const openTutor = useTutorDrawerStore((s) => s.openTutor);

  const effectiveCourseId = courseId ?? materials[0]?.courseId ?? null;
  const effectiveOutLang = i18n.language.startsWith("zh") ? "zh-CN" : "en-US";

  const [statusFilter, setStatusFilter] = useState<MistakeStatus | "">("");
  const [errorTypeFilter, setErrorTypeFilter] = useState<MistakeErrorType | "">("");
  const [params] = useSearchParams();
  const targetId = params.get("mistakeId");
  const targetRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!targetId) return;
    setStatusFilter("");
    setErrorTypeFilter("");
  }, [targetId]);
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);

  // Photo/OCR capture state
  const photoPanelId = useId();
  const [photoOpen, setPhotoOpen] = useState(false);
  const [imagePath, setImagePath] = useState("");
  const [photoKpId, setPhotoKpId] = useState("");
  const [photoNotes, setPhotoNotes] = useState("");
  const [photoError, setPhotoError] = useState<string | null>(null);
  const [photoWarnings, setPhotoWarnings] = useState<string[]>([]);

  // Per-mistake notes draft, image preview, per-item pending trackers, and error feedback
  const [noteDrafts, setNoteDrafts] = useState<Record<string, string>>({});
  const [imagePreviews, setImagePreviews] = useState<Record<string, string>>({});
  const [updatingById, setUpdatingById] = useState<Record<string, number>>({});
  const [savingNotesById, setSavingNotesById] = useState<Record<string, number>>({});
  const [classifyingById, setClassifyingById] = useState<Record<string, number>>({});
  const [generatingVariantById, setGeneratingVariantById] = useState<Record<string, number>>({});
  const [actionError, setActionError] = useState<string | null>(null);

  const incPending = (
    setter: Dispatch<SetStateAction<Record<string, number>>>,
    id: string,
  ) => {
    setter((prev) => ({ ...prev, [id]: (prev[id] ?? 0) + 1 }));
  };

  const decPending = (
    setter: Dispatch<SetStateAction<Record<string, number>>>,
    id: string,
  ) => {
    setter((prev) => {
      const nextCount = (prev[id] ?? 0) - 1;
      if (nextCount > 0) return { ...prev, [id]: nextCount };
      const copy = { ...prev };
      delete copy[id];
      return copy;
    });
  };

  // Export modal state
  const [exportOpen, setExportOpen] = useState(false);

  // Misconception Diagnostician modal & session-discovered rule insights
  const [diagnoseTargetId, setDiagnoseTargetId] = useState<string | null>(null);
  const [diagnoseSnapshot, setDiagnoseSnapshot] = useState<MistakeView | null>(null);
  const [ruleInsights, setRuleInsights] = useState<
    Record<string, { flawedRule?: string | null; invariantRule?: string | null }>
  >({});

  const captureRuleInsights = (mistakeId: string, snapshot: AgentSessionSnapshot) => {
    if (snapshot.flawedRule?.trim() || snapshot.invariantRule?.trim()) {
      setRuleInsights((prev) => ({
        ...prev,
        [mistakeId]: {
          flawedRule: snapshot.flawedRule ?? prev[mistakeId]?.flawedRule ?? null,
          invariantRule: snapshot.invariantRule ?? prev[mistakeId]?.invariantRule ?? null,
        },
      }));
    }
  };

  const mistakeFilter = {
    courseId: planId ? null : effectiveCourseId,
    materialId: materialId ?? null,
    planId: planId ?? null,
    status: statusFilter || null,
    errorType: errorTypeFilter || null,
  };
  const mistakesQuery = useQuery({
    queryKey: ["mistakes", mistakeFilter],
    queryFn: async () => (await api.mistakesList(mistakeFilter)) ?? [],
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

  const photoMutation = useMutation({
    mutationFn: () => {
      if (!effectiveCourseId) {
        throw new Error(t("mistakes.photo.noCourseError"));
      }
      return api.mistakeCreateFromImage({
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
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
        invalidateAfterMistakeMutation(qc, { includeUsage: true }),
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
    onMutate: (req) => {
      setActionError(null);
      incPending(setUpdatingById, req.mistakeId);
      if (req.notes !== undefined) {
        incPending(setSavingNotesById, req.mistakeId);
      }
    },
    onSuccess: async (_saved, req) => {
      await invalidateAfterMistakeMutation(qc);
      if (req.notes !== undefined) {
        setNoteDrafts((prev) => {
          if (prev[req.mistakeId] !== req.notes) return prev;
          const copy = { ...prev };
          delete copy[req.mistakeId];
          return copy;
        });
      }
    },
    onError: (err) => setActionError(errorText(err)),
    onSettled: (_data, _err, req) => {
      decPending(setUpdatingById, req.mistakeId);
      if (req.notes !== undefined) {
        decPending(setSavingNotesById, req.mistakeId);
      }
    },
  });

  const classifyAllMutation = useMutation({
    mutationFn: () =>
      api.taskStartSkill(
        {
          skillId: "ks.mistakes.classify",
          scopeKind,
          scopeId,
          outLang: effectiveOutLang,
          ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: () => setActionError(null),
    onSuccess: (task) => {
      void qc.invalidateQueries({ queryKey: ["tasks"] });
      void invalidateHomeDashboard(qc);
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
          ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: (mistakeId) => {
      setActionError(null);
      incPending(setClassifyingById, mistakeId);
    },
    onSuccess: (task) => {
      void qc.invalidateQueries({ queryKey: ["tasks"] });
      void invalidateHomeDashboard(qc);
      openDrawer(task.id);
    },
    onError: (err) => setActionError(errorText(err)),
    onSettled: (_data, _err, mistakeId) => {
      decPending(setClassifyingById, mistakeId);
    },
  });

  const variantMutation = useMutation({
    mutationFn: (mistakeId: string) =>
      api.mistakeGenerateVariants(
        {
          mistakeId,
          count: 2,
          difficulty: "intermediate",
          outLang: effectiveOutLang,
          ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
        },
        (ev) => applyTaskEventToCache(qc, ev),
      ),
    onMutate: (mistakeId) => {
      setActionError(null);
      incPending(setGeneratingVariantById, mistakeId);
    },
    onSuccess: (task) => {
      void qc.invalidateQueries({ queryKey: ["tasks"] });
      void invalidateHomeDashboard(qc);
      openDrawer(task.id);
    },
    onError: (err) => setActionError(errorText(err)),
    onSettled: (_data, _err, mistakeId) => {
      decPending(setGeneratingVariantById, mistakeId);
    },
  });

  const handleBrowsePhoto = async () => {
    setPhotoError(null);
    try {
      const selected = await open({
        multiple: false,
        filters: [
          {
            name: t("mistakes.photo.filterName"),
            extensions: ["png", "jpg", "jpeg", "webp", "bmp", "gif", "tiff"],
          },
        ],
      });
      const picked = Array.isArray(selected) ? selected[0] : selected;
      if (typeof picked === "string" && picked.trim()) {
        setImagePath(picked.trim());
      }
    } catch (err) {
      setPhotoError(errorText(err));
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

  const mistakes = useMemo(() => mistakesQuery.data ?? [], [mistakesQuery.data]);
  // Pin the requested card before virtualization so it mounts even if it
  // was originally hundreds of rows below the viewport.
  const target = targetId ? mistakes.find(m => m.id === targetId) : undefined;
  const visibleMistakes = useMemo(() => target && target !== mistakes[0]
    ? [target, ...mistakes.filter(m => m.id !== target.id)] : mistakes, [mistakes, target]);
  const foundId = target?.id;
  useEffect(() => {
    if (!foundId) return;
    // Let the measured list replace its provisional rows before focusing.
    const frame = requestAnimationFrame(() => {
      targetRef.current?.focus({ preventScroll: true });
      targetRef.current?.scrollIntoView?.({ block: "start" });
    });
    return () => cancelAnimationFrame(frame);
  }, [foundId]);
  const knowledgePoints: KnowledgePointView[] = useMemo(() => kpQuery.data ?? [], [kpQuery.data]);
  const kpById = useMemo(() => new Map(knowledgePoints.map((kp) => [kp.id, kp])), [knowledgePoints]);
  const batches = useRetestBatches(mistakes, materialId, planId);
  const liveDiagnoseTarget = useMemo(() => {
    if (!diagnoseTargetId) return null;
    return mistakes.find((m) => m.id === diagnoseTargetId) ?? diagnoseSnapshot;
  }, [diagnoseSnapshot, diagnoseTargetId, mistakes]);

  const closeDiagnoseModal = () => {
    setDiagnoseTargetId(null);
    setDiagnoseSnapshot(null);
  };

  return (
    <div className="space-y-4" data-testid="mistakes-panel">
      {/* Header & Top Action Bar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h2 className="text-lg font-semibold">{t("mistakes.title")}</h2>
          {mistakes.length === 0 && <p className="ks-hint">{t("mistakes.desc")}</p>}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant={photoOpen ? "secondary" : "outline"}
            size="sm"
            data-testid="mistake-photo-toggle"
            aria-controls={photoPanelId}
            aria-expanded={photoOpen}
            disabled={photoMutation.isPending}
            onClick={() => setPhotoOpen((open) => !open)}
          >
            <Camera className="size-4" />
            {t("mistakes.photo.title")}
          </Button>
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
            onClick={() => setExportOpen(true)}
          >
            <Download className="size-4" />
            {t("mistakes.export.action")}
          </Button>
        </div>
      </div>

      <SkillAddonSelector
        stage="mistakes"
        scopeKind={scopeKind}
        selectedIds={addonSkillIds}
        onChange={setAddonSkillIds}
        compact
      />

      {/* Photo / OCR Capture Card */}
      <Card id={photoPanelId} hidden={!photoOpen} data-testid="mistake-photo-upload-card">
        <CardHeader className="pb-3">
          <CardDescription>{t("mistakes.photo.desc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-3">
          <div className="grid gap-3 @min-[720px]/workspace:grid-cols-3">
            <div className="space-y-1.5 @min-[720px]/workspace:col-span-2">
              <Label htmlFor="mistake-photo-path">{t("mistakes.photo.pathLabel")}</Label>
              <div className="flex min-w-0 gap-2">
                <Input
                  className="min-w-0"
                  id="mistake-photo-path"
                  disabled={photoMutation.isPending}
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
                  disabled={photoMutation.isPending}
                  onClick={() => void handleBrowsePhoto()}
                >
                  <FolderOpen className="size-4" />
                  {t("mistakes.photo.browse")}
                </Button>
              </div>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="mistake-photo-kp">{t("mistakes.photo.kpLabel")}</Label>
              <StudySelect
                id="mistake-photo-kp"
                disabled={photoMutation.isPending}
                value={photoKpId}
                onChange={(e) => setPhotoKpId(e.target.value)}
                items={knowledgePoints}
                emptyLabel={t("mistakes.photo.kpNone")}
              />
            </div>
          </div>

          <div className="flex flex-wrap items-end gap-3">
            <div className="min-w-[220px] flex-1 space-y-1.5">
              <Label htmlFor="mistake-photo-notes">{t("mistakes.card.notesLabel")}</Label>
              <Input
                id="mistake-photo-notes"
                disabled={photoMutation.isPending}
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
        </CardContent>
      </Card>

      {photoError && (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
        >
          {photoError}
        </div>
      )}

      {photoWarnings.length > 0 && (
        <div
          role="status"
          data-testid="mistake-photo-warnings"
          className="flex items-start gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-2.5 text-xs text-amber-800 dark:text-amber-300"
        >
          <AlertTriangle className="mt-0.5 size-4 shrink-0" />
          <div className="space-y-0.5">
            {Array.from(
              new Set(
                photoWarnings
                  .map((w) =>
                    w === "vision_skipped_ocr_only"
                      ? t("mistakes.photo.ocrOnlyNotice")
                      : w.trim(),
                  )
                  .filter(Boolean),
              ),
            ).map((msg, idx) => (
              <div key={idx}>{msg}</div>
            ))}
          </div>
        </div>
      )}

      {/* Filters */}
      <div className="flex flex-wrap items-center gap-3">
        <Select
          aria-label={t("mistakes.filters.allStatus")}
          data-testid="mistakes-filter-status"
          value={statusFilter}
          onChange={(e) => setStatusFilter(e.target.value as MistakeStatus | "")}
          className="h-9 min-w-0 max-w-[180px] flex-1"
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
          className="h-9 min-w-0 max-w-[220px] flex-1"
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
      {targetId && !target && !statusFilter && !errorTypeFilter && mistakesQuery.isSuccess && !mistakesQuery.isFetching && (
        <p role="status" className="ks-hint">{t("mistakes.searchTargetMissing")}</p>
      )}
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
        <VirtualizedList
          key={targetId}
          items={visibleMistakes}
          getItemKey={(m) => m.id}
          estimatedItemHeight={320}
          gap={16}
          overscan={4}
          virtualizeThreshold={30}
          maxHeight="72vh"
          testId="mistakes-virtualized-list"
          fallbackClassName="space-y-4"
          renderItem={(m) => {
            const draftNotes = noteDrafts[m.id] ?? m.notes ?? "";
            const previewUri = imagePreviews[m.id];
            const isUpdatingThis = Boolean(updatingById[m.id]);
            const isSavingNotesThis = Boolean(savingNotesById[m.id]);
            const isClassifyingThis = Boolean(classifyingById[m.id]);
            const isGeneratingVariantThis = Boolean(generatingVariantById[m.id]);

            return (
              <MistakeStudyCard mistake={m} targetRef={m.id === targetId ? targetRef : undefined}
                busy={isClassifyingThis || isGeneratingVariantThis || isUpdatingThis}>
                <CardHeader className="pb-3">
                  <div className="flex flex-wrap items-start justify-between gap-2">
                    <div className="flex flex-wrap items-center gap-1.5">
                      <Badge className="bg-muted">
                        {MISTAKE_ERROR_TYPES.includes(m.errorType as MistakeErrorType)
                          ? t(`mistakes.errorTypes.${m.errorType}`)
                          : m.errorType}
                      </Badge>
                      {m.kpTitle && <Badge className="max-w-full whitespace-normal bg-primary/10 text-primary [overflow-wrap:anywhere]" title={m.kpTitle}><DocExcerpt text={m.kpTitle} /></Badge>}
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
                        disabled={isUpdatingThis}
                        onChange={(e) =>
                          updateMutation.mutate({
                            mistakeId: m.id,
                            status: e.target.value as MistakeStatus,
                          })
                        }
                        className={`h-8 w-auto text-xs ${statusBadgeClass(m.status)}`}
                      >
                        {MISTAKE_STATUSES.map((st) => (
                          <option key={st} value={st}>
                            {t(`mistakes.status.${st}`)}
                          </option>
                        ))}
                      </Select>
                    </div>
                  </div>
                </CardHeader>

                <CardContent className="space-y-3">
                  <div className="ks-glass-surface rounded-xl border p-3 text-sm">
                    <DocRenderer content={m.stem} autoResolveCitations={false} />
                  </div>
                  <div className="flex flex-wrap items-center gap-1 text-muted-foreground">
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="px-2 text-xs"
                      data-testid={`mistake-deep-diagnose-${m.id}`}
                      onClick={() => {
                        setDiagnoseTargetId(m.id);
                        setDiagnoseSnapshot(m);
                      }}
                    >
                      <Stethoscope className="size-3.5 text-rose-600 dark:text-rose-400" />
                      {t("p2Learning.deepDiagnoseBtn")}
                    </Button>

                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="px-2 text-xs"
                      data-testid={`mistake-classify-${m.id}`}
                      disabled={isClassifyingThis}
                      onClick={() => classifyOneMutation.mutate(m.id)}
                    >
                      <Sparkles className="size-3.5" />
                      {t("mistakes.card.classifyOne")}
                    </Button>

                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="px-2 text-xs"
                      data-testid={`mistake-variant-${m.id}`}
                      disabled={isGeneratingVariantThis}
                      onClick={() => variantMutation.mutate(m.id)}
                    >
                      <Wand2 className="size-3.5" />
                      {isGeneratingVariantThis
                        ? t("mistakes.card.generatingVariant")
                        : t("mistakes.card.generateVariant")}
                    </Button>

                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="px-2 text-xs"
                      data-testid={`mistake-ask-tutor-${m.id}`}
                      onClick={() =>
                        openTutor({
                          scopeType: planId
                            ? "plan"
                            : materialId
                              ? "material"
                              : effectiveCourseId
                                ? "course"
                                : "global",
                          scopeId: planId ?? materialId ?? effectiveCourseId ?? null,
                          materialId: materialId ?? null,
                          kpId: m.kpId,
                          mistakeId: m.id,
                          label: m.kpTitle ?? m.stem.slice(0, 48),
                        })
                      }
                    >
                      <Sparkles className="size-3.5 text-primary" />
                      {t("tutor.askAction")}
                    </Button>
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

                  {(() => {
                    const flawed = ruleInsights[m.id]?.flawedRule ?? m.flawedRule ?? null;
                    const invariant =
                      ruleInsights[m.id]?.invariantRule ?? m.invariantRule ?? null;
                    if (!flawed?.trim() && !invariant?.trim()) return null;
                    return (
                      <div
                        data-testid={`mistake-rule-insights-${m.id}`}
                        className="flex flex-wrap items-center gap-2 rounded-lg border border-border bg-muted/25 px-3 py-2 text-xs"
                      >
                        {flawed?.trim() && (
                          <Badge className="border-rose-500/30 bg-rose-500/10 text-rose-800 dark:text-rose-200">
                            <span className="mr-1 font-semibold">
                              {t("p2Learning.flawedRuleLabel")}:
                            </span>
                            <span className="line-through decoration-rose-500/60">
                              {flawed.trim()}
                            </span>
                          </Badge>
                        )}
                        {flawed?.trim() && invariant?.trim() && (
                          <ArrowRight className="size-3.5 shrink-0 text-muted-foreground" />
                        )}
                        {invariant?.trim() && (
                          <Badge className="border-emerald-500/30 bg-emerald-500/10 text-emerald-800 dark:text-emerald-200">
                            <span className="mr-1 font-semibold">
                              {t("p2Learning.invariantRuleLabel")}:
                            </span>
                            <span>{invariant.trim()}</span>
                          </Badge>
                        )}
                      </div>
                    );
                  })()}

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
                    <div className="flex flex-col gap-2 @min-[540px]/workspace:flex-row @min-[540px]/workspace:items-start">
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
                        disabled={isUpdatingThis}
                        onClick={() =>
                          updateMutation.mutate({
                            mistakeId: m.id,
                            notes: draftNotes,
                          })
                        }
                      >
                        {isSavingNotesThis
                          ? t("mistakes.card.savingNotes")
                          : t("mistakes.card.saveNotes")}
                      </Button>
                    </div>
                  </div>

                  {m.kpId && (
                    <RetestControls
                      unfinished={batches.get(m.kpId)}
                      scope={{
                        courseId: m.courseId,
                        kpId: m.kpId,
                        ...(planId ? { planId } : {}),
                        ...(materialId ? { materialId } : {}),
                      }}
                      kpById={kpById}
                    />
                  )}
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
              </MistakeStudyCard>
            );
          }}
        />
      )}

      <SpecializedAgentModal
        isOpen={Boolean(liveDiagnoseTarget)}
        onClose={closeDiagnoseModal}
        agentId="misconception-diagnostician"
        title={liveDiagnoseTarget?.kpTitle ?? liveDiagnoseTarget?.stem.slice(0, 48) ?? null}
        scopeKind="mistake"
        scopeId={liveDiagnoseTarget?.id ?? null}
        questionId={liveDiagnoseTarget?.questionId ?? null}
        kpId={liveDiagnoseTarget?.kpId ?? null}
        mistakeId={liveDiagnoseTarget?.id ?? null}
        learnerDraft={liveDiagnoseTarget?.notes ?? null}
        onSnapshotUpdate={(snap) => {
          if (liveDiagnoseTarget) {
            captureRuleInsights(liveDiagnoseTarget.id, snap);
          }
        }}
        onCompleted={(snap) => {
          if (liveDiagnoseTarget) {
            captureRuleInsights(liveDiagnoseTarget.id, snap);
          }
        }}
        onStartVariantPractice={
          liveDiagnoseTarget
            ? () => {
                const target =
                  mistakes.find((m) => m.id === liveDiagnoseTarget.id) ?? liveDiagnoseTarget;
                closeDiagnoseModal();
                if (target.variantQuestionIds.length > 0 && onOpenPractice) {
                  onOpenPractice({
                    source: "variant",
                    questionId: target.variantQuestionIds[0],
                  });
                } else {
                  variantMutation.mutate(target.id);
                }
              }
            : undefined
        }
      />

      <ExportDialog
        isOpen={exportOpen}
        onClose={() => setExportOpen(false)}
        sessionKey={`mistakes:${scopeKind}:${scopeId}:${statusFilter}:${errorTypeFilter}`}
        title={t("mistakes.export.title")}
        subtitle={t("mistakes.export.desc")}
        defaultFileNameBase="mistakes-notebook"
        submitLabel={t("mistakes.export.submit")}
        disabledSubmit={mistakes.length === 0}
        testIds={{
          backdrop: "mistake-export-modal-backdrop",
          modal: "mistake-export-modal",
          formatPrefix: "mistake-export-format",
          toolsStatus: "mistake-export-tools-status",
          recheckTools: "mistake-export-recheck-tools",
          toolsError: "mistake-export-tools-error",
          includeCitations: "mistake-export-include-citations",
          outputPath: "mistake-export-path-input",
          browseBtn: "mistake-export-browse-btn",
          toolMissingBanner: "mistake-export-tool-missing-banner",
          fontsWarning: "mistake-export-fonts-warning",
          error: "mistake-export-error",
          success: "mistake-export-success",
          cancelBtn: "mistake-export-cancel-btn",
          submitBtn: "mistake-export-submit-btn",
        }}
        onExport={({ format, outputPath, includeCitations }) =>
          api.mistakeExport({
            ...mistakeFilter,
            format,
            outputPath,
            includeCitations,
            title: null,
          })
        }
      />
    </div>
  );
}
