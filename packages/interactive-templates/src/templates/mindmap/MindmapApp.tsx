import React, { useEffect, useMemo, useRef, useState } from "react";
import { hierarchy, tree, type HierarchyPointNode } from "d3";
import { getTemplateUi, resolveTemplateLang } from "../../shared/i18n";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { TemplateShell } from "../../shared/TemplateShell";
import { MINDMAP_SAMPLE, type MindmapData, type MindmapNode } from "./sampleData";

interface IndexedNode {
  key: string;
  label: string;
  note?: string;
  color?: string;
  hasChildren: boolean;
  childCount: number;
  children: IndexedNode[];
}

const BRANCH_COLORS = ["#2563eb", "#16a34a", "#d97706", "#7c3aed", "#db2777", "#0891b2"];

function normalizeMindmapNode(node: MindmapNode): MindmapNode {
  return {
    id: typeof node.id === "string" && node.id.trim() ? node.id : undefined,
    label: typeof node.label === "string" ? node.label : "",
    note: typeof node.note === "string" && node.note.trim() ? node.note : undefined,
    color: typeof node.color === "string" && node.color.trim() ? node.color : undefined,
    collapsed: typeof node.collapsed === "boolean" ? node.collapsed : undefined,
    children: Array.isArray(node.children) ? node.children.map(normalizeMindmapNode) : [],
  };
}

function normalizeMindmapData(raw: MindmapData): MindmapData {
  if (
    !raw ||
    !raw.root ||
    typeof raw.root !== "object" ||
    typeof raw.root.label !== "string" ||
    !raw.root.label.trim()
  ) {
    return MINDMAP_SAMPLE;
  }
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : "",
    subtitle: typeof raw.subtitle === "string" && raw.subtitle.trim() ? raw.subtitle : undefined,
    lang: typeof raw.lang === "string" && raw.lang.trim() ? raw.lang : undefined,
    root: normalizeMindmapNode(raw.root),
  };
}

function collectMindmapTexts(node: MindmapNode, out: Array<string | undefined>): void {
  if (out.length >= 16) return;
  out.push(node.label, node.note);
  for (const child of node.children ?? []) {
    collectMindmapTexts(child, out);
    if (out.length >= 16) break;
  }
}

function estimateLabelPx(label: string): number {
  let px = 0;
  for (const ch of label) {
    px += ch.charCodeAt(0) > 0x2ff ? 13 : 7.5;
  }
  return px;
}

function resolveBranchColor(
  node: HierarchyPointNode<IndexedNode>,
  fallbackIdx: number,
): string {
  if (node.data.color) return node.data.color;
  let anc: HierarchyPointNode<IndexedNode> = node;
  while (anc.depth > 1 && anc.parent) {
    anc = anc.parent;
  }
  if (anc.data.color) return anc.data.color;
  const branchIdx =
    anc.depth === 1 ? (anc.parent?.children?.indexOf(anc) ?? fallbackIdx) : fallbackIdx;
  return BRANCH_COLORS[Math.max(0, branchIdx) % BRANCH_COLORS.length];
}

function buildInitialCollapsed(node: MindmapNode, path: string, out: Record<string, boolean>): void {
  const key = node.id || path;
  if (node.collapsed) {
    out[key] = true;
  }
  (node.children ?? []).forEach((child, i) => buildInitialCollapsed(child, `${key}.${i}`, out));
}

function collectCollapseDepth2(node: MindmapNode, path: string, depth: number, out: Record<string, boolean>): void {
  const key = node.id || path;
  if (depth >= 1 && (node.children?.length ?? 0) > 0) {
    out[key] = true;
  }
  (node.children ?? []).forEach((child, i) => collectCollapseDepth2(child, `${key}.${i}`, depth + 1, out));
}

function pruneTree(node: MindmapNode, path: string, collapsed: Record<string, boolean>): IndexedNode {
  const key = node.id || path;
  const rawChildren = node.children ?? [];
  const isCollapsed = Boolean(collapsed[key]);
  return {
    key,
    label: node.label,
    note: node.note,
    color: node.color,
    hasChildren: rawChildren.length > 0,
    childCount: rawChildren.length,
    children: isCollapsed ? [] : rawChildren.map((child, idx) => pruneTree(child, `${key}.${idx}`, collapsed)),
  };
}

export interface MindmapAppProps {
  initialData?: MindmapData;
}

export const MindmapApp: React.FC<MindmapAppProps> = ({ initialData }) => {
  const data = useMemo(
    () =>
      normalizeMindmapData(
        initialData ??
          readKsData<MindmapData>(
            MINDMAP_SAMPLE,
            (r) => Boolean(r.root && typeof r.root === "object" && typeof (r.root as MindmapNode).label === "string"),
          ),
      ),
    [initialData],
  );

  const lang = useMemo(() => {
    const texts: Array<string | undefined> = [data.title, data.subtitle];
    collectMindmapTexts(data.root, texts);
    return resolveTemplateLang(data, texts);
  }, [data]);
  const ui = getTemplateUi(lang).mindmap;
  const displayTitle = data.title || ui.defaultTitle;

  const [collapsed, setCollapsed] = useState<Record<string, boolean>>(() => {
    const init: Record<string, boolean> = {};
    buildInitialCollapsed(data.root, "root", init);
    return init;
  });
  const [selectedKey, setSelectedKey] = useState<string>(() => data.root.id || "root");
  const [search, setSearch] = useState("");
  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState({ x: 60, y: 210 });
  const dragRef = useRef<{ startX: number; startY: number; origX: number; origY: number } | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);

  useEffect(() => {
    const svg = svgRef.current;
    if (!svg) return;
    const handleWheel = (e: WheelEvent) => {
      e.preventDefault();
      const delta = e.deltaY < 0 ? 0.1 : -0.1;
      setZoom((z) => Math.max(0.45, Math.min(2.2, Number((z + delta).toFixed(2)))));
    };
    svg.addEventListener("wheel", handleWheel, { passive: false });
    return () => {
      svg.removeEventListener("wheel", handleWheel);
    };
  }, []);

  useEffect(() => {
    const init: Record<string, boolean> = {};
    buildInitialCollapsed(data.root, "root", init);
    setCollapsed(init);
    setSelectedKey(data.root.id || "root");
    setZoom(1);
    setPan({ x: 60, y: 210 });
  }, [data]);

  const layout = useMemo(() => {
    const pruned = pruneTree(data.root, "root", collapsed);
    const rootHierarchy = hierarchy<IndexedNode>(pruned, (d) => d.children);
    const treeLayout = tree<IndexedNode>().nodeSize([58, 210]);
    const laidOut = treeLayout(rootHierarchy);

    const nodes = laidOut.descendants();
    const links = laidOut.links();
    let minY = -120;
    let maxY = 120;
    let maxX = 400;
    for (const n of nodes) {
      if (n.x < minY) minY = n.x;
      if (n.x > maxY) maxY = n.x;
      if (n.y > maxX) maxX = n.y;
    }

    return { nodes, links, minY, maxY, maxX };
  }, [data.root, collapsed]);

  const selectedNode = useMemo(
    () => layout.nodes.find((n) => n.data.key === selectedKey)?.data ?? layout.nodes[0]?.data,
    [layout.nodes, selectedKey],
  );

  const toggleNodeCollapse = (key: string) => {
    setCollapsed((prev) => ({ ...prev, [key]: !prev[key] }));
  };

  const handleCollapseDepth2 = () => {
    const next: Record<string, boolean> = {};
    collectCollapseDepth2(data.root, "root", 0, next);
    setCollapsed(next);
  };

  const query = search.trim().toLowerCase();

  return (
    <TemplateShell
      title={displayTitle}
      subtitle={data.subtitle}
      badge={ui.badge(layout.nodes.length)}
      lang={lang}
      actions={
        <>
          <button type="button" className="ks-btn" onClick={() => setCollapsed({})} data-testid="mm-expand-all">
            {ui.expandAll}
          </button>
          <button type="button" className="ks-btn" onClick={handleCollapseDepth2} data-testid="mm-collapse-l2">
            {ui.collapseL2}
          </button>
          <button type="button" className="ks-btn" onClick={() => setZoom((z) => Math.min(2.2, Number((z + 0.15).toFixed(2))))} data-testid="mm-zoom-in">
            ＋
          </button>
          <button type="button" className="ks-btn" onClick={() => setZoom((z) => Math.max(0.45, Number((z - 0.15).toFixed(2))))} data-testid="mm-zoom-out">
            －
          </button>
          <button
            type="button"
            className="ks-btn"
            onClick={() => {
              setZoom(1);
              setPan({ x: 60, y: 210 });
            }}
            data-testid="mm-zoom-reset"
          >
            {ui.resetView}
          </button>
        </>
      }
    >
      <div className="ks-card" style={{ marginBottom: "14px", display: "flex", gap: "10px", alignItems: "center", flexWrap: "wrap" }}>
        <input
          type="search"
          className="ks-input"
          style={{ flex: "1 1 240px" }}
          placeholder={ui.searchPlaceholder}
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          data-testid="mm-search"
        />
        <span className="ks-badge" data-testid="mm-zoom-label">
          {ui.zoomLabel(Math.round(zoom * 100))}
        </span>
      </div>

      <div className="ks-card" style={{ padding: "10px", marginBottom: "14px" }}>
        <svg
          ref={svgRef}
          viewBox="0 0 820 420"
          style={{
            width: "100%",
            height: "420px",
            borderRadius: "10px",
            background: "var(--ks-surface-muted)",
            border: "1px solid var(--ks-border)",
            cursor: "grab",
            touchAction: "none",
            userSelect: "none",
          }}
          onPointerDown={(e) => {
            dragRef.current = { startX: e.clientX, startY: e.clientY, origX: pan.x, origY: pan.y };
          }}
          onPointerMove={(e) => {
            const drag = dragRef.current;
            if (!drag) return;
            setPan({ x: drag.origX + (e.clientX - drag.startX), y: drag.origY + (e.clientY - drag.startY) });
          }}
          onPointerUp={() => {
            dragRef.current = null;
          }}
          onPointerLeave={() => {
            dragRef.current = null;
          }}
          data-testid="mm-svg"
        >
          <g transform={`translate(${pan.x}, ${pan.y}) scale(${zoom})`}>
            {layout.links.map((link, idx) => {
              const sx = link.source.y;
              const sy = link.source.x;
              const tx = link.target.y;
              const ty = link.target.x;
              const mx = (sx + tx) / 2;
              const pathD = `M${sx},${sy} C${mx},${sy} ${mx},${ty} ${tx},${ty}`;
              const color = resolveBranchColor(link.target, idx);
              return (
                <path
                  key={`${link.source.data.key}->${link.target.data.key}`}
                  d={pathD}
                  fill="none"
                  stroke={color}
                  strokeOpacity={0.55}
                  strokeWidth={2}
                />
              );
            })}

            {layout.nodes.map((node, idx) => {
              const x = node.y;
              const y = node.x;
              const isSelected = selectedKey === node.data.key;
              const isCollapsed = Boolean(collapsed[node.data.key]);
              const isMatch =
                query.length > 0 &&
                (node.data.label.toLowerCase().includes(query) ||
                  (node.data.note ?? "").toLowerCase().includes(query));
              const boxWidth = Math.min(
                192,
                Math.max(92, Math.ceil(estimateLabelPx(node.data.label)) + (node.data.hasChildren ? 38 : 26)),
              );
              const accent = resolveBranchColor(node, idx);

              return (
                <g
                  key={node.data.key}
                  transform={`translate(${x}, ${y})`}
                  onPointerDown={(e) => e.stopPropagation()}
                  onClick={() => setSelectedKey(node.data.key)}
                  style={{ cursor: "pointer" }}
                  data-testid={`mm-node-${node.data.key}`}
                >
                  <title>{node.data.label}</title>
                  <rect
                    x={-12}
                    y={-18}
                    width={boxWidth}
                    height={36}
                    rx={10}
                    fill={isSelected ? "var(--ks-accent-soft)" : "var(--ks-surface)"}
                    stroke={isSelected || isMatch ? "var(--ks-accent)" : accent}
                    strokeWidth={isSelected || isMatch ? 2.5 : 1.5}
                  />
                  <text x={8} y={4} fontSize="12.5" fontWeight={node.depth === 0 ? "700" : "600"} fill="var(--ks-text)">
                    {node.data.label}
                  </text>

                  {node.data.hasChildren ? (
                    <g
                      transform={`translate(${boxWidth - 10}, 0)`}
                      onClick={(e) => {
                        e.stopPropagation();
                        toggleNodeCollapse(node.data.key);
                      }}
                      data-testid={`mm-toggle-${node.data.key}`}
                    >
                      <circle r={10} fill="var(--ks-surface)" stroke="var(--ks-border-strong)" strokeWidth={1.4} />
                      <text x={0} y={4} textAnchor="middle" fontSize="12" fontWeight="700" fill="var(--ks-text)">
                        {isCollapsed ? `+` : "−"}
                      </text>
                    </g>
                  ) : null}
                </g>
              );
            })}
          </g>
        </svg>
      </div>

      {selectedNode ? (
        <section className="ks-card" data-testid="mm-inspector">
          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: "8px", flexWrap: "wrap" }}>
            <div style={{ display: "flex", alignItems: "center", gap: "8px" }}>
              <span className="ks-badge ks-badge-accent">{ui.selectedNodeBadge}</span>
              <strong>
                <MathText text={selectedNode.label} />
              </strong>
              {selectedNode.hasChildren ? <span className="ks-badge">{ui.branchCount(selectedNode.childCount)}</span> : null}
            </div>
            {selectedNode.hasChildren ? (
              <button
                type="button"
                className="ks-btn"
                onClick={() => toggleNodeCollapse(selectedNode.key)}
                data-testid="mm-inspector-toggle"
              >
                {collapsed[selectedNode.key] ? ui.expandChildren : ui.collapseChildren}
              </button>
            ) : null}
          </div>
          {selectedNode.note ? (
            <p className="ks-muted" style={{ margin: "8px 0 0" }}>
              <MathText text={selectedNode.note} />
            </p>
          ) : null}
        </section>
      ) : null}
    </TemplateShell>
  );
};
