import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowRight, BookOpen, CalendarCheck, ListChecks, Target } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { StudyLabel } from "@/components/StudyLabel";
import { api, type Course, type Material, type PlanDailyTaskView, type StudyFocus, type StudyPlan } from "@/lib/ipc";
import { suggestStudy } from "./suggestStudy";
import { buildPlanTaskDeepLink } from "@/lib/learningNavigation";
import { readReading, useLatestPractice, useWorkspaceKey, type PracticePosition } from "@/lib/studyResume";
import { useUiStyleStore } from "@/stores/uiStyleStore";
import { cn } from "@/lib/utils";

interface Props {
  materials: Material[];
  courses: Course[];
  plans: StudyPlan[];
  tasks: PlanDailyTaskView[];
  studyFocus?: StudyFocus | null;
  loaded: boolean;
}

async function resolveQuestion(quiz: PracticePosition) {
  const { scopeKind, scopeId, questionId, questionIds, retestBatchId, kpId } = quiz;
  // Plan membership may be inherited from a knowledge point or source task.
  if (scopeKind === "plan" && !retestBatchId) {
    const bank = new Map((await api.questionsList({ planId: scopeId })).map(q => [q.id, q]));
    const question = bank.get(questionId);
    return question ? { question, ids: questionIds.filter(id => bank.has(id)) } : null;
  }
  const question = await api.questionGet(questionId);
  if (!question || question.id !== questionId) return null;
  if (retestBatchId) {
    if (!kpId) return null;
    const stages = await api.reviewStages({
      courseId: question.courseId, kpIds: [kpId],
      ...(scopeKind === "plan" ? { planId: scopeId } : {}),
      ...(scopeKind === "material" ? { materialId: scopeId } : {}),
    });
    if (!stages.some(row => row.kpId === kpId && row.retestBatchIds?.includes(retestBatchId))) return null;
  }
  return { question, ids: questionIds };
}

export function HomeResume({ materials, courses, plans, tasks, loaded, studyFocus }: Props) {
  const { t } = useTranslation();
  const workspace = useWorkspaceKey();
  const { enabledWidgets } = useUiStyleStore();
  const reading = useMemo(() => readReading(workspace), [workspace]);
  const quiz = useLatestPractice(workspace);
  const recent = materials.find(m => m.id === reading?.materialId);
  // A frequently read older file might not be in the dashboard's recent list.
  const detail = useQuery({
    queryKey: ["material", reading?.materialId],
    queryFn: () => api.materialGet(reading!.materialId),
    enabled: !!reading && loaded && !recent,
    retry: false,
  });
  const question = useQuery({
    queryKey: ["homeResumeQuestion", workspace, quiz?.scopeId, quiz?.questionId, quiz?.updatedAt],
    queryFn: () => resolveQuestion(quiz!),
    enabled: !!quiz,
    retry: false,
    gcTime: 0,
  });
  const material = recent ?? (loaded && detail.isSuccess && !detail.isFetching ? detail.data?.material : null);
  const entries = [];
  if (reading && material && material.id === reading.materialId && material.parseStatus === "ready" &&
      material.sha256 === reading.sourceHash && (!material.pageCount || reading.page <= material.pageCount)) {
    entries.push({
      id: "reading", icon: BookOpen, title: material.title, order: reading.updatedAt,
      to: "/reader/" + encodeURIComponent(material.id),
      label: t("home.resume.reading"),
      progress: reading.scrollRatio != null && reading.totalPages <= 1
        ? t("home.resume.percent", { value: Math.round(reading.scrollRatio * 100) })
        : t("home.resume.page", { page: reading.page, total: reading.totalPages || reading.page }),
    });
  }
  if (quiz && question.data) {
    const { question: q, ids } = question.data;
    const scope = quiz.scopeId;
    const plan = plans.find(p => p.id === scope);
    const course = courses.find(c => c.id === q.courseId);
    const matches = quiz.scopeKind === "course" ? !!course && q.courseId === scope
      : quiz.scopeKind === "plan" ? !!plan
      : q.materialId === scope && (quiz.href.startsWith("/files?") ? !course
        : quiz.href.startsWith("/courses/" + encodeURIComponent(q.courseId) + "?"));
    if (matches) entries.push({
      id: "practice", icon: ListChecks, title: quiz.title || q.stem, order: quiz.updatedAt,
      to: quiz.href, label: t("home.resume.practice"),
      progress: t("home.resume.question", { index: ids.indexOf(q.id) + 1, total: ids.length }),
    });
  }
  entries.sort((a, b) => b.order - a.order);
  const suggestion = enabledWidgets.todayTasks && studyFocus && suggestStudy(studyFocus, tasks, t);
  const next = enabledWidgets.todayTasks && tasks.find(task => !task.completed);
  if (suggestion) entries.push({
    id: "focus", icon: Target, order: 0, ...suggestion,
  });
  else if (next) entries.push({
    id: "task", icon: CalendarCheck, order: 0, label: t("home.resume.next"),
    title: [next.planTitle, next.title].filter(Boolean).join(" · "),
    progress: t(`home.stages.${next.stage}.title`),
    to: buildPlanTaskDeepLink(next.planId, next.stage, next.kpId),
  });
  if (!entries.length) return null;
  return (
    <nav data-testid="home-resume" aria-label={t("home.resume.title")}
      className="grid min-w-0 gap-2.5 @min-[580px]/widgets:grid-cols-[repeat(auto-fit,minmax(16rem,1fr))]">
      {entries.map(({ id, icon: Icon, to, title, label, progress }, index) => (
        <Link key={id} to={to} data-testid={`home-resume-${id}`} title={title}
          className={cn("group flex min-w-0 items-center gap-3 rounded-2xl border px-4 py-3 transition-colors hover:border-primary/40 hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring",
            index === 0 ? "border-primary/20 bg-primary/5" : "border-foreground/10 bg-card/60")}>
          <Icon className="size-5 shrink-0 text-primary-text" />
          <span className="min-w-0 grow">
            <span className="flex flex-wrap items-center gap-x-2 text-xs">
              <span className="font-medium text-primary-text">{label}</span>
              <span className="text-muted-foreground tabular-nums">{progress}</span>
            </span>
            <span className="mt-1 block truncate text-sm font-semibold"><StudyLabel text={title} /></span>
          </span>
          <ArrowRight className="size-4 shrink-0 text-muted-foreground group-hover:text-primary-text" />
        </Link>
      ))}
    </nav>
  );
}
