import { useMemo, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { BookOpen, FileText, FolderPlus, Pencil, Plus, Search, Trash2 } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader, useWidgetStyleMode } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import { LearningSpaceTabs } from "@/components/LearningSpaceTabs";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Course } from "@/lib/ipc";
import { cn } from "@/lib/utils";

type CourseFilterMode = "all" | "withMaterials" | "emptyOnly";

export function CoursesPage() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const widgetStyle = useWidgetStyleMode();

  const [editing, setEditing] = useState<Course | "new" | null>(null);
  const [courseFilter, setCourseFilter] = useState<CourseFilterMode>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const [formError, setFormError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmDeleteCourse, setConfirmDeleteCourse] = useState<Course | null>(null);

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: () => api.courseList(false),
  });

  const saveMutation = useMutation({
    mutationFn: async () => {
      if (editing === "new") {
        return api.courseCreate(title.trim(), description.trim() || null);
      }
      if (editing) {
        return api.courseUpdate(editing.id, title.trim(), description.trim() || null);
      }
      throw new Error("No active course form");
    },
    onSuccess: async () => {
      setEditing(null);
      setTitle("");
      setDescription("");
      setFormError(null);
      await qc.invalidateQueries({ queryKey: ["courses"] });
    },
    onError: (err) => setFormError(errorText(err)),
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.courseDelete(id),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setActionError(null);
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["courses"] }),
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["material"] }),
        qc.invalidateQueries({ queryKey: ["knowledgePoints"] }),
        qc.invalidateQueries({ queryKey: ["knowledgeGraph"] }),
        qc.invalidateQueries({ queryKey: ["prereqCheck"] }),
        qc.invalidateQueries({ queryKey: ["questions"] }),
        qc.invalidateQueries({ queryKey: ["question"] }),
        qc.invalidateQueries({ queryKey: ["attempts"] }),
        qc.invalidateQueries({ queryKey: ["flashcards"] }),
        qc.invalidateQueries({ queryKey: ["reviewDueCards"] }),
        qc.invalidateQueries({ queryKey: ["mistakes"] }),
        qc.invalidateQueries({ queryKey: ["artifacts"] }),
        qc.invalidateQueries({ queryKey: ["artifact"] }),
        qc.invalidateQueries({ queryKey: ["plans"] }),
        qc.invalidateQueries({ queryKey: ["planSchedule"] }),
        qc.invalidateQueries({ queryKey: ["planDailyTasks"] }),
        qc.invalidateQueries({ queryKey: ["todayTasks"] }),
        qc.invalidateQueries({ queryKey: ["homeTodayTasks"] }),
        qc.invalidateQueries({ queryKey: ["tutorSessions"] }),
        qc.invalidateQueries({ queryKey: ["tutorSession"] }),
      ]);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const startNew = () => {
    setEditing("new");
    setTitle("");
    setDescription("");
    setFormError(null);
  };

  const startEdit = (course: Course) => {
    setEditing(course);
    setTitle(course.title);
    setDescription(course.description ?? "");
    setFormError(null);
  };

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!title.trim()) return;
    saveMutation.mutate();
  };

  const courses = useMemo(() => coursesQuery.data ?? [], [coursesQuery.data]);
  const totalMaterialsCount = useMemo(
    () => courses.reduce((sum, c) => sum + (c.materialCount || 0), 0),
    [courses],
  );
  const filteredCourses = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    return courses.filter((course) => {
      if (courseFilter === "withMaterials" && course.materialCount <= 0) return false;
      if (courseFilter === "emptyOnly" && course.materialCount > 0) return false;
      if (q) {
        const inTitle = course.title.toLowerCase().includes(q);
        const inDesc = (course.description ?? "").toLowerCase().includes(q);
        if (!inTitle && !inDesc) return false;
      }
      return true;
    });
  }, [courseFilter, courses, searchQuery]);

  return (
    <div className="space-y-6">
      <LearningSpaceTabs activeTab="courses" />
      <PageHeader
        title={t("courses.title")}
        actions={
          <div className="flex items-center gap-2">
            <Link to="/files" className={buttonVariants({ variant: "outline", size: "sm" })}>
              <FileText className="size-4" />
              {t("courses.goToFiles")}
            </Link>
            <Button type="button" size="sm" onClick={startNew}>
              <Plus className="size-4" />
              {t("courses.create")}
            </Button>
          </div>
        }
      />

      {actionError && (
        <div
          role="alert"
          data-testid="courses-action-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-sm text-destructive"
        >
          {actionError}
        </div>
      )}

      {editing && (
        <Card data-testid="course-form-card">
          <CardHeader>
            <CardTitle className="flex items-center gap-2 text-base">
              <FolderPlus className="size-4 text-primary" />
              {editing === "new" ? t("courses.createTitle") : t("courses.editTitle")}
            </CardTitle>
          </CardHeader>
          <CardContent>
            <form onSubmit={handleSubmit} className="space-y-4">
              <div className="space-y-1.5">
                <Label htmlFor="course-title">{t("courses.courseTitle")}</Label>
                <Input
                  id="course-title"
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                  placeholder={t("courses.courseTitlePlaceholder")}
                  required
                />
              </div>
              <div className="space-y-1.5">
                <Label htmlFor="course-desc">{t("courses.courseDesc")}</Label>
                <Textarea
                  id="course-desc"
                  rows={2}
                  value={description}
                  onChange={(e) => setDescription(e.target.value)}
                  placeholder={t("courses.courseDescPlaceholder")}
                />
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

      {coursesQuery.isLoading ? (
        <div className="py-12 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
      ) : coursesQuery.error ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
          {errorText(coursesQuery.error)}
        </div>
      ) : courses.length === 0 ? (
        <EmptyState
          icon={BookOpen}
          title={t("courses.empty")}
          description={t("courses.emptyDesc")}
          action={
            <Button type="button" size="sm" onClick={startNew}>
              <Plus className="size-4" />
              {t("courses.create")}
            </Button>
          }
        />
      ) : (
        <div className="space-y-4">
          {widgetStyle === "bento" && (
            <div data-testid="courses-bento-kpis" className="grid gap-3 sm:grid-cols-2">
              <div
                data-testid="courses-kpi-total"
                className="ks-glass-surface flex items-center justify-between gap-3 rounded-2xl border p-4"
              >
                <div className="min-w-0 space-y-1">
                  <div className="text-xs font-medium text-muted-foreground">
                    {t("courses.kpi.totalCourses", { defaultValue: "课程总数" })}
                  </div>
                  <div className="text-2xl font-bold tracking-tight text-foreground tabular-nums">
                    {courses.length}
                  </div>
                </div>
                <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-primary/14 text-primary">
                  <BookOpen className="size-4" />
                </div>
              </div>

              <div
                data-testid="courses-kpi-materials"
                className="ks-glass-surface flex items-center justify-between gap-3 rounded-2xl border p-4"
              >
                <div className="min-w-0 space-y-1">
                  <div className="text-xs font-medium text-muted-foreground">
                    {t("courses.kpi.totalMaterials", { defaultValue: "归档资料" })}
                  </div>
                  <div className="text-2xl font-bold tracking-tight text-emerald-600 tabular-nums dark:text-emerald-400">
                    {totalMaterialsCount}
                  </div>
                </div>
                <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-emerald-500/14 text-emerald-600 dark:text-emerald-400">
                  <FileText className="size-4" />
                </div>
              </div>
            </div>
          )}

          <div
            data-testid="courses-filter-bar"
            className="flex flex-wrap items-center justify-between gap-3"
          >
            <div className="ks-glass-chrome inline-flex flex-wrap items-center gap-1 rounded-2xl border p-1">
              {(
                [
                  {
                    id: "all",
                    label: t("courses.filters.all", { defaultValue: "全部课程" }),
                  },
                  {
                    id: "withMaterials",
                    label: t("courses.filters.withMaterials", { defaultValue: "含资料" }),
                  },
                  {
                    id: "emptyOnly",
                    label: t("courses.filters.emptyOnly", { defaultValue: "待导入" }),
                  },
                ] as const
              ).map((item) => (
                <button
                  key={item.id}
                  type="button"
                  data-testid={`courses-filter-${item.id}`}
                  aria-pressed={courseFilter === item.id}
                  onClick={() => setCourseFilter(item.id)}
                  className={cn(
                    "rounded-xl px-3.5 py-1.5 text-xs font-medium transition-all",
                    courseFilter === item.id
                      ? "ks-glass-pill border border-primary/30 bg-primary/12 text-foreground shadow-xs"
                      : "border border-transparent text-foreground/75 hover:bg-foreground/5 hover:text-foreground",
                  )}
                >
                  {item.label}
                </button>
              ))}
            </div>

            <div className="relative min-w-[220px] flex-1 sm:max-w-xs">
              <Search className="pointer-events-none absolute top-1/2 left-3 size-3.5 -translate-y-1/2 text-muted-foreground" />
              <Input
                data-testid="courses-search-input"
                value={searchQuery}
                onChange={(e) => setSearchQuery(e.target.value)}
                placeholder={t("courses.filters.searchPlaceholder", {
                  defaultValue: "筛选课程名称或简介…",
                })}
                aria-label={t("courses.filters.searchPlaceholder", {
                  defaultValue: "筛选课程名称或简介…",
                })}
                className="h-9 rounded-xl pl-8.5 text-xs"
              />
            </div>
          </div>

          {filteredCourses.length === 0 ? (
            <div className="ks-glass-surface flex flex-col items-center justify-center gap-2 rounded-2xl border py-10 text-center">
              <BookOpen className="size-5 text-primary/70" />
              <p className="text-sm text-foreground/75">{t("courses.empty")}</p>
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => {
                  setCourseFilter("all");
                  setSearchQuery("");
                }}
              >
                {t("courses.filters.all", { defaultValue: "全部课程" })}
              </Button>
            </div>
          ) : (
            <div className="grid gap-4 md:grid-cols-2">
              {filteredCourses.map((course) => (
                <Card
                  key={course.id}
                  data-testid={`course-card-${course.id}`}
                  className="flex min-w-0 flex-col"
                >
                  <CardHeader className="flex-1">
                    <div className="flex items-start justify-between gap-2">
                      <Link to={`/courses/${course.id}`} className="group min-w-0 flex-1">
                        <CardTitle className="truncate text-base group-hover:text-primary">
                          {course.title}
                        </CardTitle>
                      </Link>
                      <Badge className="shrink-0 bg-muted">
                        {t("courses.materialCount", { count: course.materialCount })}
                      </Badge>
                    </div>
                    {course.description && (
                      <CardDescription className="line-clamp-2">{course.description}</CardDescription>
                    )}
                  </CardHeader>
                  <CardContent className="flex items-center justify-between gap-2 pt-0">
                    <Link
                      to={`/courses/${course.id}`}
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
                        onClick={() => startEdit(course)}
                      >
                        <Pencil className="size-4" />
                      </Button>
                      <Button
                        type="button"
                        variant="ghost"
                        size="icon"
                        aria-label={t("common.delete")}
                        disabled={deleteMutation.isPending}
                        onClick={() => setConfirmDeleteCourse(course)}
                      >
                        <Trash2 className="size-4 text-destructive" />
                      </Button>
                    </div>
                  </CardContent>
                </Card>
              ))}
            </div>
          )}
        </div>
      )}

      <ConfirmModal
        isOpen={Boolean(confirmDeleteCourse)}
        title={t("common.delete")}
        description={
          confirmDeleteCourse
            ? t("courses.deleteConfirm", { title: confirmDeleteCourse.title })
            : ""
        }
        isPending={deleteMutation.isPending}
        onCancel={() => setConfirmDeleteCourse(null)}
        onConfirm={() => {
          if (!confirmDeleteCourse) return;
          deleteMutation.mutate(confirmDeleteCourse.id, {
            onSettled: () => setConfirmDeleteCourse(null),
          });
        }}
      />
    </div>
  );
}
