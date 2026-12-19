import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowLeft, BookOpenCheck, CalendarCheck, ExternalLink, FileText, Sparkles } from "lucide-react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader } from "@/components/common";
import {
  LearningWorkspacePanels,
  LearningWorkspaceTabs,
  SHARED_LEARNING_WORKSPACE_TABS,
  type OpenPracticeOptions,
} from "@/components/learning/LearningWorkspaceTabs";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { SearchPanel } from "@/components/SearchPanel";
import { PlanSchedulePanel } from "@/features/plans/PlanSchedulePanel";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardHeader, CardTitle } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";

const PLAN_TABS = ["materials", ...SHARED_LEARNING_WORKSPACE_TABS, "schedule"] as const;
type PlanTab = (typeof PLAN_TABS)[number];

export function PlanDetailPage() {
  const { planId } = useParams<{ planId: string }>();
  const [searchParams, setSearchParams] = useSearchParams();
  const navigate = useNavigate();
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const openTutor = useTutorDrawerStore((s) => s.openTutor);
  const [reviewModalOpen, setReviewModalOpen] = useState(false);

  const rawTab = searchParams.get("tab") ?? "";
  const activeTab: PlanTab = (PLAN_TABS as readonly string[]).includes(rawTab)
    ? (rawTab as PlanTab)
    : "materials";

  const plansQuery = useQuery({
    queryKey: ["plans"],
    queryFn: api.planList,
  });

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: () => api.courseList(false),
  });

  const materialsQuery = useQuery({
    queryKey: ["materials", { all: true }],
    queryFn: () => api.materialList({}),
  });

  if (plansQuery.isLoading || materialsQuery.isLoading) {
    return <div className="py-12 text-center text-sm text-muted-foreground">{t("common.loading")}</div>;
  }

  if (plansQuery.error || materialsQuery.error) {
    return (
      <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
        {errorText(plansQuery.error ?? materialsQuery.error)}
      </div>
    );
  }

  const plan = plansQuery.data?.find((p) => p.id === planId);
  if (!plan) {
    return (
      <div className="space-y-4">
        <Link to="/plans" className={buttonVariants({ variant: "ghost", size: "sm" })}>
          <ArrowLeft className="size-4" />
          {t("plans.backToPlans")}
        </Link>
        <EmptyState icon={CalendarCheck} title={t("plans.notFound")} description="" />
      </div>
    );
  }

  const materialMap = new Map((materialsQuery.data ?? []).map((m) => [m.id, m]));
  const linkedMaterials = plan.materialIds
    .map((id) => materialMap.get(id))
    .filter((m): m is NonNullable<typeof m> => Boolean(m));
  const readyLinkedMaterials = linkedMaterials.filter((m) => m.parseStatus === "ready");
  const linkedCourse = plan.courseId
    ? coursesQuery.data?.find((c) => c.id === plan.courseId)
    : undefined;
  const dateFmt = new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium", timeZone: "UTC" });

  return (
    <div className="space-y-6">
      <div>
        <Link to="/plans" className={buttonVariants({ variant: "ghost", size: "sm" })}>
          <ArrowLeft className="size-4" />
          {t("plans.backToPlans")}
        </Link>
      </div>

      <PageHeader
        title={plan.title}
        description={plan.goal ?? undefined}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              size="sm"
              data-testid="plan-generate-review-doc-btn"
              disabled={readyLinkedMaterials.length === 0}
              onClick={() => setReviewModalOpen(true)}
            >
              <BookOpenCheck className="size-3.5" />
              {t("review.studyGuide.ctaButton")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="plan-ask-tutor-btn"
              onClick={() =>
                openTutor({
                  scopeType: "plan",
                  scopeId: plan.id,
                  materialId: null,
                  label: plan.title,
                })
              }
            >
              <Sparkles className="size-3.5 text-primary" />
              {t("tutor.askAction")}
            </Button>
          </div>
        }
      />

      <div className="flex flex-wrap gap-2">
        {plan.deadline && (
          <Badge>{t("plans.deadlineLabel", { date: dateFmt.format(new Date(plan.deadline)) })}</Badge>
        )}
        {linkedCourse && (
          <Badge>{t("plans.courseLabel", { title: linkedCourse.title })}</Badge>
        )}
        <Badge className="bg-muted">
          {t("plans.materialCount", { count: linkedMaterials.length })}
        </Badge>
      </div>

      <LearningWorkspaceTabs
        tabs={PLAN_TABS}
        activeTab={activeTab}
        onSelectTab={(key) => setSearchParams({ tab: key }, { replace: true })}
        containerTestId="plan-detail-tabs"
        tabTestIdPrefix="plan-tab"
      />

      {activeTab === "materials" && (
        <div className="grid gap-6 lg:grid-cols-3">
          <section className="min-w-0 space-y-3 lg:col-span-2">
            <h2 className="text-base font-semibold">{t("plans.linkedMaterials")}</h2>
            {linkedMaterials.length === 0 ? (
              <EmptyState
                icon={FileText}
                title={t("plans.noLinkedMaterials")}
                description=""
              />
            ) : (
              <div className="space-y-2.5">
                {linkedMaterials.map((m) => (
                  <Card key={m.id} className="min-w-0">
                    <CardHeader className="flex flex-row items-center justify-between gap-3 py-3">
                      <div className="min-w-0 space-y-1">
                        <CardTitle className="truncate text-sm">{m.title}</CardTitle>
                        <div className="flex items-center gap-1.5">
                          <Badge className="uppercase">{m.kind}</Badge>
                          <Badge className="bg-muted">{t("common.pages", { count: m.pageCount })}</Badge>
                        </div>
                      </div>
                      <Link
                        to={`/reader/${m.id}`}
                        className={buttonVariants({ variant: "outline", size: "sm" })}
                      >
                        <ExternalLink className="size-3.5" />
                        {t("courses.openReader")}
                      </Link>
                    </CardHeader>
                  </Card>
                ))}
              </div>
            )}
          </section>

          <aside className="ks-glass-chrome min-w-0 rounded-2xl border p-4">
            <SearchPanel
              planId={plan.id}
              onSelectHit={(hit) =>
                navigate(
                  `/reader/${hit.materialId}?page=${Math.max(1, hit.pageStart)}&chunkId=${encodeURIComponent(hit.chunkId)}`,
                )
              }
            />
          </aside>
        </div>
      )}

      <LearningWorkspacePanels
        activeTab={activeTab}
        scopeKind="plan"
        scopeId={plan.id}
        planId={plan.id}
        courseId={plan.courseId}
        materialIds={plan.materialIds}
        materials={linkedMaterials}
        searchParams={searchParams}
        onOpenPractice={(opts?: OpenPracticeOptions) => {
          const next: Record<string, string> = { tab: "practice" };
          if (opts?.source) next.source = opts.source;
          if (opts?.questionId) next.questionId = opts.questionId;
          if (opts?.kpId) next.kpId = opts.kpId;
          setSearchParams(next, { replace: true });
        }}
      />

      {activeTab === "schedule" && <PlanSchedulePanel plan={plan} />}

      <ReviewDocGeneratorModal
        isOpen={reviewModalOpen}
        onClose={() => setReviewModalOpen(false)}
        scopeKind="plan"
        scopeId={plan.id}
        scopeLabel={plan.title}
        materials={linkedMaterials}
      />
    </div>
  );
}
