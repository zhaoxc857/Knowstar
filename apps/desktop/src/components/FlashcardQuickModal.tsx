import { useEffect, useId, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { MathInputPreview } from "@/components/DocExcerpt";
import { createPortal } from "react-dom";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { BookmarkPlus, CheckCircle2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type FlashcardView } from "@/lib/ipc";
import { invalidateAfterFlashcardCreate } from "@/lib/learningCacheSync";

export interface FlashcardQuickModalProps {
  isOpen: boolean;
  onClose: () => void;
  initialFront?: string;
  initialBack?: string;
  source?: { page: number; sourceHash: string };
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  kpId?: string | null;
  onSaved?: (card: FlashcardView) => void;
}

export function FlashcardQuickModal({
  isOpen,
  onClose,
  initialFront = "",
  initialBack = "",
  source,
  courseId,
  materialId,
  planId,
  kpId,
  onSaved,
}: FlashcardQuickModalProps) {
  if (!isOpen) return null;
  const modal = (
    <FlashcardQuickModalInner
      key={`${initialFront}:${courseId ?? ""}:${materialId ?? ""}:${planId ?? ""}`}
      onClose={onClose}
      initialFront={initialFront}
      initialBack={initialBack}
      source={source}
      courseId={courseId}
      materialId={materialId}
      planId={planId}
      kpId={kpId}
      onSaved={onSaved}
    />
  );
  if (typeof document !== "undefined" && document.body) {
    return createPortal(modal, document.body);
  }
  return modal;
}

function FlashcardQuickModalInner({
  onClose,
  initialFront = "",
  initialBack = "",
  source,
  courseId,
  materialId,
  planId,
  kpId,
  onSaved,
}: Omit<FlashcardQuickModalProps, "isOpen">) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const titleId = useId();
  const frontId = useId();
  const backId = useId();
  const tagsId = useId();
  const courseSelectId = useId();

  const needsCourseSelector = !courseId && !materialId && !planId;

  const [front, setFront] = useState(initialFront);
  const [back, setBack] = useState(initialBack);
  const [tagsRaw, setTagsRaw] = useState("");
  const [selectedCourseId, setSelectedCourseId] = useState(courseId ?? "");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [savedCard, setSavedCard] = useState<FlashcardView | null>(null);

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: async () => (await api.courseList(false)) ?? [],
    enabled: needsCourseSelector,
  });

  useEffect(() => {
    if (needsCourseSelector && !selectedCourseId && (coursesQuery.data?.length ?? 0) > 0) {
      setSelectedCourseId(coursesQuery.data![0].id);
    }
  }, [coursesQuery.data, needsCourseSelector, selectedCourseId]);

  const createMutation = useMutation({
    mutationFn: async () => {
      const parsedTags = tagsRaw
        .split(/[,，]/)
        .map((s) => s.trim())
        .filter(Boolean);
      const resolvedCourseId = courseId ?? (selectedCourseId.trim() || null);
      const input = {
        courseId: resolvedCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        kpId: kpId ?? null,
        front: front.trim(),
        back: back.trim(),
        tags: parsedTags.length > 0 ? parsedTags : null,
      };
      return source ? api.flashcardCreate(input, source) : api.flashcardCreate(input);
    },
    onMutate: () => {
      setErrorMsg(null);
      setSavedCard(null);
    },
    onSuccess: async (card) => {
      setSavedCard(card);
      await invalidateAfterFlashcardCreate(qc);
      onSaved?.(card);
    },
    onError: (err) => setErrorMsg(errorText(err)),
  });

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !createMutation.isPending) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [createMutation.isPending, onClose]);

  const canSubmit =
    front.trim().length > 0 &&
    back.trim().length > 0 &&
    (!needsCourseSelector || selectedCourseId.trim().length > 0);
  const submitDisabled = !canSubmit || createMutation.isPending || Boolean(savedCard);

  const handleSubmit = () => {
    if (submitDisabled) return;
    createMutation.mutate();
  };

  const handleTextareaKeyDown = (e: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    if (
      e.key === "Enter" &&
      (e.ctrlKey || e.metaKey) &&
      !e.altKey &&
      !e.nativeEvent.isComposing &&
      e.keyCode !== 229
    ) {
      e.preventDefault();
      if (!submitDisabled) {
        handleSubmit();
      }
    }
  };

  return (
    <div
      data-testid="flashcard-quick-modal-backdrop"
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget && !createMutation.isPending) {
          onClose();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid="flashcard-quick-modal"
        className="flex max-h-[90vh] w-full max-w-lg flex-col overflow-hidden rounded-2xl border border-border bg-background shadow-2xl"
      >
        <div className="flex items-center justify-between gap-3 border-b border-border px-5 py-3.5">
          <div className="flex items-center gap-2">
            <BookmarkPlus className="size-4 text-primary" />
            <h2 id={titleId} className="text-base font-semibold">
              {t("reader.selection.flashcardTitle")}
            </h2>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.close")}
            disabled={createMutation.isPending}
            onClick={onClose}
          >
            <X className="size-4" />
          </Button>
        </div>

        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4">
          {needsCourseSelector && (
            <div className="space-y-1.5">
              <Label htmlFor={courseSelectId}>{t("reader.selection.course")}</Label>
              <Select
                id={courseSelectId}
                data-testid="flashcard-course-select"
                value={selectedCourseId}
                disabled={createMutation.isPending}
                onChange={(e) => {
                  setSelectedCourseId(e.target.value);
                  setSavedCard(null);
                }}
              >
                <option value="">{t("reader.selection.selectCourse")}</option>
                {(coursesQuery.data ?? []).map((c) => (
                  <option key={c.id} value={c.id}>
                    {c.title}
                  </option>
                ))}
              </Select>
              {coursesQuery.isSuccess && (coursesQuery.data?.length ?? 0) === 0 && (
                <p
                  data-testid="flashcard-no-courses-hint"
                  className="text-xs text-amber-600 dark:text-amber-400"
                >
                  {t("courses.empty")} — {t("courses.emptyDesc")}
                </p>
              )}
            </div>
          )}

          <div className="space-y-1.5">
            <Label htmlFor={frontId}>{t("reader.selection.front")}</Label>
            <Textarea
              id={frontId}
              data-testid="flashcard-front-input"
              rows={3}
              value={front}
              disabled={createMutation.isPending}
              onKeyDown={handleTextareaKeyDown}
              onChange={(e) => {
                setFront(e.target.value);
                setSavedCard(null);
              }}
            />
            <MathInputPreview text={front} />
          </div>

          <div className="space-y-1.5">
            <Label htmlFor={backId}>{t("reader.selection.back")}</Label>
            <Textarea
              id={backId}
              data-testid="flashcard-back-input"
              rows={4}
              value={back}
              disabled={createMutation.isPending}
              onKeyDown={handleTextareaKeyDown}
              onChange={(e) => {
                setBack(e.target.value);
                setSavedCard(null);
              }}
            />
            <MathInputPreview text={back} />
          </div>

          <div className="space-y-1.5">
            <Label htmlFor={tagsId}>{t("reader.selection.tags")}</Label>
            <Input
              id={tagsId}
              data-testid="flashcard-tags-input"
              value={tagsRaw}
              disabled={createMutation.isPending}
              placeholder={t("reader.selection.tagsPlaceholder")}
              onChange={(e) => {
                setTagsRaw(e.target.value);
                setSavedCard(null);
              }}
            />
          </div>

          {errorMsg && (
            <div
              role="alert"
              data-testid="flashcard-quick-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {errorMsg}
            </div>
          )}

          {savedCard && (
            <div
              role="status"
              data-testid="flashcard-quick-success"
              className="flex items-center gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
            >
              <CheckCircle2 className="size-4 shrink-0" />
              <span>{t("reader.selection.savedSuccess")}</span>
            </div>
          )}
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-border px-5 py-3">
          <Button
            type="button"
            variant="outline"
            data-testid="flashcard-cancel-btn"
            disabled={createMutation.isPending}
            onClick={onClose}
          >
            {savedCard ? t("common.close") : t("reader.selection.cancel")}
          </Button>
          <Button
            type="button"
            data-testid="flashcard-save-btn"
            title={t("review.shortcuts.quickSaveHint")}
            disabled={submitDisabled}
            onClick={handleSubmit}
          >
            <BookmarkPlus className="size-4" />
            <span>
              {createMutation.isPending ? t("interactive.saving") : t("reader.selection.save")}
            </span>
            {!createMutation.isPending && (
              <kbd
                aria-hidden="true"
                data-testid="flashcard-quick-save-kbd"
                className="ml-1 rounded border border-current/25 bg-background/20 px-1.5 py-0.5 font-mono text-[10px] leading-none"
              >
                Ctrl+Enter
              </kbd>
            )}
          </Button>
        </div>
      </div>
    </div>
  );
}
