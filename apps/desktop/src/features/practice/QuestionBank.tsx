import { useState } from "react";
import { DocExcerpt } from "@/components/DocExcerpt";
import { FileQuestion, Play, SlidersHorizontal, Trash2 } from "lucide-react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ConfirmModal } from "@/components/ConfirmModal";
import { DocRenderer } from "@/components/DocRenderer";
import { EmptyState } from "@/components/common";
import { Badge, Card, CardContent, CardHeader } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type KnowledgePointView,
  type QuestionDifficulty,
  type QuestionKind,
  type QuestionSource,
  type QuestionView,
} from "@/lib/ipc";
import { invalidateAfterQuestionBankMutation } from "@/lib/learningCacheSync";

import { RetestControls, useRetestBatches } from "./RetestControls";

export interface QuestionBankProps {
  materialId?: string | null;
  planId?: string | null;
  questions: QuestionView[];
  isLoading: boolean;
  questionsError?: unknown;
  kpById: Map<string, KnowledgePointView>;
  knowledgePoints: KnowledgePointView[];
  difficultyFilter: QuestionDifficulty | "";
  onDifficultyFilterChange: (val: QuestionDifficulty | "") => void;
  kindFilter: QuestionKind | "";
  onKindFilterChange: (val: QuestionKind | "") => void;
  sourceFilter: QuestionSource | "";
  onSourceFilterChange: (val: QuestionSource | "") => void;
  kpFilter: string;
  onKpFilterChange: (val: string) => void;
  onStartQuiz: (questionIds: string[]) => void;
  onSolveOne: (questionId: string) => void;
}

export function QuestionBank({
  materialId,
  planId,
  questions,
  isLoading,
  questionsError,
  kpById,
  knowledgePoints,
  difficultyFilter,
  onDifficultyFilterChange,
  kindFilter,
  onKindFilterChange,
  sourceFilter,
  onSourceFilterChange,
  kpFilter,
  onKpFilterChange,
  onStartQuiz,
  onSolveOne,
}: QuestionBankProps) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);

  const selectedKp = kpById.get(kpFilter);
  const batches = useRetestBatches(
    selectedKp ? [{ courseId: selectedKp.courseId, kpId: selectedKp.id }] : [],
    materialId,
    planId,
  );
  const filterCount = [difficultyFilter, kindFilter, sourceFilter].filter(Boolean).length;
  const hasFilters = filterCount > 0 || !!kpFilter;
  const [filtersOpen, setFiltersOpen] = useState(filterCount > 0);
  const clearFilters = () => {
    onDifficultyFilterChange("");
    onKindFilterChange("");
    onSourceFilterChange("");
    onKpFilterChange("");
  };

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.questionDelete(id),
    onMutate: () => setDeleteError(null),
    onSuccess: async (_data, deletedId) => {
      setDeleteError(null);
      await invalidateAfterQuestionBankMutation(qc, deletedId);
    },
    onError: (err) => setDeleteError(errorText(err)),
  });

  return (
    <div className="space-y-4" data-testid="practice-question-bank">
      <div className="space-y-3">
        <div className="flex flex-wrap items-center gap-2">
          {knowledgePoints.length > 0 && (
            <Select
              aria-label={t("practice.review.selectTopic")}
              title={selectedKp?.title}
              value={kpFilter}
              onChange={(e) => onKpFilterChange(e.target.value)}
              className="h-8 min-w-0 truncate px-2 @min-[560px]/practice:max-w-72 @min-[560px]/practice:flex-[1_1_14rem]"
            >
              <option value="">{kpFilter ? t("practice.bank.filterKp") : t("practice.review.selectTopic")}</option>
              {knowledgePoints.map((kp) => (
                <option key={kp.id} value={kp.id}>
                  {kp.title}
                </option>
              ))}
            </Select>
          )}
          <Button
            type="button"
            size="sm"
            variant={filtersOpen || filterCount ? "secondary" : "outline"}
            data-testid="practice-filters-toggle"
            aria-expanded={filtersOpen}
            aria-controls="practice-filters"
            onClick={() => setFiltersOpen(!filtersOpen)}
          >
            <SlidersHorizontal />
            {t("practice.tools.filters")}
            {filterCount > 0 && <span className="text-primary">({filterCount})</span>}
          </Button>
          {hasFilters && (
            <Button type="button" size="sm" variant="ghost" onClick={clearFilters}>
              {t("practice.tools.reset")}
            </Button>
          )}
          <Button
            type="button"
            size="sm"
            className="ml-auto"
            data-testid="practice-start-quiz-btn"
            disabled={questions.length === 0}
            onClick={() => onStartQuiz(questions.map((q) => q.id))}
          >
            <Play className="size-3.5" />
            {t("practice.bank.startQuiz", { count: questions.length })}
          </Button>
        </div>
        <div
          id="practice-filters"
          hidden={!filtersOpen}
          className="ks-glass-chrome grid gap-2 rounded-xl border p-3 @min-[540px]/practice:grid-cols-3"
        >
          <Select
            aria-label={t("practice.bank.filterDifficulty")}
            value={difficultyFilter}
            onChange={(e) => onDifficultyFilterChange(e.target.value as QuestionDifficulty | "")}
            className="h-9 min-w-0 w-full text-sm"
          >
            <option value="">{t("practice.bank.filterDifficulty")}</option>
            <option value="basic">{t("practice.generate.difficulties.basic")}</option>
            <option value="intermediate">{t("practice.generate.difficulties.intermediate")}</option>
            <option value="challenge">{t("practice.generate.difficulties.challenge")}</option>
          </Select>

          <Select
            aria-label={t("practice.bank.filterKind")}
            value={kindFilter}
            onChange={(e) => onKindFilterChange(e.target.value as QuestionKind | "")}
            className="h-9 min-w-0 w-full text-sm"
          >
            <option value="">{t("practice.bank.filterKind")}</option>
            <option value="single_choice">{t("practice.kinds.single_choice")}</option>
            <option value="multi_choice">{t("practice.kinds.multi_choice")}</option>
            <option value="fill_blank">{t("practice.kinds.fill_blank")}</option>
            <option value="short_answer">{t("practice.kinds.short_answer")}</option>
            <option value="calculation">{t("practice.kinds.calculation")}</option>
            <option value="proof">{t("practice.kinds.proof")}</option>
            <option value="mcq">{t("practice.kinds.mcq")}</option>
            <option value="tf">{t("practice.kinds.tf")}</option>
          </Select>

          <Select
            aria-label={t("practice.bank.filterSource")}
            value={sourceFilter}
            onChange={(e) => onSourceFilterChange(e.target.value as QuestionSource | "")}
            className="h-9 min-w-0 w-full text-sm"
          >
            <option value="">{t("practice.bank.filterSource")}</option>
            <option value="ai">{t("practice.bank.sources.ai")}</option>
            <option value="diagnostic">{t("practice.bank.sources.diagnostic")}</option>
            <option value="exam_import">{t("practice.bank.sources.exam_import")}</option>
            <option value="variant">{t("practice.bank.sources.variant")}</option>
            <option value="manual">{t("practice.bank.sources.manual")}</option>
          </Select>
        </div>
      </div>

      {selectedKp && (
        <RetestControls
          unfinished={batches.get(selectedKp.id)}
          scope={{
            courseId: selectedKp.courseId,
            kpId: selectedKp.id,
            ...(planId ? { planId } : {}),
            ...(materialId ? { materialId } : {}),
            ...(difficultyFilter ? { difficulty: difficultyFilter } : {}),
          }}
          kpById={kpById}
        />
      )}

      {deleteError && (
        <div
          role="alert"
          data-testid="question-bank-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
        >
          {deleteError}
        </div>
      )}

      {isLoading ? (
        <div className="py-8 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
      ) : questionsError ? (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive"
        >
          {errorText(questionsError)}
        </div>
      ) : questions.length === 0 ? (
        <EmptyState
          icon={FileQuestion}
          title={hasFilters ? t("practice.tools.noMatches") : t("practice.bank.empty")}
          description={hasFilters ? t("practice.tools.changeFilters") : t("practice.bank.emptyDesc")}
        />
      ) : (
        <div className="space-y-3">
          {questions.map((q) => (
            <Card key={q.id} data-testid={`question-card-${q.id}`}>
              <CardHeader className="pb-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex min-w-0 flex-[1_1_16rem] flex-wrap items-center gap-1.5">
                    <Badge>{t(`practice.kinds.${q.kind}`)}</Badge>
                    <Badge className="bg-muted">
                      {t(`practice.generate.difficulties.${q.difficulty}`)}
                    </Badge>
                    <Badge className="bg-muted">{t(`practice.bank.sources.${q.source}`)}</Badge>
                    {q.kpIds.map((kid) => {
                      const kp = kpById.get(kid);
                      return kp ? (
                        <Badge key={kid} className="max-w-full whitespace-normal [overflow-wrap:anywhere] border-primary/30 bg-primary/10 text-primary">
                          <DocExcerpt text={kp.title} />
                        </Badge>
                      ) : null;
                    })}
                  </div>
                  <div className="flex items-center gap-1.5">
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      data-testid={`question-solve-${q.id}`}
                      onClick={() => onSolveOne(q.id)}
                    >
                      <Play className="size-3.5" />
                      {t("practice.bank.solve")}
                    </Button>
                    <Button
                      type="button"
                      size="icon"
                      variant="ghost"
                      aria-label={t("common.delete")}
                      disabled={deleteMutation.isPending}
                      onClick={() => setConfirmDeleteId(q.id)}
                    >
                      <Trash2 className="size-4 text-destructive" />
                    </Button>
                  </div>
                </div>
              </CardHeader>
              <CardContent>
                <DocRenderer content={q.stem} autoResolveCitations={false} />
              </CardContent>
            </Card>
          ))}
        </div>
      )}

      <ConfirmModal
        isOpen={Boolean(confirmDeleteId)}
        title={t("common.delete")}
        description={t("practice.bank.deleteConfirm")}
        isPending={deleteMutation.isPending}
        onCancel={() => setConfirmDeleteId(null)}
        onConfirm={() => {
          if (!confirmDeleteId) return;
          deleteMutation.mutate(confirmDeleteId, {
            onSettled: () => setConfirmDeleteId(null),
          });
        }}
      />
    </div>
  );
}
