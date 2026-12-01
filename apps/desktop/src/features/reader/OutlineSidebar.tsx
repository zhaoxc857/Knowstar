import { useTranslation } from "react-i18next";
import type { SectionNode } from "@/lib/ipc";
import { cn } from "@/lib/utils";

interface OutlineSidebarProps {
  sections: SectionNode[];
  currentPage: number;
  activeSectionId?: string | null;
  onSelectSection: (section: SectionNode) => void;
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
}: OutlineSidebarProps) {
  const { t } = useTranslation();
  const resolvedActiveId =
    (activeSectionId && sections.some((s) => s.id === activeSectionId)
      ? activeSectionId
      : findDeepestSection(sections, currentPage)?.id) ?? null;

  return (
    <aside
      data-testid="outline-sidebar"
      className="flex h-full flex-col overflow-hidden border-r border-border bg-card/50"
    >
      <div className="border-b border-border px-3 py-2.5 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
        {t("reader.outline")}
      </div>

      <div className="flex-1 space-y-0.5 overflow-y-auto p-2">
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
                    : "text-muted-foreground hover:bg-accent/50 hover:text-foreground",
                )}
              >
                <span className="truncate">{section.title}</span>
                <span className="shrink-0 text-[11px] opacity-70">
                  {section.pageStart === section.pageEnd || section.pageEnd <= 0
                    ? `p.${section.pageStart}`
                    : `p.${section.pageStart}-${section.pageEnd}`}
                </span>
              </button>
            );
          })
        )}
      </div>
    </aside>
  );
}
