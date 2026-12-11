import React, { useEffect, useMemo, useState } from "react";
import { getTemplateUi, resolveTemplateLang } from "../../shared/i18n";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { TemplateShell } from "../../shared/TemplateShell";
import {
  COMPARISON_TABLE_SAMPLE,
  type ComparisonDimension,
  type ComparisonItem,
  type ComparisonTableData,
} from "./sampleData";

function normalizeComparisonData(raw: ComparisonTableData): ComparisonTableData {
  if (
    !raw ||
    !Array.isArray(raw.items) ||
    raw.items.length < 2 ||
    !Array.isArray(raw.dimensions) ||
    raw.dimensions.length === 0
  ) {
    return COMPARISON_TABLE_SAMPLE;
  }
  const items: ComparisonItem[] = raw.items.map((it) => ({
    id: String(it.id),
    name: typeof it.name === "string" ? it.name : String(it.id),
    subtitle: typeof it.subtitle === "string" && it.subtitle.trim() ? it.subtitle : undefined,
    badge: typeof it.badge === "string" && it.badge.trim() ? it.badge : undefined,
  }));
  const dimensions: ComparisonDimension[] = raw.dimensions.map((d) => ({
    id: typeof d.id === "string" && d.id.trim() ? d.id : undefined,
    name: typeof d.name === "string" ? d.name : "",
    category: typeof d.category === "string" && d.category.trim() ? d.category : undefined,
    note: typeof d.note === "string" && d.note.trim() ? d.note : undefined,
    values: d.values && typeof d.values === "object" ? d.values : {},
  }));
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : "",
    subtitle: typeof raw.subtitle === "string" && raw.subtitle.trim() ? raw.subtitle : undefined,
    lang: typeof raw.lang === "string" && raw.lang.trim() ? raw.lang : undefined,
    items,
    dimensions,
  };
}

function hasDimensionDiff(dim: ComparisonDimension, visibleItemIds: string[]): boolean {
  if (visibleItemIds.length < 2) return false;
  const vals = visibleItemIds.map((id) => (dim.values[id] ?? "").trim());
  return new Set(vals).size > 1;
}

export interface ComparisonTableAppProps {
  initialData?: ComparisonTableData;
}

export const ComparisonTableApp: React.FC<ComparisonTableAppProps> = ({ initialData }) => {
  const data = useMemo(
    () =>
      normalizeComparisonData(
        initialData ??
          readKsData<ComparisonTableData>(
            COMPARISON_TABLE_SAMPLE,
            (r) =>
              Array.isArray(r.items) &&
              r.items.length >= 2 &&
              Array.isArray(r.dimensions) &&
              r.dimensions.length > 0,
          ),
      ),
    [initialData],
  );

  const lang = useMemo(
    () =>
      resolveTemplateLang(data, [
        data.title,
        data.subtitle,
        ...data.items.map((it) => it.name),
        ...data.dimensions.slice(0, 6).flatMap((d) => [d.name, d.category, ...Object.values(d.values)]),
      ]),
    [data],
  );
  const ui = getTemplateUi(lang).comparisonTable;
  const displayTitle = data.title || ui.defaultTitle;

  const [search, setSearch] = useState("");
  const [category, setCategory] = useState("all");
  const [diffOnly, setDiffOnly] = useState(false);
  const [highlightDiff, setHighlightDiff] = useState(true);
  const [hiddenIds, setHiddenIds] = useState<Record<string, boolean>>({});

  useEffect(() => {
    setSearch("");
    setCategory("all");
    setDiffOnly(false);
    setHiddenIds({});
  }, [data]);

  const categories = useMemo(() => {
    const set = new Set<string>();
    for (const d of data.dimensions) {
      if (d.category) set.add(d.category);
    }
    return [...set];
  }, [data.dimensions]);

  const visibleItems = useMemo(
    () => data.items.filter((item) => !hiddenIds[item.id]),
    [data.items, hiddenIds],
  );
  const visibleIds = useMemo(() => visibleItems.map((i) => i.id), [visibleItems]);

  const filteredDimensions = useMemo(() => {
    const q = search.trim().toLowerCase();
    return data.dimensions.filter((dim) => {
      if (category !== "all" && dim.category !== category) return false;
      const isDiff = hasDimensionDiff(dim, visibleIds);
      if (diffOnly && !isDiff) return false;
      if (!q) return true;
      if (dim.name.toLowerCase().includes(q)) return true;
      if ((dim.category ?? "").toLowerCase().includes(q)) return true;
      return visibleIds.some((id) => (dim.values[id] ?? "").toLowerCase().includes(q));
    });
  }, [data.dimensions, category, diffOnly, search, visibleIds]);

  const toggleItem = (id: string) => {
    setHiddenIds((prev) => {
      const next = { ...prev, [id]: !prev[id] };
      const remaining = data.items.filter((i) => !next[i.id]);
      return remaining.length >= 1 ? next : prev;
    });
  };

  return (
    <TemplateShell
      title={displayTitle}
      subtitle={data.subtitle}
      badge={ui.badge(data.items.length, data.dimensions.length)}
      lang={lang}
      actions={
        <>
          <button
            type="button"
            className={`ks-btn ${highlightDiff ? "ks-btn-active" : ""}`}
            onClick={() => setHighlightDiff((v) => !v)}
            data-testid="ct-highlight-diff"
          >
            {ui.highlightDiff}
          </button>
          <button
            type="button"
            className={`ks-btn ${diffOnly ? "ks-btn-active" : ""}`}
            onClick={() => setDiffOnly((v) => !v)}
            data-testid="ct-diff-only"
          >
            {diffOnly ? ui.showAllDims : ui.diffOnly}
          </button>
        </>
      }
    >
      <div className="ks-card" style={{ marginBottom: "16px", display: "flex", flexDirection: "column", gap: "10px" }}>
        <div style={{ display: "flex", gap: "10px", flexWrap: "wrap", alignItems: "center" }}>
          <input
            type="search"
            className="ks-input"
            style={{ flex: "1 1 240px" }}
            placeholder={ui.searchPlaceholder}
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            data-testid="ct-search"
          />
          {categories.length > 0 ? (
            <div style={{ display: "flex", gap: "6px", flexWrap: "wrap" }}>
              <button
                type="button"
                className={`ks-btn ${category === "all" ? "ks-btn-active" : ""}`}
                onClick={() => setCategory("all")}
              >
                {ui.allCategories}
              </button>
              {categories.map((cat) => (
                <button
                  key={cat}
                  type="button"
                  className={`ks-btn ${category === cat ? "ks-btn-active" : ""}`}
                  onClick={() => setCategory(cat)}
                >
                  {cat}
                </button>
              ))}
            </div>
          ) : null}
        </div>

        <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", alignItems: "center" }}>
          <span className="ks-subtle">{ui.visibleColumns}</span>
          {data.items.map((item) => {
            const visible = !hiddenIds[item.id];
            return (
              <button
                key={item.id}
                type="button"
                className={`ks-btn ${visible ? "ks-btn-active" : ""}`}
                onClick={() => toggleItem(item.id)}
              >
                {visible ? "✓ " : ""}
                {item.name}
              </button>
            );
          })}
        </div>
      </div>

      <div className="ks-card" style={{ overflowX: "auto", padding: 0 }}>
        <table
          style={{ width: "100%", borderCollapse: "collapse", minWidth: "560px", textAlign: "left" }}
          data-testid="ct-table"
        >
          <thead>
            <tr style={{ background: "var(--ks-surface-muted)", borderBottom: "2px solid var(--ks-border-strong)" }}>
              <th style={{ padding: "12px 14px", width: "22%" }}>{ui.dimensionHeader}</th>
              {visibleItems.map((item) => (
                <th key={item.id} style={{ padding: "12px 14px" }}>
                  <div style={{ display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" }}>
                    <span>{item.name}</span>
                    {item.badge ? <span className="ks-badge ks-badge-accent">{item.badge}</span> : null}
                  </div>
                  {item.subtitle ? <div className="ks-subtle" style={{ fontWeight: 400 }}>{item.subtitle}</div> : null}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {filteredDimensions.length === 0 ? (
              <tr>
                <td
                  colSpan={visibleItems.length + 1}
                  data-testid="ct-empty"
                  className="ks-muted"
                  style={{ padding: "24px 14px", textAlign: "center" }}
                >
                  {ui.emptyFilter}
                </td>
              </tr>
            ) : (
              filteredDimensions.map((dim, idx) => {
                const isDiff = hasDimensionDiff(dim, visibleIds);
                return (
                  <tr
                    key={dim.id || idx}
                    data-testid={`ct-row-${idx}`}
                    data-diff={isDiff ? "true" : "false"}
                    style={{
                      borderBottom: "1px solid var(--ks-border)",
                      background: highlightDiff && isDiff ? "var(--ks-accent-soft)" : undefined,
                    }}
                  >
                    <td style={{ padding: "12px 14px", verticalAlign: "top", fontWeight: 600 }}>
                      <div style={{ display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" }}>
                        <span>{dim.name}</span>
                        {isDiff ? (
                          <span className="ks-badge ks-badge-warning">{ui.diffBadge}</span>
                        ) : (
                          <span className="ks-badge">{ui.sameBadge}</span>
                        )}
                      </div>
                      {dim.category ? <div className="ks-subtle">{dim.category}</div> : null}
                      {dim.note ? (
                        <div className="ks-subtle" style={{ marginTop: "4px", fontWeight: 400 }}>
                          <MathText text={dim.note} />
                        </div>
                      ) : null}
                    </td>
                    {visibleItems.map((item) => (
                      <td key={item.id} style={{ padding: "12px 14px", verticalAlign: "top", fontSize: "0.93rem" }}>
                        <MathText text={dim.values[item.id] ?? "—"} />
                      </td>
                    ))}
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
    </TemplateShell>
  );
};
