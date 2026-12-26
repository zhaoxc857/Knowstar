import type { LucideIcon } from "lucide-react";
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

export function PageHeader({
  title,
  description,
  meta,
  actions,
}: {
  title: string;
  description?: string;
  meta?: ReactNode;
  actions?: ReactNode;
}) {
  return (
    <header className="mb-5 flex flex-wrap items-center justify-between gap-4 py-1">
      <div className="min-w-0">
        <div className="flex min-w-0 flex-wrap items-center gap-x-5 gap-y-1">
          <h1 className="text-2xl font-semibold tracking-tight text-foreground">{title}</h1>
          {meta}
        </div>
        {description && <p className="ks-hint mt-1 max-w-prose">{description}</p>}
      </div>
      {actions}
    </header>
  );
}
