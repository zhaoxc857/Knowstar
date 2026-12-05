import React, { useEffect, useMemo, useState } from "react";
import { readKsData } from "../../shared/ksData";
import { TemplateShell } from "../../shared/TemplateShell";
import { TIMELINE_SAMPLE, type TimelineData } from "./sampleData";

function normalizeTimelineData(raw: TimelineData): TimelineData {
  const events = Array.isArray(raw.events) && raw.events.length > 0 ? raw.events : TIMELINE_SAMPLE.events;
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : TIMELINE_SAMPLE.title,
    subtitle: typeof raw.subtitle === "string" ? raw.subtitle : TIMELINE_SAMPLE.subtitle,
    stages: Array.isArray(raw.stages) ? raw.stages : TIMELINE_SAMPLE.stages,
    events,
  };
}

export interface TimelineAppProps {
  initialData?: TimelineData;
}

export const TimelineApp: React.FC<TimelineAppProps> = ({ initialData }) => {
  const data = useMemo(
    () =>
      normalizeTimelineData(
        initialData ??
          readKsData<TimelineData>(
            TIMELINE_SAMPLE,
            (r) => Array.isArray(r.events) && r.events.length > 0,
          ),
      ),
    [initialData],
  );

  const [layout, setLayout] = useState<"vertical" | "horizontal">("vertical");
  const [activeStage, setActiveStage] = useState<string>("all");
  const [expanded, setExpanded] = useState<Record<number, boolean>>({ 0: true });
  const [search, setSearch] = useState("");

  useEffect(() => {
    setActiveStage("all");
    setExpanded({ 0: true });
    setSearch("");
  }, [data]);

  const stageMap = useMemo(() => {
    const map = new Map<string, string>();
    for (const s of data.stages ?? []) {
      map.set(s.id, s.label);
    }
    for (const ev of data.events) {
      if (ev.stage && !map.has(ev.stage)) {
        map.set(ev.stage, ev.stage);
      }
    }
    return map;
  }, [data.stages, data.events]);

  const filteredEvents = useMemo(() => {
    const q = search.trim().toLowerCase();
    return data.events
      .map((ev, idx) => ({ ev, idx }))
      .filter(({ ev }) => {
        if (activeStage !== "all" && ev.stage !== activeStage) return false;
        if (!q) return true;
        return (
          ev.title.toLowerCase().includes(q) ||
          ev.date.toLowerCase().includes(q) ||
          ev.summary.toLowerCase().includes(q) ||
          (ev.details ?? "").toLowerCase().includes(q)
        );
      });
  }, [data.events, activeStage, search]);

  const toggleExpand = (idx: number) => {
    setExpanded((prev) => ({ ...prev, [idx]: !prev[idx] }));
  };

  const expandAll = () => {
    const next: Record<number, boolean> = {};
    data.events.forEach((_, idx) => {
      next[idx] = true;
    });
    setExpanded(next);
  };

  const collapseAll = () => setExpanded({});

  return (
    <TemplateShell
      title={data.title}
      subtitle={data.subtitle}
      badge={`时间线 · ${data.events.length} 事件`}
      actions={
        <>
          <button
            type="button"
            className={`ks-btn ${layout === "vertical" ? "ks-btn-active" : ""}`}
            onClick={() => setLayout("vertical")}
            data-testid="tl-layout-vertical"
          >
            ↕ 纵向布局
          </button>
          <button
            type="button"
            className={`ks-btn ${layout === "horizontal" ? "ks-btn-active" : ""}`}
            onClick={() => setLayout("horizontal")}
            data-testid="tl-layout-horizontal"
          >
            ↔ 横向布局
          </button>
        </>
      }
    >
      <div className="ks-card" style={{ marginBottom: "16px", display: "flex", flexDirection: "column", gap: "10px" }}>
        <div style={{ display: "flex", flexWrap: "wrap", gap: "8px", alignItems: "center", justifyContent: "space-between" }}>
          <div style={{ display: "flex", flexWrap: "wrap", gap: "8px" }}>
            <button
              type="button"
              className={`ks-btn ${activeStage === "all" ? "ks-btn-active" : ""}`}
              onClick={() => setActiveStage("all")}
              data-testid="tl-stage-all"
            >
              全部阶段 ({data.events.length})
            </button>
            {[...stageMap.entries()].map(([id, label]) => (
              <button
                key={id}
                type="button"
                className={`ks-btn ${activeStage === id ? "ks-btn-active" : ""}`}
                onClick={() => setActiveStage(id)}
                data-testid={`tl-stage-${id}`}
              >
                {label}
              </button>
            ))}
          </div>
          <div style={{ display: "flex", gap: "8px" }}>
            <button type="button" className="ks-btn" onClick={expandAll}>
              全部展开
            </button>
            <button type="button" className="ks-btn" onClick={collapseAll}>
              全部收起
            </button>
          </div>
        </div>

        <input
          type="search"
          className="ks-input"
          placeholder="搜索时间节点、标题或关键词..."
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          data-testid="tl-search"
        />
      </div>

      <div
        data-testid="tl-container"
        data-layout={layout}
        style={
          layout === "horizontal"
            ? {
                display: "flex",
                gap: "14px",
                overflowX: "auto",
                paddingBottom: "10px",
                alignItems: "stretch",
              }
            : {
                display: "flex",
                flexDirection: "column",
                gap: "12px",
                borderLeft: "3px solid var(--ks-accent)",
                paddingLeft: "18px",
              }
        }
      >
        {filteredEvents.map(({ ev, idx }) => {
          const isOpen = Boolean(expanded[idx]);
          const stageLabel = ev.stage ? stageMap.get(ev.stage) ?? ev.stage : undefined;
          return (
            <article
              key={ev.id || idx}
              className="ks-card"
              style={layout === "horizontal" ? { minWidth: "285px", maxWidth: "320px", flex: "0 0 auto" } : undefined}
              data-testid={`tl-event-${idx}`}
            >
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: "8px", flexWrap: "wrap", marginBottom: "8px" }}>
                <span className="ks-badge ks-badge-accent">{ev.date}</span>
                {stageLabel ? <span className="ks-badge">{stageLabel}</span> : null}
              </div>

              <h2 style={{ margin: "0 0 6px", fontSize: "1.06rem" }}>{ev.title}</h2>
              <p className="ks-muted" style={{ margin: "0 0 10px", fontSize: "0.93rem" }}>
                {ev.summary}
              </p>

              {(ev.details || ev.impact) ? (
                <button
                  type="button"
                  className="ks-btn"
                  onClick={() => toggleExpand(idx)}
                  data-testid={`tl-toggle-${idx}`}
                >
                  {isOpen ? "收起详情" : "展开详情"}
                </button>
              ) : null}

              {isOpen && (ev.details || ev.impact) ? (
                <div
                  data-testid={`tl-details-${idx}`}
                  style={{
                    marginTop: "10px",
                    padding: "10px 12px",
                    borderRadius: "8px",
                    background: "var(--ks-surface-muted)",
                    fontSize: "0.9rem",
                  }}
                >
                  {ev.details ? <p style={{ margin: "0 0 6px" }}>{ev.details}</p> : null}
                  {ev.impact ? (
                    <p style={{ margin: 0, color: "var(--ks-accent-text)" }}>
                      <strong>历史意义：</strong>
                      {ev.impact}
                    </p>
                  ) : null}
                </div>
              ) : null}

              {ev.tags && ev.tags.length > 0 ? (
                <div style={{ marginTop: "10px", display: "flex", gap: "6px", flexWrap: "wrap" }}>
                  {ev.tags.map((tag) => (
                    <span key={tag} className="ks-badge">
                      #{tag}
                    </span>
                  ))}
                </div>
              ) : null}
            </article>
          );
        })}
      </div>
    </TemplateShell>
  );
};
