import { Compass, FileUp, Sparkles } from "lucide-react";
import { useEffect, useMemo, useState } from "react";
import { useQueries, useQuery } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { useInRouterContext, useLocation } from "react-router";
import { readPractice, useWorkspaceInfo, type PracticePosition } from "@/lib/studyResume";
import { Button } from "@/components/ui/button";
import { StudyBackButton } from "@/components/learning/StudyNavigation";
import { QuestionBank } from "@/features/practice/QuestionBank";
import { QuestionGeneratorCard } from "@/features/practice/QuestionGeneratorCard";
import { QuizRunner } from "@/features/practice/QuizRunner";
import { TransferChallengeCard } from "@/features/practice/TransferChallengeCard";
import {
  api,
  type KnowledgePointView,
  type Material,
  type QuestionDifficulty,
  type QuestionKind,
  type QuestionSource,
} from "@/lib/ipc";

const practiceTools = [
  { id: "generate", icon: Sparkles },
  { id: "exam", icon: FileUp },
  { id: "transfer", icon: Compass },
] as const;
type PracticeTool = (typeof practiceTools)[number]["id"];

export interface PracticePanelProps {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  materialIds?: string[];
  materials: Material[];
  initialSource?: QuestionSource | null;
  initialQuestionId?: string | null;
  initialKpId?: string | null;
}

export function PracticePanel(props: PracticePanelProps) {
  const routed = useInRouterContext();
  const key = `${props.scopeKind}:${props.scopeId}`;
  return routed ? <RoutedPanel key={key} {...props} /> : <ScopedPracticePanel key={key} {...props} />;
}

function RoutedPanel(props: PracticePanelProps) {
  const { search, state } = useLocation();
  const group = state?.studyQuestionIds;
  const initialGroup = props.initialQuestionId && Array.isArray(group) && group.includes(props.initialQuestionId)
    && group.every(id => typeof id === "string") && new Set(group).size === group.length ? group : undefined;
  return <>
    <StudyBackButton />
    {new URLSearchParams(search).get("resume") === "1" && props.initialQuestionId
      ? <ResumePanel key={search} {...props} />
      : <ScopedPracticePanel {...props} initialGroup={initialGroup} />}
  </>;
}

function ResumePanel(props: PracticePanelProps) {
  const { t } = useTranslation();
  const info = useWorkspaceInfo();
  const workspace = info.data?.dataDir || null;
  // Keep the original group when the learner moves to another question and the
  // dashboard's latest position changes underneath this route.
  const saved = useMemo(() => readPractice(workspace), [workspace]);
  const { search, pathname } = useLocation();
  const batch = new URLSearchParams(search).get("retestBatchId");
  if (info.isPending) return <p role="status">{t("common.loading")}</p>;
  if (!saved || saved.scopeKind !== props.scopeKind || saved.scopeId !== props.scopeId ||
      saved.questionId !== props.initialQuestionId || saved.href.split("?")[0] !== pathname ||
      (saved.retestBatchId ?? null) !== batch || (saved.kpId ?? null) !== (props.initialKpId ?? null) ||
      !!batch !== !!saved.kpId || new Set(saved.questionIds).size !== saved.questionIds.length) {
    return <ScopedPracticePanel {...props} initialQuestionId={null} />;
  }
  return <ScopedPracticePanel key={workspace} {...props} resume={saved} />;
}

function ScopedPracticePanel({
  scopeKind,
  scopeId,
  courseId,
  materialId,
  planId,
  materialIds,
  materials,
  initialSource,
  initialQuestionId: initialQuestionIdProp,
  initialKpId,
  initialGroup,
  resume,
}: PracticePanelProps & { resume?: PracticePosition; initialGroup?: string[] }) {
  const { t } = useTranslation();

  const [tool, setTool] = useState<PracticeTool | null>(null);
  const [mode, setMode] = useState<"bank" | "quiz">(initialQuestionIdProp ? "quiz" : "bank");
  const [difficultyFilter, setDifficultyFilter] = useState<QuestionDifficulty | "">("");
  const [kindFilter, setKindFilter] = useState<QuestionKind | "">("");
  const [sourceFilter, setSourceFilter] = useState<QuestionSource | "">(initialSource ?? "");
  const [kpFilter, setKpFilter] = useState<string>(initialKpId ?? "");
  const [activeQuizIds, setActiveQuizIds] = useState<string[]>(
    resume?.questionIds ?? initialGroup ?? (initialQuestionIdProp ? [initialQuestionIdProp] : []),
  );
  const [initialQuestionId, setInitialQuestionId] = useState<string | null>(
    initialQuestionIdProp ?? null,
  );

  useEffect(() => {
    if (initialSource) {
      setSourceFilter(initialSource);
    }
  }, [initialSource]);

  useEffect(() => {
    if (initialKpId) {
      setKpFilter(initialKpId);
      if (!initialQuestionIdProp) {
        setMode("bank");
      }
    }
  }, [initialKpId, initialQuestionIdProp]);

  useEffect(() => {
    if (initialQuestionIdProp) {
      if (initialSource) {
        setSourceFilter(initialSource);
      }
      setActiveQuizIds(resume?.questionIds ?? initialGroup ?? [initialQuestionIdProp]);
      setInitialQuestionId(initialQuestionIdProp);
      setMode("quiz");
    }
  }, [initialQuestionIdProp, initialSource, resume, initialGroup]);

  const effectiveCourseId = planId ? null : (courseId ?? null);

  const uniqueMaterialIds = useMemo(
    () =>
      Array.from(
        new Set(
          (materialIds && materialIds.length > 0
            ? materialIds
            : planId
              ? materials.map((m) => m.id)
              : []
          ).filter(Boolean),
        ),
      ),
    [materialIds, materials, planId],
  );
  const usePerMaterialKp = Boolean(!materialId && uniqueMaterialIds.length > 0);

  const singleKpQuery = useQuery({
    queryKey: ["knowledgePoints", { courseId: courseId ?? null, materialId: materialId ?? null }],
    queryFn: async () =>
      (await api.knowledgePointsList({
        courseId: courseId ?? null,
        materialId: materialId ?? null,
      })) ?? [],
    enabled: !usePerMaterialKp && Boolean(courseId || materialId),
  });

  const multiKpQueries = useQueries({
    queries: usePerMaterialKp
      ? uniqueMaterialIds.map((mid) => ({
          queryKey: ["knowledgePoints", { courseId: null, materialId: mid }],
          queryFn: async () => (await api.knowledgePointsList({ materialId: mid })) ?? [],
        }))
      : [],
  });

  const knowledgePoints = useMemo(() => {
    if (!usePerMaterialKp) return singleKpQuery.data ?? [];
    const seen = new Map<string, KnowledgePointView>();
    for (const q of multiKpQueries) {
      for (const kp of q.data ?? []) {
        if (!seen.has(kp.id)) seen.set(kp.id, kp);
      }
    }
    return Array.from(seen.values());
  }, [multiKpQueries, singleKpQuery.data, usePerMaterialKp]);

  const kpById = useMemo(
    () => new Map(knowledgePoints.map((kp) => [kp.id, kp])),
    [knowledgePoints],
  );

  const questionsQuery = useQuery({
    queryKey: [
      "questions",
      {
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        kpId: kpFilter || null,
        difficulty: difficultyFilter || null,
        kind: kindFilter || null,
        source: sourceFilter || null,
      },
    ],
    queryFn: () =>
      api.questionsList({
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        kpId: kpFilter || null,
        difficulty: difficultyFilter || null,
        kind: kindFilter || null,
        source: sourceFilter || null,
      }),
    enabled: Boolean(effectiveCourseId || materialId || planId),
  });

  const questions = useMemo(() => questionsQuery.data ?? [], [questionsQuery.data]);
  const liveQuestionIds = useMemo(() => questions.map((q) => q.id), [questions]);
  const liveIdSet = useMemo(() => new Set(liveQuestionIds), [liveQuestionIds]);
  const validActiveQuizIds = useMemo(
    () => activeQuizIds.filter((id) => liveIdSet.has(id)),
    [activeQuizIds, liveIdSet],
  );
  // A deep link can outlive the material it refers to. Resolve it against this
  // scope's question bank before mounting QuizRunner, which loads by ID alone.
  // Retest questions can be hidden from the ordinary bank. Re-authorize the
  // batch with reviewStages and use only IDs returned by reviewRetestStart.
  const batchId = activeQuizIds === resume?.questionIds ? resume.retestBatchId : null;
  const topic = batchId && resume?.kpId ? kpById.get(resume.kpId) : null;
  const reopened = useQuery({
    queryKey: ["resumeRetest", scopeKind, scopeId, batchId, topic?.id, resume?.updatedAt],
    enabled: Boolean(batchId && topic),
    retry: false, staleTime: Infinity, gcTime: 0,
    queryFn: async () => {
      if (!batchId || !topic || !resume) return [];
      const stages = await api.reviewStages({
        courseId: topic.courseId, kpIds: [topic.id],
        ...(planId ? { planId } : {}), ...(materialId ? { materialId } : {}),
      });
      if (!stages.some(row => row.kpId === topic.id && row.retestBatchIds?.includes(batchId))) return [];
      const { questionIds } = await api.reviewRetestStart({ batchId });
      const allowed = new Set(questionIds);
      return questionIds.length === resume.questionIds.length && resume.questionIds.every(id => allowed.has(id))
        ? resume.questionIds : [];
    },
  });
  const bankIds = activeQuizIds.length > 0 ? validActiveQuizIds : liveQuestionIds;
  const quizQuestionIds = batchId ? reopened.data ?? [] : bankIds;
  const validInitialQuestionId = initialQuestionId && quizQuestionIds.includes(initialQuestionId)
    ? initialQuestionId : null;

  const handleStartQuiz = (ids: string[], focusId?: string) => {
    if (ids.length === 0) return;
    setActiveQuizIds(ids);
    setInitialQuestionId(focusId ?? null);
    setMode("quiz");
  };

  const handleBackToBank = () => {
    setMode("bank");
    setTool(null);
    setInitialQuestionId(null);
    setActiveQuizIds([]);
  };

  const invalidTarget = !!initialQuestionId && !validInitialQuestionId;
  const showBank = mode === "bank" || quizQuestionIds.length === 0 || invalidTarget;
  return (
    <div className="@container/practice min-w-0 space-y-4" data-testid="practice-panel">
      {invalidTarget && (batchId ? !reopened.isPending : questionsQuery.isSuccess) &&
        <p role="status" className="text-sm text-muted-foreground">{t("practice.sheet.unavailable")}</p>}
      {showBank && (
        <div className="flex flex-wrap items-center justify-between gap-2">
          <h2 className="text-lg font-semibold">{t("practice.tools.bank")}</h2>
          <div className="flex flex-wrap gap-2">
            {practiceTools.map(({ id, icon: Icon }) => (
              <Button
                key={id}
                type="button"
                size="sm"
                variant={tool === id ? "secondary" : "outline"}
                aria-expanded={tool === id}
                aria-controls={`practice-tool-panel-${id}`}
                data-testid={`practice-tool-${id}`}
                onClick={() => setTool(tool === id ? null : id)}
              >
                <Icon className="text-primary" />
                {t(`practice.tools.${id}`)}
              </Button>
            ))}
          </div>
        </div>
      )}
      <QuestionGeneratorCard
        activeTool={showBank ? tool : "quiz"}
        scopeKind={scopeKind}
        scopeId={scopeId}
        courseId={courseId}
        planId={planId}
        materials={materials}
        knowledgePoints={knowledgePoints}
        questions={questions}
        kpFilter={kpFilter}
        onStartQuiz={handleStartQuiz}
        onShowGenerator={() => setTool("generate")}
      />
      {showBank ? (
        <>
          <div id="practice-tool-panel-transfer" hidden={tool !== "transfer"}>
            <TransferChallengeCard
              scopeKind={scopeKind}
              scopeId={scopeId}
              courseId={courseId}
              materialId={materialId}
              planId={planId}
              materials={materials}
            />
          </div>
          <QuestionBank
            materialId={materialId}
            planId={planId}
            questions={questions}
            isLoading={questionsQuery.isLoading}
            questionsError={questionsQuery.error}
            kpById={kpById}
            knowledgePoints={knowledgePoints}
            difficultyFilter={difficultyFilter}
            onDifficultyFilterChange={setDifficultyFilter}
            kindFilter={kindFilter}
            onKindFilterChange={setKindFilter}
            sourceFilter={sourceFilter}
            onSourceFilterChange={setSourceFilter}
            kpFilter={kpFilter}
            onKpFilterChange={setKpFilter}
            onStartQuiz={(ids) => handleStartQuiz(ids)}
            onSolveOne={(qid) => handleStartQuiz(liveQuestionIds, qid)}
          />
        </>
      ) : (
        <QuizRunner
          practiceScope={{ courseId, materialId, planId,
            ...(batchId ? { kpId: resume?.kpId, retestBatchId: batchId } : {}) }}
          questionIds={quizQuestionIds}
          initialQuestionId={validInitialQuestionId}
          kpById={kpById}
          onBackToBank={handleBackToBank}
        />
      )}
    </div>
  );
}
