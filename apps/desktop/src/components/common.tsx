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
    <div className="ks-glass-surface mx-auto flex w-full max-w-xl flex-col items-center justify-center gap-4 rounded-2xl border px-6 py-8 text-center">
      <div className="flex size-11 items-center justify-center rounded-2xl border border-primary/15 bg-primary/8 text-primary">
        <Icon aria-hidden="true" className="size-5" />
      </div>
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
  actions,
}: {
  title: string;
  description?: string;
  actions?: ReactNode;
}) {
  return (
    <div className="ks-glass-header-plinth ks-glass-chrome mb-5 flex flex-wrap items-center justify-between gap-4 rounded-2xl border px-5 py-4">
      <div className="min-w-0">
        <h1 className="text-2xl font-semibold tracking-tight text-foreground">{title}</h1>
        {description && <p className="ks-hint mt-1 max-w-prose">{description}</p>}
      </div>
      {actions}
    </div>
  );
}
