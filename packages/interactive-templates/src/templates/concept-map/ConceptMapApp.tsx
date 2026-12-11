import React, { useEffect, useMemo, useRef, useState } from "react";
import { getTemplateUi, resolveTemplateLang } from "../../shared/i18n";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { TemplateShell } from "../../shared/TemplateShell";
import { CONCEPT_MAP_SAMPLE, type ConceptEdge, type ConceptMapData, type ConceptNode } from "./sampleData";

const SVG_WIDTH = 760;
const SVG_HEIGHT = 460;

function stripSvgMathDelimiters(text: string): string {
  return text.replace(/\$\$([\s\S]+?)\$\$/g, "$1").replace(/\$([^$\n]+?)\$/g, "$1");
}

function computeInitialPositions(nodes: ConceptNode[]): Record<string, { x: number; y: number }> {
  const result: Record<string, { x: number; y: number }> = {};
  const n = nodes.length;
  const cx = SVG_WIDTH / 2;
  const cy = SVG_HEIGHT / 2;
  const rx = Math.min(240, SVG_WIDTH * 0.34);
  const ry = Math.min(155, SVG_HEIGHT * 0.33);

  nodes.forEach((node, idx) => {
    if (typeof node.x === "number" && typeof node.y === "number") {
      result[node.id] = { x: node.x, y: node.y };
    } else {
      const angle = (idx / Math.max(1, n)) * Math.PI * 2 - Math.PI / 2;
      result[node.id] = {
        x: Math.round(cx + rx * Math.cos(angle)),
        y: Math.round(cy + ry * Math.sin(angle)),
      };
    }
  });
  return result;
}

function normalizeConceptMapData(raw: ConceptMapData): ConceptMapData {
  if (!raw || !Array.isArray(raw.nodes) || raw.nodes.length === 0) {
    return CONCEPT_MAP_SAMPLE;
  }
  const nodes: ConceptNode[] = raw.nodes.map((n) => ({
    id: String(n.id),
    label: typeof n.label === "string" ? n.label : String(n.id),
    category: typeof n.category === "string" && n.category.trim() ? n.category : undefined,
    summary: typeof n.summary === "string" ? n.summary : "",
    details: typeof n.details === "string" && n.details.trim() ? n.details : undefined,
    examples: Array.isArray(n.examples)
      ? n.examples.filter((ex): ex is string => typeof ex === "string" && ex.trim().length > 0)
      : [],
    x: typeof n.x === "number" && Number.isFinite(n.x) ? n.x : undefined,
    y: typeof n.y === "number" && Number.isFinite(n.y) ? n.y : undefined,
  }));
  const edges: ConceptEdge[] = Array.isArray(raw.edges)
    ? raw.edges.map((e) => ({
        id: typeof e.id === "string" && e.id.trim() ? e.id : undefined,
        source: String(e.source),
        target: String(e.target),
        label: typeof e.label === "string" ? e.label : "",
        description:
          typeof e.description === "string" && e.description.trim() ? e.description : undefined,
      }))
    : [];
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : "",
    subtitle: typeof raw.subtitle === "string" && raw.subtitle.trim() ? raw.subtitle : undefined,
    lang: typeof raw.lang === "string" && raw.lang.trim() ? raw.lang : undefined,
    nodes,
    edges,
  };
}

export interface ConceptMapAppProps {
  initialData?: ConceptMapData;
}

export const ConceptMapApp: React.FC<ConceptMapAppProps> = ({ initialData }) => {
  const data = useMemo(
    () =>
      normalizeConceptMapData(
        initialData ??
          readKsData<ConceptMapData>(
            CONCEPT_MAP_SAMPLE,
            (r) => Array.isArray(r.nodes) && r.nodes.length > 0,
          ),
      ),
    [initialData],
  );

  const lang = useMemo(
    () =>
      resolveTemplateLang(data, [
        data.title,
        data.subtitle,
        ...data.nodes.slice(0, 6).flatMap((n) => [n.label, n.summary, n.details]),
        ...data.edges.slice(0, 4).map((e) => e.label),
      ]),
    [data],
  );
  const ui = getTemplateUi(lang).conceptMap;
  const displayTitle = data.title || ui.defaultTitle;

  const edgeRoutingMeta = useMemo(() => {
    const dirCounts = new Map<string, number>();
    for (const e of data.edges) {
      const key = `${e.source}->${e.target}`;
      dirCounts.set(key, (dirCounts.get(key) ?? 0) + 1);
    }
    const dirSeen = new Map<string, number>();
    return data.edges.map((e) => {
      const key = `${e.source}->${e.target}`;
      const revKey = `${e.target}->${e.source}`;
      const rank = dirSeen.get(key) ?? 0;
      dirSeen.set(key, rank + 1);
      const sameTotal = dirCounts.get(key) ?? 1;
      const hasReverse = e.source !== e.target && (dirCounts.get(revKey) ?? 0) > 0;
      return { rank, sameTotal, hasReverse };
    });
  }, [data.edges]);
  const [positions, setPositions] = useState<Record<string, { x: number; y: number }>>(() =>
    computeInitialPositions(data.nodes),
  );
  const [selectedNodeId, setSelectedNodeId] = useState<string>(() => data.nodes[0]?.id ?? "");
  const [selectedEdgeIdx, setSelectedEdgeIdx] = useState<number | null>(null);
  const [search, setSearch] = useState("");
  const dragRef = useRef<{ id: string; startX: number; startY: number; origX: number; origY: number } | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);

  useEffect(() => {
    setPositions(computeInitialPositions(data.nodes));
    setSelectedNodeId(data.nodes[0]?.id ?? "");
    setSelectedEdgeIdx(null);
  }, [data]);

  const selectedNode = data.nodes.find((n) => n.id === selectedNodeId) ?? null;
  const selectedEdge: ConceptEdge | null =
    selectedEdgeIdx !== null ? data.edges[selectedEdgeIdx] ?? null : null;

  const connectedEdges = useMemo(() => {
    if (!selectedNode) return [];
    return data.edges.filter((e) => e.source === selectedNode.id || e.target === selectedNode.id);
  }, [data.edges, selectedNode]);

  const toSvgDelta = (clientDx: number, clientDy: number): { dx: number; dy: number } => {
    const svg = svgRef.current;
    if (!svg) return { dx: clientDx, dy: clientDy };
    const rect = svg.getBoundingClientRect();
    if (!rect.width || !rect.height) return { dx: clientDx, dy: clientDy };
    return {
      dx: (clientDx * SVG_WIDTH) / rect.width,
      dy: (clientDy * SVG_HEIGHT) / rect.height,
    };
  };

  const handlePointerDown = (e: React.PointerEvent<SVGGElement>, id: string) => {
    e.stopPropagation();
    const pos = positions[id] ?? { x: SVG_WIDTH / 2, y: SVG_HEIGHT / 2 };
    dragRef.current = {
      id,
      startX: e.clientX,
      startY: e.clientY,
      origX: pos.x,
      origY: pos.y,
    };
    setSelectedNodeId(id);
    setSelectedEdgeIdx(null);
  };

  const handlePointerMove = (e: React.PointerEvent<SVGSVGElement>) => {
    const drag = dragRef.current;
    if (!drag) return;
    const { dx, dy } = toSvgDelta(e.clientX - drag.startX, e.clientY - drag.startY);
    const nx = Math.max(70, Math.min(SVG_WIDTH - 70, Math.round(drag.origX + dx)));
    const ny = Math.max(42, Math.min(SVG_HEIGHT - 42, Math.round(drag.origY + dy)));
    setPositions((prev) => ({
      ...prev,
      [drag.id]: { x: nx, y: ny },
    }));
  };

  const handlePointerUp = () => {
    dragRef.current = null;
  };

  const query = search.trim().toLowerCase();

  return (
    <TemplateShell
      title={displayTitle}
      subtitle={data.subtitle}
      badge={ui.badge(data.nodes.length)}
      lang={lang}
      actions={
        <button
          type="button"
          className="ks-btn"
          onClick={() => setPositions(computeInitialPositions(data.nodes))}
          data-testid="cmap-reset-layout"
        >
          {ui.resetLayout}
        </button>
      }
    >
      <div style={{ display: "grid", gridTemplateColumns: "minmax(0, 2fr) minmax(260px, 1fr)", gap: "16px", alignItems: "start" }}>
        <div className="ks-card" style={{ padding: "12px" }}>
          <div style={{ display: "flex", gap: "8px", marginBottom: "10px", alignItems: "center" }}>
            <input
              type="search"
              className="ks-input"
              placeholder={ui.searchPlaceholder}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              data-testid="cmap-search"
            />
          </div>

          <svg
            ref={svgRef}
            viewBox={`0 0 ${SVG_WIDTH} ${SVG_HEIGHT}`}
            style={{
              width: "100%",
              height: "auto",
              minHeight: "340px",
              borderRadius: "10px",
              background: "var(--ks-surface-muted)",
              border: "1px solid var(--ks-border)",
              touchAction: "none",
              userSelect: "none",
            }}
            onPointerMove={handlePointerMove}
            onPointerUp={handlePointerUp}
            onPointerLeave={handlePointerUp}
            data-testid="cmap-svg"
          >
            <defs>
              <marker
                id="ks-arrow"
                viewBox="0 0 10 10"
                refX="9"
                refY="5"
                markerWidth="7"
                markerHeight="7"
                orient="auto-start-reverse"
              >
                <path d="M 0 1 L 10 5 L 0 9 z" fill="var(--ks-text-subtle)" />
              </marker>
            </defs>

            {data.edges.map((edge, idx) => {
              const p1 = positions[edge.source];
              const p2 = positions[edge.target];
              if (!p1 || !p2) return null;
              const dx = p2.x - p1.x;
              const dy = p2.y - p1.y;
              const dist = Math.hypot(dx, dy) || 1;
              const nx = -dy / dist;
              const ny = dx / dist;
              const pad = 48;
              const meta = edgeRoutingMeta[idx] ?? { rank: 0, sameTotal: 1, hasReverse: false };
              const isCurved = meta.hasReverse || meta.sameTotal > 1;
              const sideOffset = meta.hasReverse
                ? 44 + meta.rank * 26
                : meta.sameTotal > 1
                  ? (meta.rank - (meta.sameTotal - 1) / 2) * 52
                  : 0;
              const anchorShift = isCurved ? Math.sign(sideOffset || 1) * 6 : 0;

              const x1 = p1.x + (dx / dist) * Math.min(pad, dist * 0.35) + nx * anchorShift;
              const y1 = p1.y + (dy / dist) * Math.min(28, dist * 0.35) + ny * anchorShift;
              const x2 = p2.x - (dx / dist) * Math.min(pad, dist * 0.35) + nx * anchorShift;
              const y2 = p2.y - (dy / dist) * Math.min(28, dist * 0.35) + ny * anchorShift;
              const midX = (x1 + x2) / 2;
              const midY = (y1 + y2) / 2;
              const cx = midX + nx * sideOffset;
              const cy = midY + ny * sideOffset;
              const labelX = isCurved ? 0.25 * x1 + 0.5 * cx + 0.25 * x2 : midX;
              const labelY = isCurved ? 0.25 * y1 + 0.5 * cy + 0.25 * y2 : midY;
              const pathD = isCurved
                ? `M ${x1.toFixed(1)} ${y1.toFixed(1)} Q ${cx.toFixed(1)} ${cy.toFixed(1)} ${x2.toFixed(1)} ${y2.toFixed(1)}`
                : `M ${x1.toFixed(1)} ${y1.toFixed(1)} L ${x2.toFixed(1)} ${y2.toFixed(1)}`;
              const cleanEdgeLabel = stripSvgMathDelimiters(edge.label);
              const pillHalfW = Math.min(72, Math.max(24, cleanEdgeLabel.length * 5.5 + 10));
              const isEdgeSelected = selectedEdgeIdx === idx;
              return (
                <g
                  key={edge.id || `${edge.source}-${edge.target}-${idx}`}
                  style={{ cursor: "pointer" }}
                  onClick={() => {
                    setSelectedEdgeIdx(idx);
                    setSelectedNodeId("");
                  }}
                  data-testid={`cmap-edge-${idx}`}
                  data-curved={isCurved ? "true" : "false"}
                >
                  <path
                    d={pathD}
                    fill="none"
                    stroke={isEdgeSelected ? "var(--ks-accent)" : "var(--ks-border-strong)"}
                    strokeWidth={isEdgeSelected ? 2.8 : 2}
                    markerEnd="url(#ks-arrow)"
                    data-testid={`cmap-edge-path-${idx}`}
                  />
                  <rect
                    x={labelX - pillHalfW}
                    y={labelY - 11}
                    width={pillHalfW * 2}
                    height={22}
                    rx={11}
                    fill="var(--ks-surface)"
                    stroke={isEdgeSelected ? "var(--ks-accent)" : "var(--ks-border)"}
                  />
                  <text
                    x={labelX}
                    y={labelY + 4}
                    textAnchor="middle"
                    fontSize="11"
                    fill="var(--ks-text-muted)"
                  >
                    {cleanEdgeLabel}
                  </text>
                </g>
              );
            })}

            {data.nodes.map((node) => {
              const pos = positions[node.id] ?? { x: SVG_WIDTH / 2, y: SVG_HEIGHT / 2 };
              const isSelected = selectedNodeId === node.id;
              const isMatch = query.length > 0 && (node.label.toLowerCase().includes(query) || node.summary.toLowerCase().includes(query));
              const lines = stripSvgMathDelimiters(node.label).split("\n");
              return (
                <g
                  key={node.id}
                  transform={`translate(${pos.x}, ${pos.y})`}
                  style={{ cursor: "grab" }}
                  onPointerDown={(e) => handlePointerDown(e, node.id)}
                  onClick={() => {
                    setSelectedNodeId(node.id);
                    setSelectedEdgeIdx(null);
                  }}
                  data-testid={`cmap-node-${node.id}`}
                >
                  <rect
                    x={-68}
                    y={-28}
                    width={136}
                    height={56}
                    rx={12}
                    fill={isSelected ? "var(--ks-accent-soft)" : "var(--ks-surface)"}
                    stroke={isSelected || isMatch ? "var(--ks-accent)" : "var(--ks-border-strong)"}
                    strokeWidth={isSelected || isMatch ? 2.5 : 1.5}
                  />
                  {lines.map((line, lineIdx) => (
                    <text
                      key={lineIdx}
                      x={0}
                      y={lines.length === 1 ? 4 : -4 + lineIdx * 16}
                      textAnchor="middle"
                      fontSize="12.5"
                      fontWeight={isSelected ? "700" : "600"}
                      fill="var(--ks-text)"
                    >
                      {line}
                    </text>
                  ))}
                </g>
              );
            })}
          </svg>
        </div>

        <aside className="ks-card" data-testid="cmap-inspector">
          {selectedNode ? (
            <div>
              <div style={{ display: "flex", gap: "8px", flexWrap: "wrap", alignItems: "center", marginBottom: "8px" }}>
                <h2 style={{ margin: 0, fontSize: "1.1rem" }}>
                  <MathText text={selectedNode.label.replace(/\n/g, " ")} />
                </h2>
                {selectedNode.category ? <span className="ks-badge ks-badge-accent">{selectedNode.category}</span> : null}
              </div>
              <p style={{ margin: "6px 0 10px", fontWeight: 500 }}>
                <MathText text={selectedNode.summary} />
              </p>
              {selectedNode.details ? (
                <p className="ks-muted" style={{ margin: "0 0 12px", fontSize: "0.92rem" }}>
                  <MathText text={selectedNode.details} />
                </p>
              ) : null}

              {selectedNode.examples && selectedNode.examples.length > 0 ? (
                <div style={{ marginBottom: "12px" }}>
                  <div style={{ fontWeight: 600, fontSize: "0.88rem", marginBottom: "6px" }}>{ui.examplesHeading}</div>
                  <ul style={{ margin: 0, paddingLeft: "18px", fontSize: "0.9rem" }}>
                    {selectedNode.examples.map((ex, i) => (
                      <li key={i} style={{ marginBottom: "4px" }}>
                        <MathText text={ex} />
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}

              {connectedEdges.length > 0 ? (
                <div>
                  <div style={{ fontWeight: 600, fontSize: "0.88rem", marginBottom: "6px" }}>{ui.connectionsHeading}</div>
                  <div style={{ display: "flex", flexDirection: "column", gap: "6px" }}>
                    {connectedEdges.map((edge, idx) => {
                      const src = data.nodes.find((n) => n.id === edge.source)?.label.replace(/\n/g, " ") ?? edge.source;
                      const tgt = data.nodes.find((n) => n.id === edge.target)?.label.replace(/\n/g, " ") ?? edge.target;
                      return (
                        <div
                          key={edge.id || idx}
                          style={{ padding: "7px 10px", borderRadius: "8px", background: "var(--ks-surface-muted)", fontSize: "0.85rem" }}
                        >
                          <strong>
                            <MathText text={src} />
                          </strong>{" "}
                          →{" "}
                          <span className="ks-badge">
                            <MathText text={edge.label} />
                          </span>{" "}
                          →{" "}
                          <strong>
                            <MathText text={tgt} />
                          </strong>
                        </div>
                      );
                    })}
                  </div>
                </div>
              ) : null}
            </div>
          ) : selectedEdge ? (
            <div>
              <span className="ks-badge ks-badge-accent">{ui.edgeBadge}</span>
              <h2 style={{ margin: "8px 0", fontSize: "1.08rem" }}>
                <MathText text={selectedEdge.label} />
              </h2>
              <p className="ks-muted" style={{ margin: "0 0 8px" }}>
                <MathText text={data.nodes.find((n) => n.id === selectedEdge.source)?.label.replace(/\n/g, " ") ?? selectedEdge.source} />
                {" → "}
                <MathText text={data.nodes.find((n) => n.id === selectedEdge.target)?.label.replace(/\n/g, " ") ?? selectedEdge.target} />
              </p>
              {selectedEdge.description ? (
                <p style={{ margin: 0 }}>
                  <MathText text={selectedEdge.description} />
                </p>
              ) : null}
            </div>
          ) : (
            <p className="ks-muted">{ui.emptySelection}</p>
          )}
        </aside>
      </div>
    </TemplateShell>
  );
};
