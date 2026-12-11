import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { BookOpen, FileText, FolderPlus, Pencil, Plus, Trash2 } from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader } from "@/components/common";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Button, buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Course } from "@/lib/ipc";

export function CoursesPage() {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();

  const [editing, setEditing] = useState<Course | "new" | null>(null);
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

  const courses = coursesQuery.data ?? [];

  return (
    <div className="space-y-6">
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
        <div className="grid gap-4 md:grid-cols-2">
          {courses.map((course) => (
            <Card key={course.id} data-testid={`course-card-${course.id}`} className="flex flex-col">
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
