import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { CheckCircle2, ShieldAlert, ShieldCheck } from "lucide-react";
import { useTranslation } from "react-i18next";
import { useInRouterContext, useSearchParams } from "react-router";
import { Badge } from "@/components/ui/card";
import {
  buildResearchProjectSearchParams,
  type ResearchProjectDeepLinkTarget,
} from "@/lib/researchCacheSync";
import { hasOpenModalOverlay } from "@/lib/researchShortcuts";
import type { EpistemicValidationReport } from "@/lib/researchWorkbenchIpc";
import { cn } from "@/lib/utils";

// ============================================================================
// Shared JSON & Flexible List Parsers / Formatters
// ============================================================================

export function asDisplayRecord(raw: unknown, fallbackRaw?: unknown): Record<string, unknown> {
  const candidate = raw !== undefined ? raw : fallbackRaw;
  if (!candidate) return {};
  if (typeof candidate === "string") {
    const trimmed = candidate.trim();
    if (!trimmed) return {};
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      return parsed && typeof parsed === "object" && !Array.isArray(parsed)
        ? (parsed as Record<string, unknown>)
        : {};
    } catch {
      return {};
    }
  }
  if (typeof candidate === "object" && !Array.isArray(candidate)) {
    return candidate as Record<string, unknown>;
  }
  return {};
}

export function asDisplayStringList(raw: unknown, fallbackRaw?: unknown): string[] {
  const candidate = raw !== undefined ? raw : fallbackRaw;
  if (!candidate) return [];
  let arr: unknown[] | null = null;
  if (Array.isArray(candidate)) {
    arr = candidate;
  } else if (typeof candidate === "string") {
    const trimmed = candidate.trim();
    if (!trimmed) return [];
    if (trimmed.startsWith("[")) {
      try {
        const parsed = JSON.parse(trimmed) as unknown;
        if (Array.isArray(parsed)) arr = parsed;
      } catch {
        arr = trimmed.split("\n");
      }
    } else {
      arr = trimmed.split("\n");
    }
  }
  if (!arr) return [];
  return arr
    .map((item) => (typeof item === "string" ? item.trim() : JSON.stringify(item)))
    .filter(Boolean);
}

export function formatJsonObjectInput(val: unknown, fallbackVal?: unknown): string {
  const obj = asDisplayRecord(val, fallbackVal);
  if (Object.keys(obj).length === 0) return "";
  return JSON.stringify(obj, null, 2);
}

export function tryParseJsonObject(raw: string): Record<string, unknown> | null {
  const trimmed = raw.trim();
  if (!trimmed) return {};
  try {
    const parsed = JSON.parse(trimmed) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
      return null;
    }
    return parsed as Record<string, unknown>;
  } catch {
    return null;
  }
}

export function parseJsonObjectOrThrow(raw: string, errorMessage: string): Record<string, unknown> {
  const parsed = tryParseJsonObject(raw);
  if (parsed === null) {
    throw new Error(errorMessage);
  }
  return parsed;
}

export function parseFlexibleStringList(raw: string): string[] {
  const trimmed = raw.trim();
  if (!trimmed) return [];
  if (trimmed.startsWith("[")) {
    try {
      const parsed = JSON.parse(trimmed) as unknown;
      if (Array.isArray(parsed)) {
        return parsed
          .map((x) => (typeof x === "string" ? x.trim() : JSON.stringify(x)))
          .filter(Boolean);
      }
    } catch {
      // Fallback to newline split
    }
  }
  return trimmed
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
}

export function extractReferencedFactCodes(...sources: ReadonlyArray<unknown>): string[] {
  const seen = new Set<string>();
  const ordered: string[] = [];
  const addFromText = (text: string) => {
    const pattern = /\{\{fact:(N\d+)\}\}|\bfact:(N\d+)\b|\b(N\d{3,})\b/gi;
    for (const match of text.matchAll(pattern)) {
      const rawCode = match[1] ?? match[2] ?? match[3];
      if (!rawCode) continue;
      const upper = rawCode.toUpperCase();
      if (!seen.has(upper)) {
        seen.add(upper);
        ordered.push(upper);
      }
    }
  };

  const walk = (item: unknown) => {
    if (!item) return;
    if (typeof item === "string") {
      addFromText(item);
      return;
    }
    if (Array.isArray(item)) {
      for (const child of item) walk(child);
      return;
    }
    if (typeof item === "object") {
      for (const val of Object.values(item as Record<string, unknown>)) {
        walk(val);
      }
    }
  };

  for (const src of sources) {
    walk(src);
  }
  return ordered;
}

// ============================================================================
// One-Shot Ref-Guarded Auto-Run Hook (Preserves P0-7 Tab Remount Invariant)
// ============================================================================

export function useConsumeAutoRunToken(
  token: number | undefined,
  onConsume: (() => void) | undefined,
  canRun: boolean,
  trigger: () => void,
): void {
  const lastHandledTokenRef = useRef(0);
  const onConsumeRef = useRef(onConsume);
  const triggerRef = useRef(trigger);
  onConsumeRef.current = onConsume;
  triggerRef.current = trigger;

  useEffect(() => {
    const current = token ?? 0;
    if (current === 0) {
      lastHandledTokenRef.current = 0;
      return;
    }
    if (current !== lastHandledTokenRef.current && canRun) {
      lastHandledTokenRef.current = current;
      onConsumeRef.current?.();
      triggerRef.current();
    }
  }, [canRun, token]);
}

// ============================================================================
// Dialog / Modal Overlay Check Helper
// ============================================================================

export function hasAnyOpenDialogOverlay(root?: ParentNode | null): boolean {
  if (hasOpenModalOverlay(root)) {
    return true;
  }
  const scope = root ?? (typeof document !== "undefined" ? document : null);
  if (!scope) {
    return false;
  }
  return scope.querySelector("[role='dialog'], [role='alertdialog'], [aria-modal='true']") !== null;
}

// ============================================================================
// Router-Safe Cross-Stage Deep-Link Scope & Hook
// ============================================================================

export interface WorkbenchDeepLinkHandle {
  searchParams: URLSearchParams;
  inRouter: boolean;
  navigateToProjectTarget: (
    target: ResearchProjectDeepLinkTarget,
    opts?: { replace?: boolean },
  ) => void;
  clearFocusParams: (keys: ReadonlyArray<string>) => void;
}

const WorkbenchDeepLinkContext = createContext<WorkbenchDeepLinkHandle | null>(null);

function RouterDeepLinkScope({ children }: { children: ReactNode }) {
  const [searchParams, setSearchParams] = useSearchParams();

  const navigateToProjectTarget = useCallback(
    (target: ResearchProjectDeepLinkTarget, opts?: { replace?: boolean }) => {
      setSearchParams((prev) => buildResearchProjectSearchParams(prev, target), {
        replace: opts?.replace ?? false,
      });
    },
    [setSearchParams],
  );

  const clearFocusParams = useCallback(
    (keys: ReadonlyArray<string>) => {
      setSearchParams(
        (prev) => {
          const next = new URLSearchParams(prev);
          for (const k of keys) {
            next.delete(k);
          }
          return next;
        },
        { replace: true },
      );
    },
    [setSearchParams],
  );

  const value = useMemo<WorkbenchDeepLinkHandle>(
    () => ({
      searchParams,
      inRouter: true,
      navigateToProjectTarget,
      clearFocusParams,
    }),
    [clearFocusParams, navigateToProjectTarget, searchParams],
  );

  return (
    <WorkbenchDeepLinkContext.Provider value={value}>
      {children}
    </WorkbenchDeepLinkContext.Provider>
  );
}

function FallbackDeepLinkScope({ children }: { children: ReactNode }) {
  const [searchString, setSearchString] = useState<string>(() =>
    typeof window !== "undefined" ? window.location.search : "",
  );

  const searchParams = useMemo(() => new URLSearchParams(searchString), [searchString]);

  const navigateToProjectTarget = useCallback((target: ResearchProjectDeepLinkTarget) => {
    setSearchString((prev) => {
      const next = buildResearchProjectSearchParams(prev, target).toString();
      return next ? `?${next}` : "";
    });
  }, []);

  const clearFocusParams = useCallback((keys: ReadonlyArray<string>) => {
    setSearchString((prev) => {
      const next = new URLSearchParams(prev);
      for (const k of keys) {
        next.delete(k);
      }
      const str = next.toString();
      return str ? `?${str}` : "";
    });
  }, []);

  const value = useMemo<WorkbenchDeepLinkHandle>(
    () => ({
      searchParams,
      inRouter: false,
      navigateToProjectTarget,
      clearFocusParams,
    }),
    [clearFocusParams, navigateToProjectTarget, searchParams],
  );

  return (
    <WorkbenchDeepLinkContext.Provider value={value}>
      {children}
    </WorkbenchDeepLinkContext.Provider>
  );
}

export function WorkbenchDeepLinkScope({ children }: { children: ReactNode }) {
  const existing = useContext(WorkbenchDeepLinkContext);
  const inRouter = useInRouterContext();
  if (existing) {
    return <>{children}</>;
  }
  return inRouter ? (
    <RouterDeepLinkScope>{children}</RouterDeepLinkScope>
  ) : (
    <FallbackDeepLinkScope>{children}</FallbackDeepLinkScope>
  );
}

export function useWorkbenchDeepLink(): WorkbenchDeepLinkHandle {
  const ctx = useContext(WorkbenchDeepLinkContext);
  const [fallbackSearch, setFallbackSearch] = useState<string>(() =>
    typeof window !== "undefined" ? window.location.search : "",
  );

  const fallbackHandle = useMemo<WorkbenchDeepLinkHandle>(
    () => ({
      searchParams: new URLSearchParams(fallbackSearch),
      inRouter: false,
      navigateToProjectTarget: (target) => {
        setFallbackSearch((prev) => {
          const next = buildResearchProjectSearchParams(prev, target).toString();
          return next ? `?${next}` : "";
        });
      },
      clearFocusParams: (keys) => {
        setFallbackSearch((prev) => {
          const next = new URLSearchParams(prev);
          for (const k of keys) {
            next.delete(k);
          }
          const str = next.toString();
          return str ? `?${str}` : "";
        });
      },
    }),
    [fallbackSearch],
  );

  return ctx ?? fallbackHandle;
}

// ============================================================================
// Shared Workbench UI Primitives (Notice/Error Banners, Epistemic & Kbd Badges)
// ============================================================================

export interface WorkbenchNoticeBannerProps {
  error?: string | null;
  notice?: string | null;
  errorTestId?: string;
  noticeTestId?: string;
  showNoticeIcon?: boolean;
  rounded?: "lg" | "xl";
}

export function WorkbenchNoticeBanner({
  error,
  notice,
  errorTestId,
  noticeTestId,
  showNoticeIcon = false,
  rounded = "lg",
}: WorkbenchNoticeBannerProps) {
  const radiusClass = rounded === "xl" ? "rounded-xl" : "rounded-lg";
  return (
    <>
      {error && (
        <div
          role="alert"
          data-testid={errorTestId}
          className={cn(
            "border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive",
            radiusClass,
          )}
        >
          {error}
        </div>
      )}
      {notice && (
        <div
          role="status"
          data-testid={noticeTestId}
          className={cn(
            "border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-700 dark:text-emerald-300",
            showNoticeIcon && "flex items-center gap-2",
            radiusClass,
          )}
        >
          {showNoticeIcon && <CheckCircle2 className="size-3.5 shrink-0" />}
          <span>{notice}</span>
        </div>
      )}
    </>
  );
}

export interface WorkbenchEpistemicBadgeProps {
  report: EpistemicValidationReport | null | undefined;
  testId?: string;
}

export function WorkbenchEpistemicBadge({ report, testId }: WorkbenchEpistemicBadgeProps) {
  const { t } = useTranslation();
  if (!report) return null;
  return (
    <Badge
      data-testid={testId}
      className={
        report.passed
          ? "border-emerald-500/40 bg-emerald-500/12 text-emerald-700 dark:text-emerald-300"
          : "border-rose-500/40 bg-rose-500/12 text-rose-700 dark:text-rose-300"
      }
    >
      {report.passed ? (
        <ShieldCheck className="mr-1 size-3" />
      ) : (
        <ShieldAlert className="mr-1 size-3" />
      )}
      {report.passed
        ? t("epistemic.passedBadge")
        : t("epistemic.blockedBadge", { errors: report.errorCount })}
    </Badge>
  );
}

export interface WorkbenchShortcutKbdProps {
  label: string;
  testId?: string;
  className?: string;
}

export function WorkbenchShortcutKbd({ label, testId, className }: WorkbenchShortcutKbdProps) {
  return (
    <kbd
      data-testid={testId}
      className={cn(
        "inline-flex items-center rounded border border-border/70 bg-muted/70 px-1.5 py-0.5 font-mono text-[10px] font-medium leading-none text-muted-foreground",
        className,
      )}
    >
      {label}
    </kbd>
  );
}
