import { ArrowLeft, type LucideIcon } from "lucide-react";
import { Link } from "react-router";
import { Button, buttonVariants } from "@/components/ui/button";
import { useTranslation } from "react-i18next";
import { useSyncExternalStore, type ReactNode } from "react";

export type WidgetStyleMode = "bento" | "classic";

const UI_STYLE_STORAGE_KEY = "knowstar.uiStyle.v1";
const UI_STYLE_CHANGE_EVENT = "knowstar:ui-style-change";

function readWidgetStyleSnapshot(): WidgetStyleMode {
  if (typeof window === "undefined") {
    return "bento";
  }
  try {
    const raw = window.localStorage.getItem(UI_STYLE_STORAGE_KEY);
    if (!raw) return "bento";
    const parsed = JSON.parse(raw) as { widgetStyle?: unknown } | null;
    return parsed?.widgetStyle === "classic" ? "classic" : "bento";
  } catch {
    return "bento";
  }
}

function subscribeWidgetStyle(onStoreChange: () => void): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  const handleStorage = (event: StorageEvent) => {
    if (event.key === null || event.key === UI_STYLE_STORAGE_KEY) {
      onStoreChange();
    }
  };
  window.addEventListener(UI_STYLE_CHANGE_EVENT, onStoreChange);
  window.addEventListener("storage", handleStorage);
  return () => {
    window.removeEventListener(UI_STYLE_CHANGE_EVENT, onStoreChange);
    window.removeEventListener("storage", handleStorage);
  };
}

function getServerWidgetStyleSnapshot(): WidgetStyleMode {
  return "bento";
}

export function useWidgetStyleMode(): WidgetStyleMode {
  return useSyncExternalStore(
    subscribeWidgetStyle,
    readWidgetStyleSnapshot,
    getServerWidgetStyleSnapshot,
  );
}

export function EmptyState({
  icon: Icon,
  title,
  description,
  action,
  extra,
}: {
  icon: LucideIcon;
  title: string;
  description: string;
  action?: ReactNode;
  extra?: ReactNode;
}) {
  return (
    <div className="mx-auto flex w-full max-w-xl flex-col items-center justify-center gap-4 px-6 py-10 text-center">
      <Icon aria-hidden="true" className="size-7 text-primary" strokeWidth={1.6} />
      <div className="min-w-0 max-w-md space-y-1.5">
        <h3 className="ks-prompt-title">{title}</h3>
        {description && <p className="ks-hint text-balance">{description}</p>}
      </div>
      {action}
      {extra}
    </div>
  );
}

export function PageBackLink({ to, label }: { to: string; label: string }) {
  return (
    <Link to={to} aria-label={label} title={label}
      className={buttonVariants({ variant: "outline", size: "icon", className: "size-8 shrink-0" })}>
      <ArrowLeft aria-hidden />
    </Link>
  );
}

export function PageBackButton({ onClick, label }: { onClick: () => void; label: string }) {
  return (
    <Button type="button" variant="outline" size="icon" className="size-8 shrink-0"
      title={label} aria-label={label} onClick={onClick}>
      <ArrowLeft aria-hidden />
    </Button>
  );
}

export function PageUnavailable({
  back,
  missingTitle,
  error,
  onRetry,
  retrying,
}: {
  back: ReactNode;
  missingTitle: string;
  error?: string;
  onRetry: () => void;
  retrying: boolean;
}) {
  const { t } = useTranslation();
  return (
    <div className="min-w-0 space-y-4">
      <PageHeader
        leading={back}
        title={error ? t("common.loadFailed") : missingTitle}
        description={!error ? t("common.unavailableHint") : undefined}
        actions={error && (
          <Button type="button" size="sm" variant="outline" onClick={onRetry} disabled={retrying}>
            {t("common.retry")}
          </Button>
        )}
      />
      {error && (
        <div role="alert" className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive [overflow-wrap:anywhere]">
          {error}
        </div>
      )}
    </div>
  );
}

export function PageHeader({
  leading,
  title,
  description,
  meta,
  actions,
}: {
  title: string;
  description?: string;
  leading?: ReactNode;
  meta?: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <header className="flex min-w-0 flex-wrap items-center justify-between gap-x-3 gap-y-2 py-1">
      <div className="flex min-w-0 max-w-full items-center gap-3">
        {leading}
        <div className="min-w-0">
          <div className="flex min-w-0 flex-wrap items-center gap-x-5 gap-y-1">
            <h1 title={title} className="line-clamp-2 text-2xl font-semibold tracking-tight text-foreground [overflow-wrap:anywhere]">{title}</h1>
            {meta}
          </div>
          {description && <p className="ks-hint mt-1 line-clamp-2 max-w-prose" title={description}>{description}</p>}
        </div>
      </div>
      {actions}
    </header>
  );
}
