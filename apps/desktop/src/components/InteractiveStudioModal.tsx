import { useEffect, useId, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Code2, Layers, Sparkles, Trash2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { ConfirmModal } from "@/components/ConfirmModal";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Input, Label, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type ArtifactDetail, type InteractiveTemplateView } from "@/lib/ipc";
import { cn } from "@/lib/utils";

export interface InteractiveStudioModalProps {
  isOpen: boolean;
  onClose: () => void;
  courseId?: string;
  materialId?: string;
  planId?: string;
  onCreated?: (artifact: ArtifactDetail) => void;
}

type StudioTab = "templates" | "freeHtml" | "manage";

function pickLocalizedText(
  map: Record<string, string> | undefined,
  lang: string,
  fallback = "",
): string {
  if (!map) return fallback;
  return map[lang] ?? map["zh-CN"] ?? map["en-US"] ?? Object.values(map)[0] ?? fallback;
}

export function InteractiveStudioModal({
  isOpen,
  ...rest
}: InteractiveStudioModalProps) {
  if (!isOpen) return null;
  const modal = <InteractiveStudioModalInner {...rest} />;
  if (typeof document !== "undefined" && document.body) {
    return createPortal(modal, document.body);
  }
  return modal;
}

function InteractiveStudioModalInner({
  onClose,
  courseId,
  materialId,
  planId,
  onCreated,
}: Omit<InteractiveStudioModalProps, "isOpen">) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const titleId = useId();

  const [tab, setTab] = useState<StudioTab>("templates");
  const [selectedSlug, setSelectedSlug] = useState<string>("");
  const [title, setTitle] = useState("");
  const [prompt, setPrompt] = useState("");
  const [rawHtml, setRawHtml] = useState("");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [statusMsg, setStatusMsg] = useState<string | null>(null);
  const [pendingDeleteTemplate, setPendingDeleteTemplate] =
    useState<InteractiveTemplateView | null>(null);

  const templatesQuery = useQuery({
    queryKey: ["interactiveTemplates"],
    queryFn: api.interactiveTemplateList,
  });

  const templates = useMemo(() => templatesQuery.data ?? [], [templatesQuery.data]);
  const effectiveSelectedSlug = useMemo(() => {
    if (selectedSlug && templates.some((tpl) => tpl.slug === selectedSlug)) {
      return selectedSlug;
    }
    return templates[0]?.slug ?? "";
  }, [selectedSlug, templates]);

  const effectiveCourseId = planId || materialId ? null : (courseId ?? null);

  const createMutation = useMutation({
    mutationFn: async () => {
      const trimmedTitle = title.trim();
      if (tab === "templates") {
        return api.interactiveArtifactCreate({
          courseId: effectiveCourseId,
          materialId: materialId ?? null,
          planId: planId ?? null,
          templateSlug: effectiveSelectedSlug,
          title: trimmedTitle,
          prompt: prompt.trim() || trimmedTitle,
          outLang: i18n.language,
        });
      }
      return api.interactiveArtifactCreate({
        courseId: effectiveCourseId,
        materialId: materialId ?? null,
        planId: planId ?? null,
        title: trimmedTitle,
        rawHtml,
        outLang: i18n.language,
      });
    },
    onMutate: () => {
      setErrorMsg(null);
      setStatusMsg(null);
    },
    onSuccess: async (detail) => {
      await qc.invalidateQueries({ queryKey: ["artifacts"] });
      onClose();
      onCreated?.(detail);
      navigate(`/artifacts/${detail.summary.id}`);
    },
    onError: (err) => setErrorMsg(errorText(err)),
  });

  const deleteTemplateMutation = useMutation({
    mutationFn: (id: string) => api.interactiveTemplateDelete(id),
    onMutate: () => {
      setErrorMsg(null);
      setStatusMsg(null);
    },
    onSuccess: async () => {
      setPendingDeleteTemplate(null);
      setStatusMsg(t("interactive.templateDeleted"));
      await qc.invalidateQueries({ queryKey: ["interactiveTemplates"] });
    },
    onError: (err) => {
      setPendingDeleteTemplate(null);
      setErrorMsg(errorText(err));
    },
  });

  const isBusy = createMutation.isPending || deleteTemplateMutation.isPending;

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !pendingDeleteTemplate && !isBusy) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [isBusy, onClose, pendingDeleteTemplate]);

  const builtinTemplates = templates.filter((tpl) => tpl.source === "builtin");
  const customTemplates = templates.filter((tpl) => tpl.source !== "builtin");

  const canSubmit =
    tab === "templates"
      ? Boolean(effectiveSelectedSlug && title.trim() && (prompt.trim() || title.trim()))
      : tab === "freeHtml"
        ? Boolean(title.trim() && rawHtml.trim())
        : false;

  return (
    <>
      <div
        data-testid="interactive-studio-modal-backdrop"
        className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
        onClick={(e) => {
          if (e.target === e.currentTarget && !isBusy && !pendingDeleteTemplate) {
            onClose();
          }
        }}
      >
        <div
          role="dialog"
          aria-modal="true"
          aria-labelledby={titleId}
          data-testid="interactive-studio-modal"
          className="ks-glass-dense flex max-h-[90vh] w-full max-w-3xl flex-col overflow-hidden rounded-2xl border"
        >
          <div className="flex items-start justify-between gap-3 border-b border-border px-5 py-4">
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <Sparkles className="size-4 text-primary" />
                <h2 id={titleId} className="text-base font-semibold">
                  {t("interactive.studio")}
                </h2>
              </div>
              <p className="mt-0.5 text-xs text-muted-foreground">
                {t("interactive.studioDesc")}
              </p>
            </div>
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={t("common.close")}
              disabled={isBusy}
              onClick={onClose}
            >
              <X className="size-4" />
            </Button>
          </div>

        <div className="flex items-center gap-1 border-b border-border bg-muted/30 px-5 py-2">
          <button
            type="button"
            data-testid="interactive-tab-templates"
            onClick={() => {
              setTab("templates");
              setErrorMsg(null);
            }}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium transition-colors",
              tab === "templates"
                ? "ks-glass-pill border text-foreground"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            <Layers className="size-3.5" />
            {t("interactive.templates")}
          </button>
          <button
            type="button"
            data-testid="interactive-tab-free-html"
            onClick={() => {
              setTab("freeHtml");
              setErrorMsg(null);
            }}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium transition-colors",
              tab === "freeHtml"
                ? "ks-glass-pill border text-foreground"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            <Code2 className="size-3.5" />
            {t("interactive.freeHtml")}
          </button>
          <button
            type="button"
            data-testid="interactive-tab-manage"
            onClick={() => {
              setTab("manage");
              setErrorMsg(null);
            }}
            className={cn(
              "inline-flex items-center gap-1.5 rounded-md px-3 py-1.5 text-xs font-medium transition-colors",
              tab === "manage"
                ? "ks-glass-pill border text-foreground"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            {t("interactive.customTemplates")}
          </button>
        </div>

        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4">
          {errorMsg && (
            <div
              role="alert"
              data-testid="interactive-studio-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {errorMsg}
            </div>
          )}

          {statusMsg && (
            <div
              role="status"
              data-testid="interactive-studio-status"
              className="rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300"
            >
              {statusMsg}
            </div>
          )}

          {tab === "templates" && (
            <div className="space-y-4">
              {templatesQuery.isLoading ? (
                <div className="py-6 text-center text-xs text-muted-foreground">
                  {t("common.loading")}
                </div>
              ) : templatesQuery.isError ? (
                <div
                  role="alert"
                  data-testid="interactive-templates-error"
                  className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-xs text-destructive"
                >
                  {errorText(templatesQuery.error)}
                </div>
              ) : templates.length === 0 ? (
                <div className="rounded-lg border border-border bg-muted/30 p-4 text-center text-xs text-muted-foreground">
                  {t("interactive.emptyTemplates")}
                </div>
              ) : (
                <div className="grid gap-2 sm:grid-cols-2">
                  {templates.map((tpl: InteractiveTemplateView) => {
                    const selected = effectiveSelectedSlug === tpl.slug;
                    const name = pickLocalizedText(tpl.name, i18n.language, tpl.slug);
                    const desc = pickLocalizedText(tpl.description, i18n.language);
                    return (
                      <button
                        key={tpl.id}
                        type="button"
                        data-testid={`interactive-template-option-${tpl.slug}`}
                        aria-pressed={selected}
                        disabled={createMutation.isPending}
                        onClick={() => setSelectedSlug(tpl.slug)}
                        className={cn(
                          "flex flex-col items-start gap-1 rounded-lg border p-3 text-left transition-colors",
                          selected
                            ? "ks-glass-pill border-primary bg-primary/10"
                            : "ks-glass-surface hover:bg-accent/45",
                        )}
                      >
                        <div className="flex w-full items-center justify-between gap-2">
                          <span className="truncate text-sm font-medium">{name}</span>
                          <Badge className="bg-muted text-[10px]">
                            {tpl.source === "builtin"
                              ? t("skills.builtinBadge")
                              : t("skills.customBadge")}
                          </Badge>
                        </div>
                        {desc && (
                          <p className="line-clamp-2 text-xs text-muted-foreground">{desc}</p>
                        )}
                      </button>
                    );
                  })}
                </div>
              )}

              <div className="space-y-1.5">
                <Label htmlFor="interactive-title-input">{t("interactive.titleLabel")}</Label>
                <Input
                  id="interactive-title-input"
                  data-testid="interactive-title-input"
                  value={title}
                  disabled={createMutation.isPending}
                  placeholder={t("interactive.titlePlaceholder")}
                  onChange={(e) => setTitle(e.target.value)}
                />
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="interactive-prompt-input">{t("interactive.promptLabel")}</Label>
                <Textarea
                  id="interactive-prompt-input"
                  data-testid="interactive-prompt-input"
                  rows={4}
                  value={prompt}
                  disabled={createMutation.isPending}
                  placeholder={t("interactive.promptPlaceholder")}
                  onChange={(e) => setPrompt(e.target.value)}
                />
              </div>
            </div>
          )}

          {tab === "freeHtml" && (
            <div className="space-y-4">
              <div className="space-y-1.5">
                <Label htmlFor="interactive-free-title-input">{t("interactive.titleLabel")}</Label>
                <Input
                  id="interactive-free-title-input"
                  data-testid="interactive-title-input"
                  value={title}
                  disabled={createMutation.isPending}
                  placeholder={t("interactive.titlePlaceholder")}
                  onChange={(e) => setTitle(e.target.value)}
                />
              </div>

              <div className="space-y-1.5">
                <Label htmlFor="interactive-raw-html-input">{t("interactive.htmlLabel")}</Label>
                <Textarea
                  id="interactive-raw-html-input"
                  data-testid="interactive-raw-html-input"
                  rows={10}
                  className="font-mono text-xs"
                  value={rawHtml}
                  disabled={createMutation.isPending}
                  placeholder={t("interactive.htmlPlaceholder")}
                  onChange={(e) => setRawHtml(e.target.value)}
                />
              </div>
            </div>
          )}

          {tab === "manage" && (
            <div className="space-y-4">
              {templatesQuery.isError && (
                <div
                  role="alert"
                  data-testid="interactive-templates-error"
                  className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-xs text-destructive"
                >
                  {errorText(templatesQuery.error)}
                </div>
              )}
              <div className="space-y-2">
                <h3 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                  {t("interactive.customTemplates")}
                </h3>
                {customTemplates.length === 0 ? (
                  <p className="rounded-lg border border-border bg-muted/30 p-3 text-xs text-muted-foreground">
                    {t("interactive.noCustomTemplates")}
                  </p>
                ) : (
                  <div className="space-y-2">
                    {customTemplates.map((tpl) => {
                      const name = pickLocalizedText(tpl.name, i18n.language, tpl.slug);
                      return (
                        <div
                          key={tpl.id}
                          data-testid={`interactive-custom-template-${tpl.id}`}
                          className="ks-glass-surface flex items-center justify-between gap-3 rounded-xl border px-3 py-2"
                        >
                          <div className="min-w-0">
                            <div className="truncate text-sm font-medium">{name}</div>
                            <div className="text-xs text-muted-foreground">
                              {tpl.slug} · {tpl.category}
                            </div>
                          </div>
                          <Button
                            type="button"
                            variant="ghost"
                            size="sm"
                            data-testid={`interactive-delete-template-${tpl.id}`}
                            disabled={deleteTemplateMutation.isPending}
                            onClick={() => setPendingDeleteTemplate(tpl)}
                          >
                            <Trash2 className="size-3.5 text-destructive" />
                            {t("interactive.deleteTemplate")}
                          </Button>
                        </div>
                      );
                    })}
                  </div>
                )}
              </div>

              <div className="space-y-2">
                <h3 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                  {t("interactive.builtinTemplates")}
                </h3>
                <div className="grid gap-2 sm:grid-cols-2">
                  {builtinTemplates.map((tpl) => (
                    <div
                      key={tpl.id}
                      className="rounded-lg border border-border bg-muted/20 px-3 py-2"
                    >
                      <div className="truncate text-sm font-medium">
                        {pickLocalizedText(tpl.name, i18n.language, tpl.slug)}
                      </div>
                      <div className="text-xs text-muted-foreground">{tpl.slug}</div>
                    </div>
                  ))}
                </div>
              </div>
            </div>
          )}
        </div>

          <div className="flex items-center justify-end gap-2 border-t border-border px-5 py-3">
            <Button
              type="button"
              variant="outline"
              disabled={isBusy}
              onClick={onClose}
            >
              {t("common.close")}
            </Button>
            {tab !== "manage" && (
              <Button
                type="button"
                data-testid="interactive-generate-btn"
                disabled={!canSubmit || isBusy}
                onClick={() => createMutation.mutate()}
              >
                <Sparkles className="size-4" />
                {createMutation.isPending
                  ? t("interactive.generating")
                  : t("interactive.generate")}
              </Button>
            )}
          </div>
        </div>
      </div>

      <ConfirmModal
        isOpen={Boolean(pendingDeleteTemplate)}
        title={t("interactive.deleteTemplate")}
        description={t("interactive.deleteTemplateConfirm", {
          name: pendingDeleteTemplate
            ? pickLocalizedText(
                pendingDeleteTemplate.name,
                i18n.language,
                pendingDeleteTemplate.slug,
              )
            : "",
        })}
        isPending={deleteTemplateMutation.isPending}
        onCancel={() => {
          if (!deleteTemplateMutation.isPending) {
            setPendingDeleteTemplate(null);
          }
        }}
        onConfirm={() => {
          if (pendingDeleteTemplate) {
            deleteTemplateMutation.mutate(pendingDeleteTemplate.id);
          }
        }}
      />
    </>
  );
}
