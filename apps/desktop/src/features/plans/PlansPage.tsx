import { useEffect, useMemo, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { CalendarCheck, Pencil, Plus, Trash2 } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Material, type StudyPlan } from "@/lib/ipc";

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

  const [editing, setEditing] = useState<StudyPlan | "new" | null>(null);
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
  const plans = plansQuery.data ?? [];

  return (
    <div className="space-y-6">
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
        />
      ) : (
        <div className="grid gap-4 md:grid-cols-2">
          {plans.map((plan) => {
            const linkedCourse = plan.courseId ? courseMap.get(plan.courseId) : undefined;
            return (
              <Card key={plan.id} data-testid={`plan-card-${plan.id}`} className="flex flex-col">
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
