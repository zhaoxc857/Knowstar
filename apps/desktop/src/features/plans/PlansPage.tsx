import { useEffect, useMemo, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookOpen,
  CalendarCheck,
  Clock,
  FileText,
  Flame,
  Layers,
  Pencil,
  Plus,
  Sparkles,
  Trash2,
} from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader, useWidgetStyleMode } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import { LearningSpaceTabs } from "@/components/LearningSpaceTabs";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Material, type StudyPlan } from "@/lib/ipc";
import { cn } from "@/lib/utils";

type PlanFilterMode = "all" | "upcoming" | "withCourse";

function formatOffsetDateYmd(daysOffset: number, base = new Date()): string {
  const target = new Date(base.getFullYear(), base.getMonth(), base.getDate() + daysOffset);
  const yyyy = target.getFullYear();
  const mm = String(target.getMonth() + 1).padStart(2, "0");
  const dd = String(target.getDate()).padStart(2, "0");
  return `${yyyy}-${mm}-${dd}`;
}

function dateInputToMs(val: string): number | null {
  if (!val) return null;
  const ms = Date.parse(`${val}T00:00:00Z`);
  return Number.isNaN(ms) ? null : ms;
}

function msToDateInput(ms: number | null): string {
  if (!ms) return "";
  return new Date(ms).toISOString().slice(0, 10);
}

export function PlansPage() {
  const { t, i18n } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const widgetStyle = useWidgetStyleMode();

  const [editing, setEditing] = useState<StudyPlan | "new" | null>(null);
  const [planFilter, setPlanFilter] = useState<PlanFilterMode>("all");
  const [title, setTitle] = useState("");
  const [goal, setGoal] = useState("");
  const [deadline, setDeadline] = useState("");
  const [courseId, setCourseId] = useState<string>("");
  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [formError, setFormError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmDeletePlan, setConfirmDeletePlan] = useState<StudyPlan | null>(null);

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

  const saveMutation = useMutation({
    mutationFn: () =>
      api.planUpsert({
        id: editing && editing !== "new" ? editing.id : undefined,
        title: title.trim(),
        goal: goal.trim() || null,
        deadline: dateInputToMs(deadline),
        courseId: courseId || null,
        materialIds: selectedIds,
      }),
    onSuccess: async () => {
      setEditing(null);
      setFormError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["plans"] }),
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
        qc.invalidateQueries({ queryKey: ["planSchedule"] }),
      ]);
    },
    onError: (err) => setFormError(errorText(err)),
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.planDelete(id),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setActionError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["plans"] }),
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
        qc.invalidateQueries({ queryKey: ["planSchedule"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const courses = useMemo(() => coursesQuery.data ?? [], [coursesQuery.data]);
  const materials = useMemo(() => materialsQuery.data ?? [], [materialsQuery.data]);
  const courseMap = useMemo(() => new Map(courses.map((c) => [c.id, c])), [courses]);

  const groupedMaterials = useMemo(() => {
    const groups: { key: string; label: string; items: Material[] }[] = [];
    const byCourse = new Map<string, Material[]>();
    const standalone: Material[] = [];

    for (const m of materials) {
      if (courseMap.has(m.courseId)) {
        const list = byCourse.get(m.courseId) ?? [];
        list.push(m);
        byCourse.set(m.courseId, list);
      } else {
        standalone.push(m);
      }
    }

    for (const c of courses) {
      const items = byCourse.get(c.id);
      if (items?.length) groups.push({ key: c.id, label: c.title, items });
    }
    if (standalone.length) {
      groups.push({ key: "__standalone__", label: t("plans.standaloneGroup"), items: standalone });
    }
    return groups;
  }, [courseMap, courses, materials, t]);

  useEffect(() => {
    if (!coursesQuery.data || !editing || editing === "new") return;
    setCourseId((prev) => (prev && !courseMap.has(prev) ? "" : prev));
  }, [courseMap, coursesQuery.data, editing]);

  const startNew = () => {
    setEditing("new");
    setTitle("");
    setGoal("");
    setDeadline("");
    setCourseId("");
    setSelectedIds([]);
    setFormError(null);
  };

  const applyTemplate = (preset: "sprint7d" | "chapter14d" | "literature14d") => {
    setEditing("new");
    if (preset === "sprint7d") {
      setTitle(
        t("plans.templates.sprint7dPlanName", {
          defaultValue: "7天考前高频考点冲刺计划",
        }),
      );
      setGoal(
        t("plans.templates.sprint7dGoal", {
          defaultValue: "聚焦核心公式、高频考点速记单与薄弱错题变式演练，7天完成全覆盖冲刺。",
        }),
      );
      setDeadline(formatOffsetDateYmd(7));
    } else if (preset === "chapter14d") {
      setTitle(
        t("plans.templates.chapter14dPlanName", {
          defaultValue: "14天章节循序精学计划",
        }),
      );
      setGoal(
        t("plans.templates.chapter14dGoal", {
          defaultValue: "按章节完成课前导读、知识点提取、分层练习与 FSRS 间隔闪卡巩固。",
        }),
      );
      setDeadline(formatOffsetDateYmd(14));
    } else {
      setTitle(
        t("plans.templates.literature14dPlanName", {
          defaultValue: "14天文献与专题深度精读计划",
        }),
      );
      setGoal(
        t("plans.templates.literature14dGoal", {
          defaultValue: "系统梳理专题核心资料与方法脉络，提炼关键结论并完成结构化综述笔记。",
        }),
      );
      setDeadline(formatOffsetDateYmd(14));
    }
    setCourseId("");
    setSelectedIds([]);
    setFormError(null);
  };

  const startEdit = (plan: StudyPlan) => {
    setEditing(plan);
    setTitle(plan.title);
    setGoal(plan.goal ?? "");
    setDeadline(msToDateInput(plan.deadline));
    setCourseId(
      !plan.courseId
        ? ""
        : coursesQuery.data === undefined || courseMap.has(plan.courseId)
          ? plan.courseId
          : "",
    );
    setSelectedIds(plan.materialIds);
    setFormError(null);
  };

  const toggleMaterial = (id: string) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  };

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!title.trim()) return;
    saveMutation.mutate();
  };

  const dateFmt = new Intl.DateTimeFormat(i18n.language, { dateStyle: "medium", timeZone: "UTC" });
  const plans = useMemo(() => plansQuery.data ?? [], [plansQuery.data]);

  const linkedMaterialsTotal = useMemo(() => {
    const ids = new Set<string>();
    for (const p of plans) {
      for (const mid of p.materialIds) {
        ids.add(mid);
      }
    }
    return ids.size;
  }, [plans]);

  const deadlineCount = useMemo(
    () => plans.filter((p) => Boolean(p.deadline)).length,
    [plans],
  );

  const filteredPlans = useMemo(() => {
    if (planFilter === "all") return plans;
    if (planFilter === "withCourse") {
      return plans.filter((p) =>
        Boolean(p.courseId && (coursesQuery.data === undefined || courseMap.has(p.courseId))),
      );
    }
    const todayStartMs = Date.parse(`${formatOffsetDateYmd(0)}T00:00:00Z`);
    return plans.filter((p) => !p.deadline || p.deadline >= todayStartMs);
  }, [courseMap, coursesQuery.data, planFilter, plans]);

  return (
    <div className="space-y-6">
      <LearningSpaceTabs activeTab="plans" />
      <PageHeader
        title={t("plans.title")}
        actions={
          <Button type="button" size="sm" onClick={startNew}>
            <Plus className="size-4" />
            {t("plans.createTitle")}
          </Button>
        }
      />

      {actionError && (
        <div
          role="alert"
          data-testid="plans-action-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
        >
          {actionError}
        </div>
      )}

      {editing && (
        <Card data-testid="plan-form-card">
          <CardHeader>
            <CardTitle className="text-base">
              {editing === "new" ? t("plans.createTitle") : t("plans.editTitle")}
            </CardTitle>
          </CardHeader>
          <CardContent>
            <form onSubmit={handleSubmit} className="space-y-4">
              <div className="grid gap-4 md:grid-cols-2">
                <div className="space-y-1.5">
                  <Label htmlFor="plan-title">{t("plans.planTitle")}</Label>
                  <Input
                    id="plan-title"
                    value={title}
                    onChange={(e) => setTitle(e.target.value)}
                    placeholder={t("plans.planTitlePlaceholder")}
                    required
                  />
                </div>
                <div className="space-y-1.5">
                  <Label htmlFor="plan-deadline">{t("plans.deadline")}</Label>
                  <Input
                    id="plan-deadline"
                    type="date"
                    value={deadline}
                    onChange={(e) => setDeadline(e.target.value)}
                  />
                </div>
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="plan-goal">{t("plans.goal")}</Label>
                <Textarea
                  id="plan-goal"
                  rows={2}
                  value={goal}
                  onChange={(e) => setGoal(e.target.value)}
                  placeholder={t("plans.goalPlaceholder")}
                />
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="plan-course">{t("plans.linkedCourse")}</Label>
                <Select
                  id="plan-course"
                  value={courseId}
                  onChange={(e) => setCourseId(e.target.value)}
                >
                  <option value="">{t("plans.noLinkedCourse")}</option>
                  {courseId && coursesQuery.data === undefined && (
                    <option value={courseId}>{courseId}</option>
                  )}
                  {courses.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.title}
                    </option>
                  ))}
                </Select>
              </div>

              <div className="space-y-2">
                <Label>{t("plans.selectMaterials")}</Label>
                {groupedMaterials.length === 0 ? (
                  <p className="text-xs text-muted-foreground">{t("plans.noMaterialsAvailable")}</p>
                ) : (
                  <div className="max-h-56 space-y-3 overflow-y-auto rounded-lg border border-border p-3">
                    {groupedMaterials.map((group) => (
                      <div key={group.key} className="space-y-1.5">
                        <div className="text-xs font-semibold text-muted-foreground">
                          {group.label}
                        </div>
                        <div className="grid gap-1.5 sm:grid-cols-2">
                          {group.items.map((m) => (
                            <label
                              key={m.id}
                              className="flex cursor-pointer items-center gap-2 rounded border border-border/70 px-2.5 py-1.5 text-xs hover:bg-accent/40"
                            >
                              <input
                                type="checkbox"
                                checked={selectedIds.includes(m.id)}
                                onChange={() => toggleMaterial(m.id)}
                                className="size-3.5 accent-primary"
                              />
                              <span className="truncate">{m.title}</span>
                              <Badge className="ml-auto shrink-0 uppercase text-[10px]">
                                {m.kind}
                              </Badge>
                            </label>
                          ))}
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              {formError && <p className="text-xs text-destructive">{formError}</p>}

              <div className="flex items-center gap-2">
                <Button type="submit" size="sm" disabled={saveMutation.isPending || !title.trim()}>
                  {t("common.save")}
                </Button>
                <Button type="button" variant="ghost" size="sm" onClick={() => setEditing(null)}>
                  {t("common.cancel")}
                </Button>
              </div>
            </form>
          </CardContent>
        </Card>
      )}

      {plansQuery.isLoading ? (
        <div className="py-12 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
      ) : plansQuery.error ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
          {errorText(plansQuery.error)}
        </div>
      ) : plans.length === 0 ? (
        <EmptyState
          icon={CalendarCheck}
          title={t("plans.empty")}
          description={t("plans.emptyDesc")}
          action={
            <Button type="button" size="sm" onClick={startNew}>
              <Plus className="size-4" />
              {t("plans.createTitle")}
            </Button>
          }
          extra={
            <div className="mt-2 flex w-full flex-col items-center gap-2.5 border-t border-border/50 pt-4">
              <p className="text-xs font-medium text-foreground/70">
                {t("plans.templates.heading", {
                  defaultValue: "或者从预设模板一键开启：",
                })}
              </p>
              <div className="flex flex-wrap items-center justify-center gap-2">
                <button
                  type="button"
                  data-testid="plan-template-sprint7d"
                  onClick={() => applyTemplate("sprint7d")}
                  className="ks-glass-pill inline-flex items-center gap-1.5 rounded-full border px-3.5 py-1.5 text-xs font-medium text-foreground transition-colors hover:border-primary/40 hover:bg-primary/10 hover:text-primary"
                >
                  <Flame className="size-3.5 text-amber-500" />
                  {t("plans.templates.sprint7dTitle", { defaultValue: "7天考前冲刺" })}
                </button>
                <button
                  type="button"
                  data-testid="plan-template-chapter14d"
                  onClick={() => applyTemplate("chapter14d")}
                  className="ks-glass-pill inline-flex items-center gap-1.5 rounded-full border px-3.5 py-1.5 text-xs font-medium text-foreground transition-colors hover:border-primary/40 hover:bg-primary/10 hover:text-primary"
                >
                  <Layers className="size-3.5 text-sky-500" />
                  {t("plans.templates.chapter14dTitle", { defaultValue: "章节循序精学" })}
                </button>
                <button
                  type="button"
                  data-testid="plan-template-literature14d"
                  onClick={() => applyTemplate("literature14d")}
                  className="ks-glass-pill inline-flex items-center gap-1.5 rounded-full border px-3.5 py-1.5 text-xs font-medium text-foreground transition-colors hover:border-primary/40 hover:bg-primary/10 hover:text-primary"
                >
                  <BookOpen className="size-3.5 text-purple-500" />
                  {t("plans.templates.literature14dTitle", { defaultValue: "文献专题攻坚" })}
                </button>
              </div>
            </div>
          }
        />
      ) : (
        <div className="space-y-4">
          {widgetStyle === "bento" && (
            <div
              data-testid="plans-bento-kpis"
              className="grid gap-3 sm:grid-cols-3"
            >
              <div
                data-testid="plans-kpi-total"
                className="ks-glass-surface flex items-center justify-between gap-3 rounded-2xl border p-4"
              >
                <div className="min-w-0 space-y-1">
                  <div className="text-xs font-medium text-muted-foreground">
                    {t("plans.kpi.totalPlans", { defaultValue: "计划总数" })}
                  </div>
                  <div className="text-2xl font-bold tracking-tight text-foreground tabular-nums">
                    {plans.length}
                  </div>
                </div>
                <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-primary/14 text-primary">
                  <CalendarCheck className="size-4" />
                </div>
              </div>

              <div
                data-testid="plans-kpi-materials"
                className="ks-glass-surface flex items-center justify-between gap-3 rounded-2xl border p-4"
              >
                <div className="min-w-0 space-y-1">
                  <div className="text-xs font-medium text-muted-foreground">
                    {t("plans.kpi.linkedMaterials", { defaultValue: "覆盖资料" })}
                  </div>
                  <div className="text-2xl font-bold tracking-tight text-sky-600 tabular-nums dark:text-sky-400">
                    {linkedMaterialsTotal}
                  </div>
                </div>
                <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-sky-500/14 text-sky-600 dark:text-sky-400">
                  <FileText className="size-4" />
                </div>
              </div>

              <div
                data-testid="plans-kpi-deadlines"
                className="ks-glass-surface flex items-center justify-between gap-3 rounded-2xl border p-4"
              >
                <div className="min-w-0 space-y-1">
                  <div className="text-xs font-medium text-muted-foreground">
                    {t("plans.kpi.withDeadline", { defaultValue: "设定截止日" })}
                  </div>
                  <div className="text-2xl font-bold tracking-tight text-amber-600 tabular-nums dark:text-amber-400">
                    {deadlineCount}
                  </div>
                </div>
                <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-amber-500/14 text-amber-600 dark:text-amber-400">
                  <Clock className="size-4" />
                </div>
              </div>
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-3">
            <div
              data-testid="plans-filter-bar"
              className="ks-glass-chrome inline-flex flex-wrap items-center gap-1 rounded-2xl border p-1"
            >
              {(
                [
                  {
                    id: "all",
                    label: t("plans.filters.all", { defaultValue: "全部计划" }),
                  },
                  {
                    id: "upcoming",
                    label: t("plans.filters.upcoming", { defaultValue: "进行中" }),
                  },
                  {
                    id: "withCourse",
                    label: t("plans.filters.withCourse", { defaultValue: "已关联课程" }),
                  },
                ] as const
              ).map((item) => (
                <button
                  key={item.id}
                  type="button"
                  data-testid={`plans-filter-${item.id}`}
                  aria-pressed={planFilter === item.id}
                  onClick={() => setPlanFilter(item.id)}
                  className={cn(
                    "rounded-xl px-3.5 py-1.5 text-xs font-medium transition-all",
                    planFilter === item.id
                      ? "ks-glass-pill border border-primary/30 bg-primary/12 text-foreground shadow-xs"
                      : "border border-transparent text-foreground/75 hover:bg-foreground/5 hover:text-foreground",
                  )}
                >
                  {item.label}
                </button>
              ))}
            </div>
          </div>

          {filteredPlans.length === 0 ? (
            <div className="ks-glass-surface flex flex-col items-center justify-center gap-2 rounded-2xl border py-10 text-center">
              <Sparkles className="size-5 text-primary/70" />
              <p className="text-sm text-foreground/75">{t("plans.empty")}</p>
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => setPlanFilter("all")}
              >
                {t("plans.filters.all", { defaultValue: "全部计划" })}
              </Button>
            </div>
          ) : (
            <div className="grid gap-4 md:grid-cols-2">
              {filteredPlans.map((plan) => {
                const linkedCourse = plan.courseId ? courseMap.get(plan.courseId) : undefined;
                return (
                  <Card key={plan.id} data-testid={`plan-card-${plan.id}`} className="flex min-w-0 flex-col">
                    <CardHeader className="flex-1">
                      <div className="flex items-start justify-between gap-2">
                        <Link to={`/plans/${plan.id}`} className="min-w-0 flex-1 hover:text-primary">
                          <CardTitle className="truncate text-base">{plan.title}</CardTitle>
                        </Link>
                        <Badge className="shrink-0 bg-muted">
                          {t("plans.materialCount", { count: plan.materialIds.length })}
                        </Badge>
                      </div>
                      {plan.goal && <CardDescription className="line-clamp-2">{plan.goal}</CardDescription>}
                      <div className="flex flex-wrap gap-1.5 pt-1 text-xs text-muted-foreground">
                        {plan.deadline && (
                          <Badge>
                            {t("plans.deadlineLabel", { date: dateFmt.format(new Date(plan.deadline)) })}
                          </Badge>
                        )}
                        {linkedCourse && (
                          <Badge>{t("plans.courseLabel", { title: linkedCourse.title })}</Badge>
                        )}
                      </div>
                    </CardHeader>
                    <CardContent className="flex items-center justify-between gap-2 pt-0">
                      <Link
                        to={`/plans/${plan.id}`}
                        className={buttonVariants({ variant: "outline", size: "sm" })}
                      >
                        {t("common.open")}
                      </Link>
                      <div className="flex items-center gap-1">
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          aria-label={t("common.edit")}
                          onClick={() => startEdit(plan)}
                        >
                          <Pencil className="size-4" />
                        </Button>
                        <Button
                          type="button"
                          variant="ghost"
                          size="icon"
                          aria-label={t("common.delete")}
                          disabled={deleteMutation.isPending}
                          onClick={() => setConfirmDeletePlan(plan)}
                        >
                          <Trash2 className="size-4 text-destructive" />
                        </Button>
                      </div>
                    </CardContent>
                  </Card>
                );
              })}
            </div>
          )}
        </div>
      )}

      <ConfirmModal
        isOpen={Boolean(confirmDeletePlan)}
        title={t("common.delete")}
        description={
          confirmDeletePlan
            ? t("plans.deleteConfirm", { title: confirmDeletePlan.title })
            : ""
        }
        isPending={deleteMutation.isPending}
        onCancel={() => setConfirmDeletePlan(null)}
        onConfirm={() => {
          if (!confirmDeletePlan) return;
          deleteMutation.mutate(confirmDeletePlan.id, {
            onSettled: () => setConfirmDeletePlan(null),
          });
        }}
      />
    </div>
  );
}
