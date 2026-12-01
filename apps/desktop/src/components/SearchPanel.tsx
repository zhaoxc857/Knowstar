import { useState, type FormEvent } from "react";
import { Search } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type SearchHit } from "@/lib/ipc";

interface SearchPanelProps {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  limit?: number;
  onSelectHit: (hit: SearchHit) => void;
}

export function SearchPanel({
  courseId = null,
  materialId = null,
  planId = null,
  limit = 15,
  onSelectHit,
}: SearchPanelProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();

  const [query, setQuery] = useState("");
  const [hits, setHits] = useState<SearchHit[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    const trimmed = query.trim();
    if (!trimmed) return;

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
      setHits(results);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="flex h-full flex-col gap-3" data-testid="search-panel">
      <div className="flex items-center gap-2 text-sm font-semibold">
        <Search className="size-4 text-primary" />
        <span>{t("search.title")}</span>
      </div>

      <form onSubmit={handleSubmit} className="flex gap-2">
        <Input
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder={t("search.placeholder")}
          aria-label={t("search.title")}
        />
        <Button type="submit" size="sm" disabled={loading || !query.trim()}>
          {loading ? t("search.searching") : t("search.submit")}
        </Button>
      </form>

      {error && (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive">
          {error}
        </div>
      )}

      <div className="flex-1 space-y-2 overflow-y-auto">
        {hits === null && !error && (
          <p className="text-xs leading-5 text-muted-foreground">{t("search.idle")}</p>
        )}

        {hits !== null && hits.length === 0 && (
          <p className="text-xs text-muted-foreground">{t("search.empty")}</p>
        )}

        {hits?.map((hit) => {
          const pageLabel =
            hit.pageStart === hit.pageEnd
              ? t("search.pageBadge", { page: hit.pageStart })
              : t("search.pageRangeBadge", { start: hit.pageStart, end: hit.pageEnd });

          return (
            <button
              key={hit.chunkId}
              type="button"
              onClick={() => onSelectHit(hit)}
              className="w-full rounded-lg border border-border bg-card p-3 text-left transition-colors hover:border-primary/50 hover:bg-accent/40"
            >
              <div className="flex items-start justify-between gap-2">
                <div className="min-w-0">
                  {!materialId && (
                    <div className="truncate text-xs font-medium text-primary">{hit.materialTitle}</div>
                  )}
                  <div className="truncate text-xs font-semibold">{hit.sectionTitle}</div>
                </div>
                <Badge className="shrink-0 bg-muted text-[11px]">{pageLabel}</Badge>
              </div>
              <p className="mt-1.5 line-clamp-3 text-xs leading-5 text-muted-foreground">
                {hit.snippet}
              </p>
            </button>
          );
        })}
      </div>
    </div>
  );
}
