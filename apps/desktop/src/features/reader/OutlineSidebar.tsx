import { Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import type { SectionNode } from "@/lib/ipc";
import { cn } from "@/lib/utils";

interface OutlineSidebarProps {
  sections: SectionNode[];
  currentPage: number;
  activeSectionId?: string | null;
  onSelectSection: (section: SectionNode) => void;
  onGenerateOutline?: () => void;
  generatingOutline?: boolean;
  canGenerateOutline?: boolean;
  outlineError?: string | null;
}

export function findDeepestSection(
  sections: SectionNode[],
  currentPage: number,
): SectionNode | null {
  const matching = sections.filter((s) => {
    const effectiveEnd = Math.max(s.pageStart, s.pageEnd);
    return currentPage >= s.pageStart && currentPage <= effectiveEnd;
  });
  if (matching.length === 0) return null;
  return matching.reduce((best, candidate) => {
    if (candidate.level !== best.level) {
      return candidate.level > best.level ? candidate : best;
    }
    const bestSpan = Math.max(best.pageStart, best.pageEnd) - best.pageStart;
    const candSpan = Math.max(candidate.pageStart, candidate.pageEnd) - candidate.pageStart;
    if (candSpan !== bestSpan) {
      return candSpan < bestSpan ? candidate : best;
    }
    return candidate.ord < best.ord ? candidate : best;
  });
}

export function OutlineSidebar({
  sections,
  currentPage,
  activeSectionId,
  onSelectSection,
  onGenerateOutline,
  generatingOutline = false,
  canGenerateOutline = false,
  outlineError = null,
}: OutlineSidebarProps) {
  const { t } = useTranslation();
  const resolvedActiveId =
    (activeSectionId && sections.some((s) => s.id === activeSectionId)
      ? activeSectionId
      : findDeepestSection(sections, currentPage)?.id) ?? null;

  return (
    <aside
      data-testid="outline-sidebar"
      className="ks-glass-surface flex h-full flex-col overflow-hidden border-r"
    >
      <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2">
        <span className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
          {t("reader.outline")}
        </span>
        {onGenerateOutline && canGenerateOutline && (
          <button
            type="button"
            data-testid="ai-outline-button"
            disabled={generatingOutline}
            onClick={onGenerateOutline}
            title={t("reader.aiOutlineTitle")}
            className="ks-glass-surface inline-flex items-center gap-1 rounded-lg border px-2 py-1 text-[11px] font-medium text-foreground transition-colors hover:border-primary/50 hover:bg-accent/60 disabled:opacity-50"
          >
            <Sparkles className={cn("size-3 text-primary", generatingOutline && "animate-pulse")} />
            <span>{generatingOutline ? t("reader.aiOutlineGenerating") : t("reader.aiOutline")}</span>
          </button>
        )}
      </div>

      {outlineError && (
        <div
          role="alert"
          className="mx-2 mt-2 rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-1.5 text-[11px] text-destructive"
        >
          {outlineError}
        </div>
      )}

      <div className="ks-scroll-stable flex-1 space-y-0.5 overflow-y-auto p-2">
        {sections.length === 0 ? (
          <p className="px-2 py-4 text-xs text-muted-foreground">{t("reader.noOutline")}</p>
        ) : (
          sections.map((section) => {
            const isActive = section.id === resolvedActiveId;

            const indent = Math.max(0, section.level - 1) * 12 + 8;

            return (
              <button
                key={section.id}
                type="button"
                onClick={() => onSelectSection(section)}
                style={{ paddingLeft: `${indent}px` }}
                className={cn(
                  "flex w-full items-center justify-between gap-2 rounded-md py-1.5 pr-2 text-left text-xs transition-colors",
                  isActive
                    ? "bg-accent font-medium text-accent-foreground"
                    : section.level === 1
                      ? "font-medium text-foreground/90 hover:bg-accent/50 hover:text-foreground"
                      : "text-muted-foreground hover:bg-accent/50 hover:text-foreground",
                )}
              >
                <span className="truncate">{section.title}</span>
                <span className="shrink-0 text-[11px] opacity-70">
                  {section.pageStart === section.pageEnd || section.pageEnd <= 0
                    ? t("doc.citation.page", { page: section.pageStart })
                    : t("doc.citation.pageRange", {
                        start: section.pageStart,
                        end: section.pageEnd,
                      })}
                </span>
              </button>
            );
          })
        )}
      </div>
    </aside>
  );
}
