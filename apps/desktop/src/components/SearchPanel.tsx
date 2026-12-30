import { DocExcerpt } from "@/components/DocExcerpt";
import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { Search } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type SearchHit } from "@/lib/ipc";
import { cn } from "@/lib/utils";

interface SearchPanelProps {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  limit?: number;
  disabledReason?: string | null;
  onSelectHit: (hit: SearchHit) => void;
}

export function SearchPanel({
  courseId = null,
  materialId = null,
  planId = null,
  limit = 15,
  disabledReason = null,
  onSelectHit,
}: SearchPanelProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();

  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<SearchHit[] | null>(null);
  const [sortBy, setSortBy] = useState<"page" | "relevance">("page");
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const requestSeqRef = useRef(0);

  function resetSearch() {
    requestSeqRef.current += 1;
    setHits(null);
    setError(null);
    setLoading(false);
  }

  useEffect(resetSearch, [courseId, materialId, planId, disabledReason]);

  const sortedHits = useMemo(() => {
    if (!hits) return null;
    return [...hits].sort((a, b) => {
      if (sortBy === "page") {
        return (
          a.pageStart - b.pageStart ||
          a.pageEnd - b.pageEnd ||
          a.materialTitle.localeCompare(b.materialTitle) ||
          b.score - a.score
        );
      }
      return b.score - a.score || a.pageStart - b.pageStart;
    });
  }, [hits, sortBy]);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = query.trim();
    if (!trimmed || disabledReason || loading) return;

    const reqSeq = ++requestSeqRef.current;
    setHits(null);
    setLoading(true);
    setError(null);
    try {
      const results = await api.ragSearch({
        query: trimmed,
        courseId,
        materialId,
        planId,
        limit,
      });
      if (reqSeq !== requestSeqRef.current) return;
      setHits(results);
    } catch (err) {
      if (reqSeq !== requestSeqRef.current) return;
      setError(errorText(err));
    } finally {
      if (reqSeq === requestSeqRef.current) {
        setLoading(false);
      }
    }
  };

  return (
    <div className="flex h-full flex-col gap-3" data-testid="search-panel">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2 text-sm font-semibold">
          <Search className="size-4 text-primary" />
          <span>{t("search.title")}</span>
        </div>
        <div
          className="inline-flex rounded-md border border-border bg-muted/40 p-0.5 text-[11px]"
          data-testid="search-sort-toggle"
        >
          <button
            type="button"
            aria-pressed={sortBy === "page"}
            onClick={() => setSortBy("page")}
            className={cn(
              "rounded px-2 py-0.5 transition-colors",
              sortBy === "page"
                ? "ks-glass-pill border font-medium text-foreground"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            {t("search.sortPage")}
          </button>
          <button
            type="button"
            aria-pressed={sortBy === "relevance"}
            onClick={() => setSortBy("relevance")}
            className={cn(
              "rounded px-2 py-0.5 transition-colors",
              sortBy === "relevance"
                ? "ks-glass-pill border font-medium text-foreground"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            {t("search.sortRelevance")}
          </button>
        </div>
      </div>

      <form onSubmit={handleSubmit} className="flex gap-2">
        <Input
          className="min-w-0 flex-1"
          value={query}
          onChange={(e) => {
            if (query.trim() !== e.target.value.trim()) resetSearch();
            setQuery(e.target.value);
          }}
          placeholder={t("search.placeholder")}
          aria-label={t("search.title")}
          disabled={Boolean(disabledReason)}
        />
        <Button type="submit" size="sm" disabled={Boolean(disabledReason) || loading || !query.trim()}>
          {loading ? t("search.searching") : t("search.submit")}
        </Button>
      </form>

      {disabledReason && (
        <div
          data-testid="search-not-ready"
          className="rounded-lg border border-amber-500/40 bg-amber-500/10 px-3 py-2 text-xs text-amber-900 dark:text-amber-200"
        >
          {disabledReason}
        </div>
      )}

      {error && (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive">
          {error}
        </div>
      )}

      <div className="flex-1 space-y-2 overflow-y-auto">
        {sortedHits === null && !error && !loading && (
          <p className="ks-hint text-[13px]">{t("search.idle")}</p>
        )}

        {sortedHits !== null && sortedHits.length === 0 && (
          <p className="ks-hint text-[13px]">{t("search.empty")}</p>
        )}

        {sortedHits?.map((hit) => {
          const pageLabel =
            hit.pageStart === hit.pageEnd
              ? t("search.pageBadge", { page: hit.pageStart })
              : t("search.pageRangeBadge", { start: hit.pageStart, end: hit.pageEnd });

          return (
            <button
              key={hit.chunkId}
              type="button"
              onClick={() => onSelectHit(hit)}
              className="ks-glass-surface w-full rounded-xl border p-3 text-left transition-all hover:border-primary/50 hover:bg-accent/45"
            >
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0">
                  {!materialId && (
                    <div className="truncate text-xs font-medium text-primary">{hit.materialTitle}</div>
                  )}
                  <div className="text-xs font-semibold leading-relaxed [overflow-wrap:anywhere]"><DocExcerpt text={hit.sectionTitle} /></div>
                </div>
                <Badge className="shrink-0 bg-muted text-[11px]">{pageLabel}</Badge>
              </div>
              <p className="mt-1.5 line-clamp-3 text-xs leading-5 text-muted-foreground">
                <DocExcerpt text={hit.snippet} />
              </p>
            </button>
          );
        })}
      </div>
    </div>
  );
}
