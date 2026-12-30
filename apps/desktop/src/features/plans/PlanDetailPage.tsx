import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { BookOpenCheck, ExternalLink, FileText, Sparkles } from "lucide-react";
import { Link, useNavigate, useParams, useSearchParams } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageBackLink, PageHeader, PageUnavailable } from "@/components/common";
import {
  buildPracticeTabSearchParams,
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

  const plan = plansQuery.data?.find((p) => p.id === planId);
  const loadError = plansQuery.error ?? materialsQuery.error;
  if (loadError || !plan) {
    return (
      <PageUnavailable
        back={<PageBackLink to="/plans" label={t("plans.backToPlans")} />}
        missingTitle={t("plans.notFound")}
        error={loadError ? errorText(loadError) : undefined}
        retrying={plansQuery.isFetching || materialsQuery.isFetching}
        onRetry={() => {
          if (plansQuery.error) void plansQuery.refetch();
          if (materialsQuery.error) void materialsQuery.refetch();
        }}
      />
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
    <div className="@container/plan min-w-0 space-y-4">
      <PageHeader
        leading={<PageBackLink to="/plans" label={t("plans.backToPlans")} />}
        title={plan.title}
        description={plan.goal ?? undefined}
        actions={
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              size="sm"
              title={t("review.studyGuide.ctaButton")}
              aria-label={t("review.studyGuide.ctaButton")}
              data-testid="plan-generate-review-doc-btn"
              disabled={readyLinkedMaterials.length === 0}
              onClick={() => setReviewModalOpen(true)}
            >
              <BookOpenCheck className="size-3.5" />
              <span className="hidden @min-[720px]/plan:inline">{t("review.studyGuide.ctaButton")}</span>
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              title={t("tutor.askAction")}
              aria-label={t("tutor.askAction")}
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
              <span className="hidden @min-[720px]/plan:inline">{t("tutor.askAction")}</span>
            </Button>
          </div>
        }
      />

      <div className="flex flex-wrap gap-2">
        {plan.deadline && (
          <Badge>{t("plans.deadlineLabel", { date: dateFmt.format(new Date(plan.deadline)) })}</Badge>
        )}
        {linkedCourse && (
          <Badge title={linkedCourse.title} className="max-w-full"><span className="truncate">{t("plans.courseLabel", { title: linkedCourse.title })}</span></Badge>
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
        <div className="grid items-start gap-4 @min-[860px]/plan:grid-cols-[minmax(0,1fr)_19rem]">
          <section className="min-w-0 space-y-3">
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
                    <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-3 p-3">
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
          setSearchParams(buildPracticeTabSearchParams(opts), { replace: true });
        }}
      />

      {activeTab === "schedule" && (
        <PlanSchedulePanel
          key={plan.id}
          plan={plan}
          courses={coursesQuery.data ?? []}
          materials={linkedMaterials}
        />
      )}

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
