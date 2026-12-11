import React, { useEffect, useMemo, useState } from "react";
import { getTemplateUi, resolveTemplateLang } from "../../shared/i18n";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { TemplateShell } from "../../shared/TemplateShell";
import { TIMELINE_SAMPLE, type TimelineData, type TimelineEvent, type TimelineStage } from "./sampleData";

function normalizeTimelineData(raw: TimelineData): TimelineData {
  if (!raw || !Array.isArray(raw.events) || raw.events.length === 0) {
    return TIMELINE_SAMPLE;
  }
  const stages: TimelineStage[] = Array.isArray(raw.stages)
    ? raw.stages.map((s) => ({
        id: String(s.id),
        label: typeof s.label === "string" ? s.label : String(s.id),
        color: typeof s.color === "string" && s.color.trim() ? s.color : undefined,
      }))
    : [];
  const events: TimelineEvent[] = raw.events.map((ev) => ({
    id: typeof ev.id === "string" && ev.id.trim() ? ev.id : undefined,
    date: typeof ev.date === "string" ? ev.date : "",
    title: typeof ev.title === "string" ? ev.title : "",
    stage: typeof ev.stage === "string" && ev.stage.trim() ? ev.stage : undefined,
    summary: typeof ev.summary === "string" ? ev.summary : "",
    details: typeof ev.details === "string" && ev.details.trim() ? ev.details : undefined,
    impact: typeof ev.impact === "string" && ev.impact.trim() ? ev.impact : undefined,
    tags: Array.isArray(ev.tags)
      ? ev.tags.filter((t): t is string => typeof t === "string" && t.trim().length > 0)
      : [],
  }));
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : "",
    subtitle: typeof raw.subtitle === "string" && raw.subtitle.trim() ? raw.subtitle : undefined,
    lang: typeof raw.lang === "string" && raw.lang.trim() ? raw.lang : undefined,
    stages,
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

  const lang = useMemo(
    () =>
      resolveTemplateLang(data, [
        data.title,
        data.subtitle,
        ...(data.stages ?? []).map((s) => s.label),
        ...data.events.slice(0, 6).flatMap((ev) => [ev.title, ev.summary, ev.details]),
      ]),
    [data],
  );
  const ui = getTemplateUi(lang).timeline;
  const displayTitle = data.title || ui.defaultTitle;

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
      title={displayTitle}
      subtitle={data.subtitle}
      badge={ui.badge(data.events.length)}
      lang={lang}
      actions={
        <>
          <button
            type="button"
            className={`ks-btn ${layout === "vertical" ? "ks-btn-active" : ""}`}
            onClick={() => setLayout("vertical")}
            data-testid="tl-layout-vertical"
          >
            {ui.verticalLayout}
          </button>
          <button
            type="button"
            className={`ks-btn ${layout === "horizontal" ? "ks-btn-active" : ""}`}
            onClick={() => setLayout("horizontal")}
            data-testid="tl-layout-horizontal"
          >
            {ui.horizontalLayout}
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
              {ui.allStages(data.events.length)}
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
              {ui.expandAll}
            </button>
            <button type="button" className="ks-btn" onClick={collapseAll}>
              {ui.collapseAll}
            </button>
          </div>
        </div>

        <input
          type="search"
          className="ks-input"
          placeholder={ui.searchPlaceholder}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          data-testid="tl-search"
        />
      </div>

      {filteredEvents.length === 0 ? (
        <div className="ks-card" data-testid="tl-empty" style={{ textAlign: "center", padding: "24px" }}>
          <p className="ks-muted" style={{ margin: 0 }}>
            {ui.emptyFilter}
          </p>
        </div>
      ) : (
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

                <h2 style={{ margin: "0 0 6px", fontSize: "1.06rem" }}>
                  <MathText text={ev.title} />
                </h2>
                <p className="ks-muted" style={{ margin: "0 0 10px", fontSize: "0.93rem" }}>
                  <MathText text={ev.summary} />
                </p>

                {(ev.details || ev.impact) ? (
                  <button
                    type="button"
                    className="ks-btn"
                    onClick={() => toggleExpand(idx)}
                    data-testid={`tl-toggle-${idx}`}
                  >
                    {isOpen ? ui.collapseDetails : ui.expandDetails}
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
                    {ev.details ? (
                      <p style={{ margin: "0 0 6px" }}>
                        <MathText text={ev.details} />
                      </p>
                    ) : null}
                    {ev.impact ? (
                      <p style={{ margin: 0, color: "var(--ks-accent-text)" }}>
                        <strong>{ui.impactLabel}</strong>
                        <MathText text={ev.impact} />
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
      )}
    </TemplateShell>
  );
};
