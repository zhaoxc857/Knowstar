import { useEffect, useId, useState } from "react";
import { createPortal } from "react-dom";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  ClipboardPaste,
  Globe,
  Loader2,
  Scissors,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input, Label, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type Material } from "@/lib/ipc";
import { cn } from "@/lib/utils";

export type ClipMode = "markdown" | "url";

export const QUICK_CLIP_PREFILL_EVENT = "knowstar:quick-clip-prefill";

export interface QuickClipPrefillDetail {
  url?: string;
  mode?: ClipMode;
}

interface PendingQuickClipPrefill {
  url: string;
  mode: ClipMode;
  at: number;
}

let pendingQuickClipPrefill: PendingQuickClipPrefill | null = null;

if (typeof window !== "undefined") {
  window.addEventListener(QUICK_CLIP_PREFILL_EVENT, (ev: Event) => {
    const detail = (ev as CustomEvent<QuickClipPrefillDetail | undefined>).detail;
    const rawUrl = typeof detail?.url === "string" ? detail.url.trim() : "";
    const nextMode: ClipMode =
      detail?.mode === "url" || detail?.mode === "markdown"
        ? detail.mode
        : rawUrl
          ? "url"
          : "markdown";
    pendingQuickClipPrefill = {
      url: rawUrl,
      mode: nextMode,
      at: Date.now(),
    };
  });
}

function consumeRecentPendingPrefill(): PendingQuickClipPrefill | null {
  if (!pendingQuickClipPrefill) return null;
  const item = pendingQuickClipPrefill;
  pendingQuickClipPrefill = null;
  if (Date.now() - item.at > 2500) {
    return null;
  }
  return item;
}

export interface QuickClipModalProps {
  isOpen: boolean;
  onClose: () => void;
  courseId?: string | null;
  onClipped?: (material: Material) => void;
  initialMode?: ClipMode;
  initialUrl?: string;
}

export function QuickClipModal({
  isOpen,
  onClose,
  courseId = null,
  onClipped,
  initialMode,
  initialUrl,
}: QuickClipModalProps) {
  if (!isOpen) return null;
  const modal = (
    <QuickClipModalInner
      onClose={onClose}
      courseId={courseId}
      onClipped={onClipped}
      initialMode={initialMode}
      initialUrl={initialUrl}
    />
  );
  if (typeof document !== "undefined" && document.body) {
    return createPortal(modal, document.body);
  }
  return modal;
}

function QuickClipModalInner({
  onClose,
  courseId,
  onClipped,
  initialMode,
  initialUrl,
}: Omit<QuickClipModalProps, "isOpen">) {
  const { t } = useTranslation();
  const qc = useQueryClient();
  const errorText = useErrorText();
  const titleId = useId();
  const clipTitleInputId = useId();
  const markdownInputId = useId();
  const urlInputId = useId();

  const [initialPrefill] = useState<PendingQuickClipPrefill | null>(() =>
    consumeRecentPendingPrefill(),
  );

  const resolvedInitialUrl = initialUrl ?? initialPrefill?.url ?? "";
  const resolvedInitialMode: ClipMode =
    initialMode ??
    (initialUrl
      ? "url"
      : initialPrefill
        ? initialPrefill.mode
        : "markdown");

  const [mode, setMode] = useState<ClipMode>(resolvedInitialMode);
  const [title, setTitle] = useState("");
  const [markdown, setMarkdown] = useState("");
  const [url, setUrl] = useState(resolvedInitialUrl);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  useEffect(() => {
    if (initialUrl !== undefined || initialMode !== undefined) {
      const nextUrl = initialUrl ?? "";
      const nextMode: ClipMode = initialMode ?? (nextUrl ? "url" : "markdown");
      setMode(nextMode);
      if (initialUrl !== undefined) {
        setUrl(nextUrl);
      }
      setErrorMsg(null);
    }
  }, [initialMode, initialUrl]);

  useEffect(() => {
    const onPrefill = (ev: Event) => {
      pendingQuickClipPrefill = null;
      const detail = (ev as CustomEvent<QuickClipPrefillDetail | undefined>).detail;
      const nextUrl = typeof detail?.url === "string" ? detail.url.trim() : "";
      const nextMode: ClipMode =
        detail?.mode === "url" || detail?.mode === "markdown"
          ? detail.mode
          : nextUrl
            ? "url"
            : "markdown";
      setMode(nextMode);
      if (typeof detail?.url === "string") {
        setUrl(nextUrl);
      }
      setErrorMsg(null);
    };
    window.addEventListener(QUICK_CLIP_PREFILL_EVENT, onPrefill);
    return () => window.removeEventListener(QUICK_CLIP_PREFILL_EVENT, onPrefill);
  }, []);

  const clipMutation = useMutation({
    mutationFn: () =>
      api.materialQuickClip({
        title: title.trim() || null,
        markdown: mode === "markdown" ? markdown : null,
        url: mode === "url" ? url.trim() : null,
        courseId: courseId ?? null,
      }),
    onMutate: () => setErrorMsg(null),
    onSuccess: async (mat) => {
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["materials"] }),
        qc.invalidateQueries({ queryKey: ["courses"] }),
        qc.invalidateQueries({ queryKey: ["usageSummary"] }),
        qc.invalidateQueries({ queryKey: ["providerBalance"] }),
      ]);
      onClipped?.(mat);
      onClose();
    },
    onError: (err) => setErrorMsg(errorText(err)),
  });

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !clipMutation.isPending) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [clipMutation.isPending, onClose]);

  const handlePasteClipboard = async () => {
    setErrorMsg(null);
    if (!navigator.clipboard?.readText) return;
    try {
      const text = await navigator.clipboard.readText();
      if (text) {
        setMarkdown((prev) => (prev ? `${prev}\n${text}` : text));
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  };

  const canSubmit =
    mode === "markdown" ? Boolean(markdown.trim()) : Boolean(url.trim());

  return (
    <div
      data-testid="quick-clip-backdrop"
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget && !clipMutation.isPending) {
          onClose();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-testid="quick-clip-modal"
        className="ks-glass-dense flex max-h-[88vh] w-full max-w-xl flex-col overflow-hidden rounded-2xl border border-border"
      >
        <div className="flex items-start justify-between gap-3 border-b border-border px-5 py-4">
          <div className="min-w-0">
            <h2 id={titleId} className="text-base font-semibold">
              {t("import.quickClip.title")}
            </h2>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {t("import.quickClip.desc")}
            </p>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.close")}
            disabled={clipMutation.isPending}
            onClick={onClose}
          >
            <X className="size-4" />
          </Button>
        </div>

        <div className="flex-1 space-y-4 overflow-y-auto px-5 py-4">
          <div
            role="tablist"
            className="grid grid-cols-2 rounded-lg border border-border bg-muted/40 p-1 text-xs"
          >
            <button
              type="button"
              role="tab"
              aria-selected={mode === "markdown"}
              data-testid="quick-clip-tab-markdown"
              disabled={clipMutation.isPending}
              onClick={() => {
                setMode("markdown");
                setErrorMsg(null);
              }}
              className={cn(
                "inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 font-medium transition-colors",
                mode === "markdown"
                  ? "ks-glass-pill text-foreground shadow-xs"
                  : "text-muted-foreground hover:text-foreground",
              )}
            >
              <ClipboardPaste className="size-3.5" />
              {t("import.quickClip.tabMarkdown")}
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={mode === "url"}
              data-testid="quick-clip-tab-url"
              disabled={clipMutation.isPending}
              onClick={() => {
                setMode("url");
                setErrorMsg(null);
              }}
              className={cn(
                "inline-flex items-center justify-center gap-1.5 rounded-md px-2.5 py-1.5 font-medium transition-colors",
                mode === "url"
                  ? "ks-glass-pill text-foreground shadow-xs"
                  : "text-muted-foreground hover:text-foreground",
              )}
            >
              <Globe className="size-3.5" />
              {t("import.quickClip.tabUrl")}
            </button>
          </div>

          <div className="space-y-1">
            <Label htmlFor={clipTitleInputId}>{t("import.quickClip.titleLabel")}</Label>
            <Input
              id={clipTitleInputId}
              data-testid="quick-clip-title-input"
              value={title}
              disabled={clipMutation.isPending}
              onChange={(e) => setTitle(e.target.value)}
              placeholder={t("import.quickClip.titlePlaceholder")}
            />
          </div>

          {mode === "markdown" ? (
            <div className="space-y-1.5">
              <div className="flex items-center justify-between gap-2">
                <Label htmlFor={markdownInputId}>
                  {t("import.quickClip.markdownLabel")}
                </Label>
                {typeof navigator !== "undefined" && Boolean(navigator.clipboard?.readText) && (
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    data-testid="quick-clip-paste-btn"
                    disabled={clipMutation.isPending}
                    onClick={() => void handlePasteClipboard()}
                    className="h-7 px-2 text-xs"
                  >
                    <ClipboardPaste className="size-3.5" />
                    {t("import.quickClip.pasteClipboardBtn")}
                  </Button>
                )}
              </div>
              <Textarea
                id={markdownInputId}
                rows={8}
                data-testid="quick-clip-markdown-input"
                value={markdown}
                disabled={clipMutation.isPending}
                onChange={(e) => setMarkdown(e.target.value)}
                placeholder={t("import.quickClip.markdownPlaceholder")}
                className="font-mono text-xs"
              />
            </div>
          ) : (
            <div className="space-y-2">
              <div className="space-y-1">
                <Label htmlFor={urlInputId}>{t("import.quickClip.urlLabel")}</Label>
                <Input
                  id={urlInputId}
                  type="url"
                  data-testid="quick-clip-url-input"
                  value={url}
                  disabled={clipMutation.isPending}
                  onChange={(e) => setUrl(e.target.value)}
                  placeholder={t("import.quickClip.urlPlaceholder")}
                />
              </div>
              <p className="text-xs text-muted-foreground">
                {t("import.quickClip.urlSecurityHint")}
              </p>
            </div>
          )}

          {errorMsg && (
            <div
              role="alert"
              data-testid="quick-clip-error"
              className="flex items-center gap-2 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
            >
              <AlertCircle className="size-4 shrink-0" />
              <span>{errorMsg}</span>
            </div>
          )}
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-border px-5 py-3">
          <Button
            type="button"
            variant="outline"
            disabled={clipMutation.isPending}
            onClick={onClose}
          >
            {t("common.close")}
          </Button>
          <Button
            type="button"
            data-testid="quick-clip-submit-btn"
            disabled={!canSubmit || clipMutation.isPending}
            onClick={() => clipMutation.mutate()}
          >
            {clipMutation.isPending ? (
              <Loader2 className="size-4 animate-spin" />
            ) : (
              <Scissors className="size-4" />
            )}
            {clipMutation.isPending
              ? t("import.quickClip.clipping")
              : mode === "markdown"
                ? t("import.quickClip.submitMarkdown")
                : t("import.quickClip.submitUrl")}
          </Button>
        </div>
      </div>
    </div>
  );
}
