import { useMemo, useRef, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { BookOpen, FileText, FolderPlus, Plus, Search } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader, useWidgetStyleMode } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import { LearningSpaceTabs } from "@/components/LearningSpaceTabs";
import { CardActions } from "@/components/CardActions";
import { Button, buttonVariants } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { invalidateMaterialScopeQueries } from "@/components/learning/LearningWorkspaceTabs";
import { api, type Course } from "@/lib/ipc";

type CourseFilterMode = "all" | "withMaterials" | "emptyOnly";

function matchesFilter(course: Course, mode: CourseFilterMode) {
  return mode === "all" || (mode === "withMaterials" ? course.materialCount > 0 : course.materialCount <= 0);
}

function matchesSearch(course: Course, query: string) {
  return !query || course.title.toLowerCase().includes(query) ||
    (course.description ?? "").toLowerCase().includes(query);
}

export function CoursesPage() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const widgetStyle = useWidgetStyleMode();

  const [editing, setEditing] = useState<Course | "new" | null>(null);
  const [courseFilter, setCourseFilter] = useState<CourseFilterMode>("all");
  const [searchQuery, setSearchQuery] = useState("");
  const search = searchQuery.trim().toLowerCase();
  const [title, setTitle] = useState("");
  const [description, setDescription] = useState("");
  const titleInput = useRef<HTMLInputElement>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [confirmDeleteCourse, setConfirmDeleteCourse] = useState<Course | null>(null);

  const coursesQuery = useQuery({
    queryKey: ["courses", { includeImplicit: false }],
    queryFn: () => api.courseList(false),
  });

  const saveMutation = useMutation({
    mutationFn: ({ id, title, description }: { id: string | null; title: string; description: string | null }) =>
      id ? api.courseUpdate(id, title, description) : api.courseCreate(title, description),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["courses"] }),
  });

  const deleteMutation = useMutation({
    mutationFn: (id: string) => api.courseDelete(id),
    onMutate: () => setActionError(null),
    onSuccess: async () => {
      setActionError(null);
      await invalidateMaterialScopeQueries(qc);
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const openEditor = (course: Course | "new") => {
    if (course === "new" ? editing === "new" : editing && editing !== "new" && course.id === editing.id) {
      titleInput.current?.focus();
      return;
    }
    // Stop observing the earlier form without cancelling its database write.
    saveMutation.reset();
    setEditing(course);
    setTitle(course === "new" ? "" : course.title);
    setDescription(course === "new" ? "" : course.description ?? "");
  };

  const handleSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (!editing || !title.trim() || saveMutation.isPending) return;
    saveMutation.mutate({
      id: editing === "new" ? null : editing.id,
      title: title.trim(),
      description: description.trim() || null,
    }, {
      onSuccess: (saved) => {
        if (!matchesFilter(saved, courseFilter)) setCourseFilter("all");
        if (!matchesSearch(saved, search)) setSearchQuery("");
        setEditing(null);
      },
    });
  };

  const courses = useMemo(() => coursesQuery.data ?? [], [coursesQuery.data]);
  const totalMaterialsCount = useMemo(
    () => courses.reduce((sum, c) => sum + (c.materialCount || 0), 0),
    [courses],
  );
  const filteredCourses = useMemo(
    () => courses.filter((course) => matchesFilter(course, courseFilter) && matchesSearch(course, search)),
    [courseFilter, courses, search],
  );

  return (
    <div className="@container/courses min-w-0 space-y-4">
      <LearningSpaceTabs activeTab="courses" />
      <PageHeader
        title={t("courses.title")}
        meta={
          widgetStyle === "bento" && courses.length > 0 && (
            <div data-testid="courses-bento-kpis" className="flex flex-wrap gap-x-4 gap-y-1 text-[13px] text-muted-foreground">
              <span data-testid="courses-kpi-total" className="inline-flex items-center gap-1.5">
                <BookOpen className="size-3.5" />
                {t("courses.kpi.totalCourses")}
                <strong className="font-medium text-foreground tabular-nums">{courses.length}</strong>
              </span>
              <span data-testid="courses-kpi-materials" className="inline-flex items-center gap-1.5">
                <FileText className="size-3.5" />
                {t("courses.kpi.totalMaterials")}
                <strong className="font-medium text-foreground tabular-nums">{totalMaterialsCount}</strong>
              </span>
            </div>
          )
        }
        actions={
          courses.length > 0 && (
            <Button type="button" size="sm" onClick={() => openEditor("new")}>
              <Plus className="size-4" />
              {t("courses.create")}
            </Button>
          )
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
        <Card key={editing === "new" ? "new" : editing.id} data-testid="course-form-card">
          <CardHeader>
            <CardTitle className="flex items-center gap-2 text-base">
              <FolderPlus className="size-4 text-primary-text" />
              {editing === "new" ? t("courses.createTitle") : t("courses.editTitle")}
            </CardTitle>
          </CardHeader>
          <CardContent>
            <form onSubmit={handleSubmit} className="space-y-4">
              <div className="space-y-1.5">
                <Label htmlFor="course-title">{t("courses.courseTitle")}</Label>
                <Input
                  id="course-title"
                  ref={titleInput}
                  autoFocus
                  disabled={saveMutation.isPending}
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
                  disabled={saveMutation.isPending}
                  rows={2}
                  value={description}
                  onChange={(e) => setDescription(e.target.value)}
                  placeholder={t("courses.courseDescPlaceholder")}
                />
              </div>
              {saveMutation.isError && <p role="alert" className="text-xs text-destructive">{errorText(saveMutation.error)}</p>}
              <div className="flex items-center gap-2">
                <Button type="submit" size="sm" disabled={saveMutation.isPending || !title.trim()}>
                  {t("common.save")}
                </Button>
                <Button type="button" variant="ghost" size="sm" disabled={saveMutation.isPending} onClick={() => setEditing(null)}>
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
        <div role="alert" className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
          <span className="min-w-0 [overflow-wrap:anywhere]">{errorText(coursesQuery.error)}</span>
          <Button type="button" size="sm" variant="outline" disabled={coursesQuery.isFetching} onClick={() => void coursesQuery.refetch()}>
            {t("common.retry")}
          </Button>
        </div>
      ) : courses.length === 0 ? (
        !editing && (
          <EmptyState
            icon={BookOpen}
            title={t("courses.empty")}
            description={t("courses.emptyDesc")}
            action={
              <Button type="button" size="sm" onClick={() => openEditor("new")}>
                <Plus className="size-4" />
                {t("courses.create")}
              </Button>
            }
          />
        )
      ) : (
        <div className="space-y-4">
          <div
            data-testid="courses-filter-bar"
            className="flex flex-wrap items-center justify-between gap-3"
          >
            <div className="ks-segments">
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
                >
                  {item.label}
                </button>
              ))}
            </div>

            <div className="relative min-w-0 flex-[1_1_14rem] @min-[660px]/courses:max-w-xs">
              <Search aria-hidden="true" className="pointer-events-none absolute top-1/2 left-3 z-10 size-3.5 -translate-y-1/2 text-muted-foreground" />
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
            <div className="flex flex-wrap items-center justify-center gap-x-3 gap-y-2 py-4 text-center">
              <BookOpen className="size-5 text-primary/70" />
              <p className="ks-prompt-title">{t("courses.filters.noMatches")}</p>
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => {
                  setCourseFilter("all");
                  setSearchQuery("");
                }}
              >
                {t("courses.filters.clear")}
              </Button>
            </div>
          ) : (
            <div className="grid gap-4 @min-[680px]/courses:grid-cols-2">
              {filteredCourses.map((course) => (
                <Card
                  key={course.id}
                  variant="flat"
                  data-testid={`course-card-${course.id}`}
                  className="flex min-w-0 flex-col"
                >
                  <CardHeader className="flex-1">
                    <div className="flex items-start justify-between gap-2">
                      <Link to={`/courses/${course.id}`} className="group min-w-0 flex-1">
                        <CardTitle title={course.title} className="line-clamp-2 text-base [overflow-wrap:anywhere] group-hover:text-primary-text">
                          {course.title}
                        </CardTitle>
                      </Link>
                      <span className="shrink-0 text-xs text-muted-foreground">
                        {t("courses.materialCount", { count: course.materialCount })}
                      </span>
                    </div>
                    {course.description && (
                      <CardDescription className="line-clamp-2 [overflow-wrap:anywhere]">{course.description}</CardDescription>
                    )}
                  </CardHeader>
                  <CardContent className="flex items-center justify-between gap-2 pt-0">
                    <Link
                      to={`/courses/${course.id}`}
                      className={buttonVariants({ variant: "subtle", size: "sm" })}
                    >
                      {t("common.open")}
                    </Link>
                    <CardActions
                      title={course.title}
                      onEdit={() => openEditor(course)}
                      onRequestDelete={() => setConfirmDeleteCourse(course)}
                      deleting={deleteMutation.isPending}
                    />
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
