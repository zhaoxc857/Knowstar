import { DocExcerpt } from "@/components/DocExcerpt";
import { useState } from "react";
import { useQueries, useQuery } from "@tanstack/react-query";
import { ChartNoAxesColumn, Play, SlidersHorizontal } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardTitle } from "@/components/ui/card";
import {
  api,
  type KnowledgeGraphNode,
  type KnowledgePointView,
  type Material,
  type QuestionDifficulty,
  type QuestionView,
} from "@/lib/ipc";
import type { ReviewStagesReq, StageView } from "@/lib/reviewIpc";

function answerText(json: string) {
  try {
    const { text, selected } = JSON.parse(json);
    const value = text ?? selected;
    if (typeof value === "string") return value;
    if (Array.isArray(value) && value.every((entry) => typeof entry === "string")) {
      return value.join(", ");
    }
  } catch {
    // Old records can contain plain text instead of an answer object.
  }
  return json;
}

function EvidenceDetails({ scope, stage }: { scope: ReviewStagesReq; stage: StageView }) {
  const { t, i18n } = useTranslation();
  const [open, setOpen] = useState(false);
  const details = useQuery({
    queryKey: ["reviewStages", scope, "evidence", stage.kpId, stage.evidenceIds],
    enabled: open,
    gcTime: 0,
    retry: false,
    queryFn: async () => {
      const attempts = await api.attemptsList({ courseId: scope.courseId });
      return Promise.all(stage.evidenceIds.map(async (id) => {
        const answer = attempts.find((attempt) => attempt.id === id);
        if (!answer) return null;
        const question = await api.questionGet(answer.questionId);
        if (question.id !== answer.questionId || question.courseId !== scope.courseId
          || (scope.materialId && question.materialId !== scope.materialId)
          || (question.kpId !== stage.kpId && !question.kpIds.includes(stage.kpId))) return null;
        return { answer, stem: question.stem };
      }));
    },
  });
  return (
    <div>
      <Button size="sm" type="button" variant="outline" aria-expanded={open} onClick={() => setOpen(!open)}>
        {t("practice.review.evidence")}
      </Button>
      {open && !details.isFetching && (
        details.isError || details.data?.some((item) => !item)
          ? <p role="status">{t("practice.review.evidenceUnavailable")}</p>
          : details.data?.map((item) => item && (
            <div key={item.answer.id} className="mt-2 space-y-1 border-l-2 pl-3 [overflow-wrap:anywhere]">
              <p className="whitespace-pre-wrap font-medium"><DocExcerpt text={item.stem} /></p>
              <p className="whitespace-pre-wrap"><DocExcerpt text={answerText(item.answer.answerJson)} /></p>
              <p className="text-muted-foreground">
                {new Date(item.answer.createdAt).toLocaleString(i18n.language)}
                {" · "}{item.answer.score}/{item.answer.maxScore}
              </p>
            </div>
          ))
      )}
    </div>
  );
}

interface StageEvidenceProps {
  nodes: KnowledgeGraphNode[];
  target: KnowledgeGraphNode;
  courseId?: string | null;
  planId?: string | null;
  materialId?: string | null;
}

export function StageEvidence({ nodes, target, courseId, planId, materialId }: StageEvidenceProps) {
  const { t, i18n } = useTranslation();
  const groups = new Map<string, ReviewStagesReq>();
  for (const node of nodes) {
    const id = node.courseId || courseId;
    if (!id) continue;
    const group = groups.get(id) ?? {
      courseId: id, kpIds: [], ...(planId && { planId }), ...(materialId && { materialId }),
    };
    group.kpIds.push(node.id);
    groups.set(id, group);
  }
  const scopes = Array.from(groups.values());
  const results = useQueries({
    queries: scopes.map((scope) => ({
      queryKey: ["reviewStages", scope], queryFn: () => api.reviewStages(scope), retry: false,
    })),
  });
  const index = scopes.findIndex((scope) => scope.courseId === (target.courseId || courseId));
  const current = results[index];
  if (!current || current.isError || current.isFetching) return null;
  const stage = current.data?.find((entry) => entry.kpId === target.id);
  if (!stage) return null;
  const label = stage.stage === "unseen" && target.attemptCount > 0
    ? t("practice.review.unverified") : t(`practice.review.${stage.stage}`);
  return (
    <div className="space-y-2 text-xs">
      <div className="flex flex-wrap items-center gap-2">
        <Badge>{stage.source
          ? t("practice.review.withSource", { stage: label, source: t(`practice.review.${stage.source}`) })
          : label}</Badge>
        {stage.needsPractice && <span>{t("practice.review.needsPractice")}</span>}
        {stage.dueAt !== null && (
          <span className="text-muted-foreground">
            {t("practice.review.due", { date: new Date(stage.dueAt).toLocaleDateString(i18n.language) })}
          </span>
        )}
      </div>
      {stage.evidenceIds.length > 0 && (
        <EvidenceDetails key={target.id} scope={scopes[index]} stage={stage} />
      )}
    </div>
  );
}

interface Props {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  courseId?: string | null;
  knowledgePoints: KnowledgePointView[];
  kpFilter: string;
  questions: QuestionView[];
  readyMaterials: Material[];
  onStartQuiz: (ids: string[]) => void;
  onApply: (kpId: string, settings?: { difficulty: QuestionDifficulty; count: number }) => void;
}

export function PracticeInsightCard({
  scopeKind, scopeId, courseId, knowledgePoints, kpFilter, questions,
  readyMaterials, onStartQuiz, onApply,
}: Props) {
  const { t } = useTranslation();
  const scope = {
    courseId: scopeKind === "course" ? scopeId : courseId ?? null,
    planId: scopeKind === "plan" ? scopeId : null,
    materialId: scopeKind === "material" ? scopeId : null,
  };
  // Share the graph view's cache and invalidations after grading and appeals.
  const graph = useQuery({
    queryKey: ["knowledgeGraph", scope],
    queryFn: async () => (await api.knowledgeGraphGet(scope)) ?? null,
    enabled: Boolean(scopeId && knowledgePoints.length),
  });
  if (graph.isError || !graph.data?.nodes?.length) return null;

  const topics = new Map(knowledgePoints.map((kp) => [kp.id, kp]));
  const [target] = graph.data.nodes
    .filter((node) => node.practiceInsight && topics.has(node.id) && (!kpFilter || node.id === kpFilter))
    .sort((a, b) =>
      a.practiceInsight!.priority - b.practiceInsight!.priority
      || a.masteryScore - b.masteryScore
      || b.importance - a.importance,
    );
  if (!target?.practiceInsight) return null;
  const { guidance, distinctQuestions, firstTryCorrect, latestCorrect, strategy, recommendation } = target.practiceInsight;
  const diagnostic = guidance.action === "diagnose";
  // No quota recommendation for sparse evidence. Only the cold-start check
  // has its own one-item default. Otherwise keep the manual tier and count.
  const suggestion = recommendation
    ? { difficulty: recommendation.difficulty, count: recommendation.count }
    : diagnostic ? { difficulty: "basic" as const, count: 1 } : undefined;
  const quizIds = questions
    .filter((q) => (q.kpId === target.id || q.kpIds.includes(target.id))
      && (!suggestion || q.difficulty === suggestion.difficulty))
    .slice(0, suggestion?.count ?? 1)
    .map((q) => q.id);
  const materialId = topics.get(target.id)?.materialId;
  const canGenerate = readyMaterials.some((material) => !materialId || material.id === materialId);
  const title = t("practice.insight.title");

  return (
    <Card role="region" aria-label={title} className="min-w-0 space-y-3 p-4">
      <div className="flex flex-wrap items-center gap-2">
        <span className="inline-flex items-center gap-1.5 text-xs font-medium text-primary">
          <ChartNoAxesColumn className="size-4" />{title}
        </span>
        <CardTitle className="min-w-0 text-base [overflow-wrap:anywhere]"><DocExcerpt text={target.title} /></CardTitle>
        {recommendation && <Badge>{t(`practice.insight.goals.${recommendation.goal}`)}</Badge>}
      </div>
      <StageEvidence
        nodes={[target]}
        target={target}
        {...scope}
        courseId={topics.get(target.id)?.courseId ?? scope.courseId}
      />
      <div className="flex flex-col gap-3 @min-[640px]/practice:flex-row @min-[640px]/practice:items-center">
        <div className="min-w-0 flex-1 space-y-1.5 text-sm">
          <p>{t(`practice.insight.guidance.${guidance.action}`, { ...guidance })}</p>
          {strategy && (
            <p className="text-xs leading-relaxed text-muted-foreground">
              {t("practice.insight.observation", {
                days: strategy.windowDays,
                method: t(`practice.insight.methods.${strategy.method}`),
                level: t(`practice.generate.difficulties.${strategy.level}`),
                correct: strategy.correct,
                total: strategy.total,
              })}
            </p>
          )}
        </div>
        {distinctQuestions > 0 && (
          <div className="grid grid-cols-[auto_1fr_auto] items-center gap-x-3 gap-y-2 text-xs tabular-nums @min-[640px]/practice:w-64">
            {[
              { label: t("practice.insight.first"), value: firstTryCorrect },
              { label: t("practice.insight.latest"), value: latestCorrect },
            ].map(({ label, value }) => (
              <div key={label} className="contents">
                <span>{label}</span>
                <div
                  role="progressbar"
                  aria-label={label}
                  aria-valuemin={0}
                  aria-valuemax={distinctQuestions}
                  aria-valuenow={value}
                  aria-valuetext={`${value}/${distinctQuestions}`}
                  className="h-2 overflow-hidden rounded-full bg-primary/15"
                >
                  <div
                    className="h-full rounded-full bg-primary"
                    style={{ width: `${(value / distinctQuestions) * 100}%` }}
                  />
                </div>
                <span>{value}/{distinctQuestions}</span>
              </div>
            ))}
          </div>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {suggestion && (
          <span className="mr-auto text-sm font-medium">
            {t("practice.insight.plan", {
              count: suggestion.count,
              level: t(`practice.generate.difficulties.${suggestion.difficulty}`),
            })}
          </span>
        )}
        {quizIds.length > 0 && (
          <Button type="button" size="sm" onClick={() => onStartQuiz(quizIds)}>
            <Play />
            {t("practice.insight.start", { count: quizIds.length })}
          </Button>
        )}
        {canGenerate && (
          <Button type="button" size="sm" variant="outline" onClick={() => onApply(target.id, suggestion)}>
            <SlidersHorizontal />
            {t(suggestion ? "practice.insight.apply" : "practice.insight.select")}
          </Button>
        )}
        {!canGenerate && !quizIds.length && (
          <span className="text-xs text-muted-foreground">{t("practice.insight.noItems")}</span>
        )}
      </div>
    </Card>
  );
}
