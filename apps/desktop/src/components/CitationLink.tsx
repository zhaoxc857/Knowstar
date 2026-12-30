import { DocExcerpt } from "@/components/DocExcerpt";
import { useId, useState, type KeyboardEvent, type ReactNode } from "react";
import { useInRouterContext, useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import type { ResolvedChunk } from "@/lib/ipc";
import { cn } from "@/lib/utils";

export interface CitationLinkProps {
  chunkId: string;
  label?: string;
  resolved?: ResolvedChunk | null;
  isLoading?: boolean;
  onNavigate?: (resolved: ResolvedChunk) => void;
}

function RouterNavigateAdapter({
  children,
}: {
  children: (navigate: (to: string) => void) => ReactNode;
}) {
  const navigate = useNavigate();
  return <>{children((to) => navigate(to))}</>;
}

export function buildCitationReaderUrl(resolved: ResolvedChunk): string {
  const page = Math.max(1, resolved.pageStart);
  return `/reader/${resolved.materialId}?page=${page}&chunkId=${encodeURIComponent(resolved.chunkId)}`;
}

export function CitationLink({
  chunkId,
  label,
  resolved = null,
  isLoading = false,
  onNavigate,
}: CitationLinkProps) {
  const { t } = useTranslation();
  const inRouter = useInRouterContext();
  const tooltipId = useId();
  const [open, setOpen] = useState(false);

  const isMissing = !isLoading && !resolved;
  const displayLabel =
    label?.trim() ||
    (resolved ? t("doc.citation.page", { page: Math.max(1, resolved.pageStart) }) : "?");

  const handleKeyDown = (e: KeyboardEvent<HTMLSpanElement>) => {
    if (e.key === "Escape") {
      setOpen(false);
    }
  };

  const renderInner = (routerNavigate?: (to: string) => void) => {
    const canNavigate = Boolean(resolved && (onNavigate || routerNavigate));

    const handleClick = () => {
      if (!resolved) return;
      if (onNavigate) {
        onNavigate(resolved);
        return;
      }
      if (routerNavigate) {
        routerNavigate(buildCitationReaderUrl(resolved));
      }
    };

    const pageText = resolved
      ? resolved.pageEnd > resolved.pageStart
        ? t("doc.citation.pageRange", {
            start: resolved.pageStart,
            end: resolved.pageEnd,
          })
        : t("doc.citation.page", { page: resolved.pageStart })
      : "";

    return (
      <span
        className="relative inline-flex items-baseline align-baseline"
        onMouseEnter={() => setOpen(true)}
        onMouseLeave={() => setOpen(false)}
        onFocus={() => setOpen(true)}
        onBlur={(e) => {
          if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
            setOpen(false);
          }
        }}
        onKeyDown={handleKeyDown}
      >
        <button
          type="button"
          data-testid="citation-link-trigger"
          data-chunk-id={chunkId}
          data-citation-missing={isMissing ? "true" : undefined}
          aria-disabled={isMissing ? "true" : undefined}
          aria-describedby={open ? tooltipId : undefined}
          onClick={handleClick}
          className={cn(
            "mx-0.5 inline-flex items-center rounded px-1.5 py-0.5 text-[0.78em] font-medium leading-none transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
            isMissing
              ? "cursor-not-allowed border border-dashed border-border bg-muted text-muted-foreground"
              : canNavigate
                ? "cursor-pointer bg-primary/12 text-primary hover:bg-primary/20"
                : "bg-primary/10 text-primary",
          )}
        >
          [{displayLabel}]
        </button>

        {open && (
          <span
            id={tooltipId}
            role="tooltip"
            data-testid="citation-link-tooltip"
            className="ks-glass-dense absolute bottom-full left-0 z-50 mb-1.5 block w-72 rounded-xl border p-3 text-left text-xs text-card-foreground"
          >
            {isLoading && !resolved ? (
              <span className="block text-muted-foreground">
                {t("doc.citation.loading")}
              </span>
            ) : resolved ? (
              <span className="block space-y-1.5">
                <span className="block font-semibold text-foreground">
                  {resolved.materialTitle} · <DocExcerpt text={resolved.sectionTitle} /> · {pageText}
                </span>
                {resolved.snippet && (
                  <span className="line-clamp-3 block text-muted-foreground leading-relaxed">
                    <DocExcerpt text={resolved.snippet} />
                  </span>
                )}
                <span className="block text-[11px] font-medium text-primary">
                  {t("doc.citation.jumpToSource")}
                </span>
              </span>
            ) : (
              <span className="block text-muted-foreground">
                {t("doc.citation.missing")}
              </span>
            )}
          </span>
        )}
      </span>
    );
  };

  if (inRouter && !onNavigate) {
    return (
      <RouterNavigateAdapter>
        {(navigate) => renderInner(navigate)}
      </RouterNavigateAdapter>
    );
  }

  return renderInner(undefined);
}
