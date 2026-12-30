import { useId, useMemo, useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { save } from "@tauri-apps/plugin-dialog";
import { CheckCircle2, Download, Network, Play, RotateCcw, ZoomIn, ZoomOut } from "lucide-react";
import { useTranslation } from "react-i18next";
import { EmptyState } from "@/components/common";
import { DocExcerpt } from "@/components/DocExcerpt";
import { mayContainMath } from "@/components/studyMath";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { useDocumentDark } from "@/lib/useDocumentDark";
import {
  api,
  type ExportMindmapResult,
  type KnowledgeGraphNode,
  type MasteryTier,
  type MindmapExportFormat,
} from "@/lib/ipc";
import { StageEvidence } from "@/features/practice/PracticeInsightCard";
import { cn } from "@/lib/utils";

export interface KnowledgeGraphViewProps {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  onPracticeKp?: (kpId: string) => void;
}

const LIGHT_TIER_COLORS: Record<
  MasteryTier,
  { fill: string; stroke: string; badgeClass: string }
> = {
  weak: {
    fill: "#fef2f2",
    stroke: "#ef4444",
    badgeClass: "border-destructive/40 bg-destructive/10 text-destructive",
  },
  learning: {
    fill: "#fffbeb",
    stroke: "#f59e0b",
    badgeClass: "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300",
  },
  mastered: {
    fill: "#ecfdf5",
    stroke: "#10b981",
    badgeClass: "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300",
  },
};

const DARK_TIER_COLORS: Record<
  MasteryTier,
  { fill: string; stroke: string; badgeClass: string }
> = {
  weak: {
    fill: "#3b151a",
    stroke: "#f87171",
    badgeClass: LIGHT_TIER_COLORS.weak.badgeClass,
  },
  learning: {
    fill: "#3b2810",
    stroke: "#fbbf24",
    badgeClass: LIGHT_TIER_COLORS.learning.badgeClass,
  },
  mastered: {
    fill: "#0f3328",
    stroke: "#34d399",
    badgeClass: LIGHT_TIER_COLORS.mastered.badgeClass,
  },
};

const MINDMAP_EXT: Record<MindmapExportFormat, string> = {
  markmap_html: "html",
  xmind: "xmind",
  opml: "opml",
};

interface PositionedNode {
  node: KnowledgeGraphNode;
  x: number;
  y: number;
  layer: number;
}

function truncateGraphNodeTitle(title: string, maxUnits = 20): string {
  const trimmed = title.trim();
  let units = 0;
  let out = "";
  for (const ch of trimmed) {
    const code = ch.codePointAt(0) ?? 0;
    const w = code > 0x2e7f ? 2 : 1;
    if (units + w > maxUnits) {
      return `${out}…`;
    }
    units += w;
    out += ch;
  }
  return trimmed;
}

export function KnowledgeGraphView({
  courseId,
  materialId,
  planId,
  onPracticeKp,
}: KnowledgeGraphViewProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const isDark = useDocumentDark();
  const tierColors = isDark ? DARK_TIER_COLORS : LIGHT_TIER_COLORS;
  const edgeStroke = isDark ? "#64748b" : "#94a3b8";
  const edgeHighlight = isDark ? "#818cf8" : "#4f46e5";
  const textPrimary = isDark ? "#f1f5f9" : "#0f172a";
  const textSecondary = isDark ? "#cbd5e1" : "#475569";

  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
  const [zoom, setZoom] = useState(1);
  const clipPrefix = useId().replace(/:/g, "");
  const [mindmapFormat, setMindmapFormat] = useState<MindmapExportFormat>("markmap_html");
  const [exportResult, setExportResult] = useState<ExportMindmapResult | null>(null);
  const [exportError, setExportError] = useState<string | null>(null);

  const graphQuery = useQuery({
    queryKey: [
      "knowledgeGraph",
      {
        courseId: courseId ?? null,
        planId: planId ?? null,
        materialId: materialId ?? null,
      },
    ],
    queryFn: () =>
      planId
        ? api.knowledgeGraphGet({ planId })
        : materialId
          ? api.knowledgeGraphGet({ materialId })
          : api.knowledgeGraphGet(courseId!),
    enabled: Boolean(courseId || planId || materialId),
  });

  const mindmapMutation = useMutation({
    mutationFn: async (fmt: MindmapExportFormat) => {
      const ext = MINDMAP_EXT[fmt];
      const selected = await save({
        defaultPath: `knowstar-mindmap.${ext}`,
        filters: [{ name: fmt.toUpperCase(), extensions: [ext] }],
      });
      if (!selected || typeof selected !== "string") {
        return null;
      }
      return api.exportMindmap(
        {
          courseId: courseId ?? null,
          materialId: materialId ?? null,
          planId: planId ?? null,
          format: fmt,
          outputPath: selected,
        },
        i18n.language,
      );
    },
    onMutate: () => {
      setExportError(null);
      setExportResult(null);
    },
    onSuccess: (res) => {
      if (res) setExportResult(res);
    },
    onError: (err) => setExportError(errorText(err)),
  });

  const graph = graphQuery.data;
  const nodes = useMemo(() => graph?.nodes ?? [], [graph]);
  const edges = useMemo(() => graph?.edges ?? [], [graph]);

  const layout = useMemo(() => {
    if (nodes.length === 0) {
      return {
        positions: [] as PositionedNode[],
        posById: new Map<string, PositionedNode>(),
        width: 640,
        height: 240,
      };
    }

    const prereqMap = new Map<string, string[]>();
    for (const e of edges) {
      const list = prereqMap.get(e.toId) ?? [];
      list.push(e.fromId);
      prereqMap.set(e.toId, list);
    }

    const memo = new Map<string, number>();
    const visiting = new Set<string>();
    const computeLayer = (id: string): number => {
      if (memo.has(id)) return memo.get(id)!;
      if (visiting.has(id)) return 0;
      visiting.add(id);
      const prereqs = prereqMap.get(id) ?? [];
      let maxDepth = 0;
      for (const p of prereqs) {
        maxDepth = Math.max(maxDepth, computeLayer(p) + 1);
      }
      visiting.delete(id);
      memo.set(id, maxDepth);
      return maxDepth;
    };

    const byLayer = new Map<number, KnowledgeGraphNode[]>();
    let maxLayer = 0;
    for (const n of nodes) {
      const layer = computeLayer(n.id);
      maxLayer = Math.max(maxLayer, layer);
      const bucket = byLayer.get(layer) ?? [];
      bucket.push(n);
      byLayer.set(layer, bucket);
    }

    const nodeW = 180;
    const nodeH = 60;
    const colGap = 64;
    const rowGap = 24;
    const padX = 28;
    const padY = 28;

    let maxRows = 1;
    for (const list of byLayer.values()) {
      maxRows = Math.max(maxRows, list.length);
    }

    const positions: PositionedNode[] = [];
    const posById = new Map<string, PositionedNode>();
    for (let layer = 0; layer <= maxLayer; layer++) {
      const bucket = byLayer.get(layer) ?? [];
      for (let r = 0; r < bucket.length; r++) {
        const node = bucket[r];
        const x = padX + layer * (nodeW + colGap);
        const y = padY + r * (nodeH + rowGap);
        const item = { node, x, y, layer };
        positions.push(item);
        posById.set(node.id, item);
      }
    }

    const width = Math.max(640, padX * 2 + (maxLayer + 1) * nodeW + maxLayer * colGap);
    const height = Math.max(240, padY * 2 + maxRows * nodeH + Math.max(0, maxRows - 1) * rowGap);
    return { positions, posById, width, height };
  }, [edges, nodes]);

  const selectedNode = useMemo(
    () => nodes.find((n) => n.id === selectedNodeId) ?? nodes[0] ?? null,
    [nodes, selectedNodeId],
  );

  const selectedPrereqs = useMemo(() => {
    if (!selectedNode) return [];
    const ids = new Set(edges.filter((e) => e.toId === selectedNode.id).map((e) => e.fromId));
    return nodes.filter((n) => ids.has(n.id));
  }, [edges, nodes, selectedNode]);

  const selectedDependents = useMemo(() => {
    if (!selectedNode) return [];
    const ids = new Set(edges.filter((e) => e.fromId === selectedNode.id).map((e) => e.toId));
    return nodes.filter((n) => ids.has(n.id));
  }, [edges, nodes, selectedNode]);

  return (
    <div className="space-y-4" data-testid="knowledge-graph-view">
      {/* Mindmap Export & Zoom Bar */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h3 className="text-base font-semibold">{t("review.graph.title")}</h3>
          <p className="text-xs text-muted-foreground">{t("review.graph.desc")}</p>
        </div>

        <div className="flex flex-wrap items-center gap-2" data-testid="kg-mindmap-export">
          <Select
            aria-label={t("review.graph.mindmapTitle")}
            value={mindmapFormat}
            onChange={(e) => setMindmapFormat(e.target.value as MindmapExportFormat)}
            className="h-8 w-auto text-xs"
          >
            <option value="markmap_html">{t("review.graph.mindmapFormats.markmap_html")}</option>
            <option value="xmind">{t("review.graph.mindmapFormats.xmind")}</option>
            <option value="opml">{t("review.graph.mindmapFormats.opml")}</option>
          </Select>

          <Button
            type="button"
            size="sm"
            variant="outline"
            data-testid="kg-mindmap-export-btn"
            disabled={mindmapMutation.isPending || (!courseId && !materialId && !planId)}
            onClick={() => mindmapMutation.mutate(mindmapFormat)}
          >
            <Download className="size-3.5" />
            {mindmapMutation.isPending
              ? t("review.graph.mindmapExporting")
              : t("review.graph.mindmapExport")}
          </Button>
        </div>
      </div>

      {exportError && (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
        >
          {exportError}
        </div>
      )}

      {exportResult && (
        <div
          data-testid="kg-mindmap-export-success"
          className="space-y-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-2.5 text-xs text-emerald-700 dark:text-emerald-300"
        >
          <div className="flex items-center gap-1.5 font-medium">
            <CheckCircle2 className="size-4 shrink-0" />
            <span>{t("review.graph.mindmapSuccess", { count: exportResult.nodeCount })}</span>
          </div>
          <code className="ks-glass-surface block break-all rounded border px-2 py-1 text-[11px] text-foreground">
            {exportResult.outputPath}
          </code>
        </div>
      )}

      {/* Legend & Zoom Controls */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2 text-xs">
          {(["weak", "learning", "mastered"] as const).map((tier) => (
            <Badge key={tier} className={tierColors[tier].badgeClass}>
              {tier === "mastered" ? "≥78%" : t(`review.graph.tiers.${tier}`)}
            </Badge>
          ))}
        </div>
        <div className="flex items-center gap-1">
          <Button
            type="button"
            size="sm"
            variant="ghost"
            aria-label={t("review.graph.zoomOut")}
            onClick={() => setZoom((z) => Math.max(0.6, Number((z - 0.15).toFixed(2))))}
          >
            <ZoomOut className="size-3.5" />
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            aria-label={t("review.graph.zoomReset")}
            onClick={() => setZoom(1)}
          >
            <RotateCcw className="size-3.5" />
          </Button>
          <Button
            type="button"
            size="sm"
            variant="ghost"
            aria-label={t("review.graph.zoomIn")}
            onClick={() => setZoom((z) => Math.min(2.0, Number((z + 0.15).toFixed(2))))}
          >
            <ZoomIn className="size-3.5" />
          </Button>
        </div>
      </div>

      {!courseId && !planId && !materialId ? (
        <EmptyState
          icon={Network}
          title={t("review.graph.empty")}
          description={t("review.graph.emptyDesc")}
        />
      ) : graphQuery.isLoading ? (
        <div className="py-10 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
      ) : graphQuery.error ? (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive"
        >
          {errorText(graphQuery.error)}
        </div>
      ) : nodes.length === 0 ? (
        <EmptyState
          icon={Network}
          title={t("review.graph.empty")}
          description={t("review.graph.emptyDesc")}
        />
      ) : (
        <div className="grid gap-4 @min-[860px]/review:grid-cols-3">
          <div className="ks-glass-chrome overflow-auto rounded-2xl border p-3 @min-[860px]/review:col-span-2">
            <svg
              width={Math.round(layout.width * zoom)}
              height={Math.round(layout.height * zoom)}
              viewBox={`0 0 ${layout.width} ${layout.height}`}
              className="block"
            >
              <defs>
                <marker
                  id="ks-kg-arrow"
                  markerWidth="8"
                  markerHeight="8"
                  refX="7"
                  refY="4"
                  orient="auto"
                >
                  <path d="M 0 1 L 7 4 L 0 7 z" fill={edgeStroke} />
                </marker>
                {layout.positions.map(({ node, x, y }, idx) => (
                  <clipPath key={node.id} id={`ks-kg-clip-${clipPrefix}-${idx}`}>
                    <rect x={x + 8} y={y + 4} width={164} height={52} rx={6} />
                  </clipPath>
                ))}
              </defs>

              {edges.map((edge) => {
                const from = layout.posById.get(edge.fromId);
                const to = layout.posById.get(edge.toId);
                if (!from || !to) return null;
                const x1 = from.x + 180;
                const y1 = from.y + 30;
                const x2 = to.x;
                const y2 = to.y + 30;
                const mx = (x1 + x2) / 2;
                const highlighted =
                  selectedNode && (edge.fromId === selectedNode.id || edge.toId === selectedNode.id);
                return (
                  <path
                    key={`${edge.fromId}-${edge.toId}`}
                    d={`M ${x1} ${y1} C ${mx} ${y1}, ${mx} ${y2}, ${x2} ${y2}`}
                    fill="none"
                    stroke={highlighted ? edgeHighlight : edgeStroke}
                    strokeWidth={highlighted ? 2.2 : 1.5}
                    markerEnd="url(#ks-kg-arrow)"
                  />
                );
              })}

              {layout.positions.map(({ node, x, y }, idx) => {
                const palette = tierColors[node.tier] ?? tierColors.weak;
                const isSelected = selectedNode?.id === node.id;
                const pct = Math.round(node.masteryScore * 100);
                const label = truncateGraphNodeTitle(node.title, 20);
                const clipId = `ks-kg-clip-${clipPrefix}-${idx}`;
                return (
                  <g
                    key={node.id}
                    role="button"
                    tabIndex={0}
                    data-testid={`kg-node-${node.id}`}
                    data-tier={node.tier}
                    onClick={() => setSelectedNodeId(node.id)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        setSelectedNodeId(node.id);
                      }
                    }}
                    className="cursor-pointer focus:outline-none"
                  >
                    <title>{node.title}</title>
                    <rect
                      x={x}
                      y={y}
                      width={180}
                      height={60}
                      rx={10}
                      fill={palette.fill}
                      stroke={palette.stroke}
                      strokeWidth={isSelected ? 3 : 1.5}
                    />
                    <g clipPath={`url(#${clipId})`}>
                      {mayContainMath(node.title) ? (
                        <foreignObject x={x + 12} y={y + 4} width={156} height={29} pointerEvents="none">
                          <div className="truncate text-[13px] font-semibold leading-[29px]" style={{ color: textPrimary }}>
                            <DocExcerpt text={node.title} />
                          </div>
                        </foreignObject>
                      ) : (
                        <text x={x + 12} y={y + 24} fontSize={13} fontWeight={600} fill={textPrimary}>
                          {label}
                        </text>
                      )}
                      <text x={x + 12} y={y + 44} fontSize={11} fill={textSecondary}>
                        {t("review.graph.masteryPct", { pct })}
                      </text>
                    </g>
                  </g>
                );
              })}
            </svg>
          </div>

          {selectedNode && (
            <Card data-testid="kg-node-detail">
              <CardHeader className="pb-3">
                <div className="flex items-start justify-between gap-2">
                  <CardTitle className="min-w-0 overflow-x-auto py-1 text-base"><DocExcerpt text={selectedNode.title} /></CardTitle>
                  <Badge className={tierColors[selectedNode.tier].badgeClass}>
                    {selectedNode.tier === "mastered" ? "≥78%" : t(`review.graph.tiers.${selectedNode.tier}`)}
                  </Badge>
                </div>
                <CardDescription>
                  {t("review.graph.masteryPct", {
                    pct: Math.round(selectedNode.masteryScore * 100),
                  })}
                </CardDescription>
              </CardHeader>
              <CardContent className="space-y-3 text-xs">
                <StageEvidence
                  nodes={nodes}
                  target={selectedNode}
                  courseId={courseId || graph?.courseId}
                  materialId={materialId}
                  planId={planId}
                />
                {selectedNode.summary && (
                  <p className="overflow-x-auto py-1 leading-5 text-muted-foreground"><DocExcerpt text={selectedNode.summary} /></p>
                )}

                <div className="flex flex-wrap gap-1.5">
                  <Badge className="bg-muted">
                    {t("review.graph.attemptsCount", { count: selectedNode.attemptCount })}
                  </Badge>
                  <Badge className="bg-muted">
                    {t("review.graph.openMistakes", { count: selectedNode.openMistakeCount })}
                  </Badge>
                  <Badge className="bg-muted">
                    {t("review.graph.dueCards", { count: selectedNode.dueCardCount })}
                  </Badge>
                </div>

                {selectedPrereqs.length > 0 && (
                  <div className="space-y-1">
                    <div className="font-medium text-muted-foreground">
                      {t("review.graph.prereqs")}
                    </div>
                    <div className="flex flex-wrap gap-1">
                      {selectedPrereqs.map((p) => (
                        <button
                          key={p.id}
                          type="button"
                          onClick={() => setSelectedNodeId(p.id)}
                          className={cn(
                            "rounded-full border border-border px-2 py-0.5 text-[11px] hover:border-primary",
                          )}
                        >
                          <DocExcerpt text={p.title} />
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                {selectedDependents.length > 0 && (
                  <div className="space-y-1">
                    <div className="font-medium text-muted-foreground">
                      {t("review.graph.dependents")}
                    </div>
                    <div className="flex flex-wrap gap-1">
                      {selectedDependents.map((d) => (
                        <button
                          key={d.id}
                          type="button"
                          onClick={() => setSelectedNodeId(d.id)}
                          className="rounded-full border border-border px-2 py-0.5 text-[11px] hover:border-primary"
                        >
                          <DocExcerpt text={d.title} />
                        </button>
                      ))}
                    </div>
                  </div>
                )}

                {onPracticeKp && (
                  <Button
                    type="button"
                    size="sm"
                    data-testid="kg-practice-kp-btn"
                    onClick={() => onPracticeKp(selectedNode.id)}
                  >
                    <Play className="size-3.5" />
                    {t("review.graph.practiceKp")}
                  </Button>
                )}
              </CardContent>
            </Card>
          )}
        </div>
      )}
    </div>
  );
}
