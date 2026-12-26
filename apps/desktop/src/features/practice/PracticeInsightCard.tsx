import { useQuery } from "@tanstack/react-query";
import { ChartNoAxesColumn, Play, SlidersHorizontal } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardTitle } from "@/components/ui/card";
import {
  api,
  type KnowledgePointView,
  type Material,
  type QuestionDifficulty,
  type QuestionView,
} from "@/lib/ipc";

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
        <CardTitle className="min-w-0 text-base [overflow-wrap:anywhere]">{target.title}</CardTitle>
        {recommendation && <Badge>{t(`practice.insight.goals.${recommendation.goal}`)}</Badge>}
      </div>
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
