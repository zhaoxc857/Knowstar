import { useTranslation } from "react-i18next";
import { CitationLink } from "@/components/CitationLink";
import type { ResolvedChunk } from "@/lib/ipc";

export interface CitationListProps {
  citations: ResolvedChunk[];
  onNavigate?: (resolved: ResolvedChunk) => void;
}

export function CitationList({ citations, onNavigate }: CitationListProps) {
  const { t } = useTranslation();

  if (citations.length === 0) return null;

  return (
    <div
      data-testid="tutor-citation-list"
      className="mt-2.5 flex flex-wrap items-center gap-1.5 border-t border-border/60 pt-2 text-xs text-muted-foreground"
    >
      <span className="font-medium text-foreground/80">
        {t("tutor.citationsTitle", { count: citations.length })}
      </span>
      {citations.map((c) => {
        const pageLabel = t("doc.citation.page", { page: Math.max(1, c.pageStart) });
        const label = `${c.materialTitle} · ${pageLabel}`;
        return (
          <CitationLink
            key={c.chunkId}
            chunkId={c.chunkId}
            label={label}
            resolved={c}
            onNavigate={onNavigate}
          />
        );
      })}
    </div>
  );
}
