import { useId, useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  BookmarkPlus,
  BookOpen,
  Download,
  ExternalLink,
  Loader2,
  Network,
  RefreshCw,
  RotateCcw,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router";
import { EmptyState } from "@/components/common";
import { Button } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input, Label, Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { openExternalPaperUrl } from "@/lib/external";
import {
  api,
  type CitationEdgeKind,
  type CitationGraphNode,
  type CitationGraphNodeStatus,
  type PaperIngestEvent,
  type PaperListResponse,
  type PaperView,
} from "@/lib/ipc";
import {
  buildResearchProjectUrl,
  invalidateResearchCitationGraphMutation,
} from "@/lib/researchCacheSync";
import { formatPaperByline, sanitizeHttpPaperUrl } from "@/lib/researchFormatters";
import { useDocumentDark } from "@/lib/useDocumentDark";

export interface CitationGraphViewProps {
  projectId?: string | null;
  paperId?: string | null;
  papers?: PaperView[];
}

const NODE_WIDTH = 200;
const NODE_HEIGHT = 64;

export function computeCitationEdgePath(
  from: { x: number; y: number; layer: number },
  to: { x: number; y: number; layer: number },
): string {
  const y1 = from.y + NODE_HEIGHT / 2;
  const y2 = to.y + NODE_HEIGHT / 2;
  if (from.x < to.x) {
    const x1 = from.x + NODE_WIDTH;
    const x2 = to.x;
    const mx = (x1 + x2) / 2;
    return `M ${x1} ${y1} C ${mx} ${y1}, ${mx} ${y2}, ${x2} ${y2}`;
  }
  if (from.x > to.x) {
    const x1 = from.x;
    const x2 = to.x + NODE_WIDTH;
    const mx = (x1 + x2) / 2;
    return `M ${x1} ${y1} C ${mx} ${y1}, ${mx} ${y2}, ${x2} ${y2}`;
  }
  const x1 = from.x + NODE_WIDTH;
  const x2 = to.x + NODE_WIDTH;
  const arcOffset = Math.min(72, Math.max(32, Math.abs(y2 - y1) * 0.35));
  const cx = x1 + arcOffset;
  return `M ${x1} ${from.y + 22} C ${cx} ${from.y + 22}, ${cx} ${to.y + 42}, ${x2} ${to.y + 42}`;
}

export function truncateSvgNodeTitle(title: string, maxUnits = 24): string {
  let units = 0;
  let out = "";
  for (const ch of title) {
    const code = ch.codePointAt(0) ?? 0;
    const isWide =
      (code >= 0x1100 && code <= 0x115f) ||
      (code >= 0x2e80 && code <= 0xa4cf) ||
      (code >= 0xac00 && code <= 0xd7a3) ||
      (code >= 0xf900 && code <= 0xfaff) ||
      (code >= 0xfe10 && code <= 0xfe6f) ||
      (code >= 0xff00 && code <= 0xff60) ||
      (code >= 0xffe0 && code <= 0xffe6);
    const w = isWide ? 2 : 1;
    if (units + w > maxUnits) {
      return `${out}…`;
    }
    units += w;
    out += ch;
  }
  return out;
}

const LIGHT_STATUS_COLORS: Record<
  CitationGraphNodeStatus,
  { fill: string; stroke: string; badgeClass: string }
> = {
  finished: {
    fill: "#ecfdf5",
    stroke: "#10b981",
    badgeClass: "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300",
  },
  in_library_pdf: {
    fill: "#eff6ff",
    stroke: "#3b82f6",
    badgeClass: "border-blue-500/40 bg-blue-500/10 text-blue-700 dark:text-blue-300",
  },
  metadata_only: {
    fill: "#fffbeb",
    stroke: "#f59e0b",
    badgeClass: "border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300",
  },
  recommended: {
    fill: "#f5f3ff",
    stroke: "#8b5cf6",
    badgeClass: "border-violet-500/40 bg-violet-500/10 text-violet-700 dark:text-violet-300",
  },
};

const DARK_STATUS_COLORS: Record<
  CitationGraphNodeStatus,
  { fill: string; stroke: string; badgeClass: string }
> = {
  finished: {
    fill: "#0f3328",
    stroke: "#34d399",
    badgeClass: LIGHT_STATUS_COLORS.finished.badgeClass,
  },
  in_library_pdf: {
    fill: "#172554",
    stroke: "#60a5fa",
    badgeClass: LIGHT_STATUS_COLORS.in_library_pdf.badgeClass,
  },
  metadata_only: {
    fill: "#3b2810",
    stroke: "#fbbf24",
    badgeClass: LIGHT_STATUS_COLORS.metadata_only.badgeClass,
  },
  recommended: {
    fill: "#2e1065",
    stroke: "#a78bfa",
    badgeClass: LIGHT_STATUS_COLORS.recommended.badgeClass,
  },
};

interface PositionedNode {
  node: CitationGraphNode;
  x: number;
  y: number;
  layer: number;
}

export function CitationGraphView({ projectId, paperId, papers }: CitationGraphViewProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const isDark = useDocumentDark();
  const clipPrefix = useId().replace(/[^a-zA-Z0-9_-]/g, "_");

  const statusColors = isDark ? DARK_STATUS_COLORS : LIGHT_STATUS_COLORS;
  const edgeStroke = isDark ? "#64748b" : "#94a3b8";
  const edgeHighlight = isDark ? "#818cf8" : "#4f46e5";
  const textPrimary = isDark ? "#f1f5f9" : "#0f172a";
  const textSecondary = isDark ? "#cbd5e1" : "#475569";

  const [selectedNodeId, setSelectedNodeId] = useState<string | null>(null);
  const [zoom, setZoom] = useState(1);
  const [yearMin, setYearMin] = useState("");
  const [yearMax, setYearMax] = useState("");
  const [minCitations, setMinCitations] = useState("");
  const [hopFilter, setHopFilter] = useState<"all" | "1">("all");
  const [edgeKindFilter, setEdgeKindFilter] = useState<"all" | CitationEdgeKind>("all");
  const [actionError, setActionError] = useState<string | null>(null);
  const [ingestProgress, setIngestProgress] = useState<string | null>(null);

  const graphQuery = useQuery({
    queryKey: ["citationGraph", { projectId: projectId ?? null, paperId: paperId ?? null }],
    queryFn: () =>
      api.researchCitationGraphGet({
        projectId: projectId ?? null,
        paperId: paperId ?? null,
      }),
    enabled: Boolean(projectId || paperId),
  });

  const fetchMutation = useMutation({
    mutationFn: () =>
      api.researchCitationGraphFetch({
        projectId: projectId ?? null,
        paperId: paperId ?? null,
        forceRefresh: true,
      }),
    onMutate: () => setActionError(null),
    onSuccess: (data) => {
      qc.setQueryData(
        ["citationGraph", { projectId: projectId ?? null, paperId: paperId ?? null }],
        data,
      );
      void qc.invalidateQueries({ queryKey: ["citationGraph"], refetchType: "none" });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const bookmarkMutation = useMutation({
    mutationFn: async (node: CitationGraphNode) => {
      const safePdfUrl = sanitizeHttpPaperUrl(node.pdfUrl);
      const created = await api.researchPaperCreate({
        projectId: projectId ?? null,
        role: "related",
        title: node.title,
        authors: node.authors,
        abstractText: node.abstractText,
        year: node.year,
        doi: node.doi,
        arxivId: node.arxivId,
        url: sanitizeHttpPaperUrl(node.url),
        pdfUrl: safePdfUrl,
        isOpenAccess: Boolean(safePdfUrl),
        citationCount: node.citationCount,
      });
      return created;
    },
    onMutate: () => setActionError(null),
    onSuccess: async (created) => {
      await invalidateResearchCitationGraphMutation(qc, {
        projectId,
        paperId: created.id,
        paperAddedOrIngested: true,
      });
    },
    onError: (err) => setActionError(errorText(err)),
  });

  const ingestRecommendedMutation = useMutation({
    mutationFn: async (node: CitationGraphNode) => {
      const safePdfUrl = sanitizeHttpPaperUrl(node.pdfUrl);
      let targetPaperId = node.paperId;
      if (!targetPaperId) {
        const created = await api.researchPaperCreate({
          projectId: projectId ?? null,
          role: "related",
          title: node.title,
          authors: node.authors,
          abstractText: node.abstractText,
          year: node.year,
          doi: node.doi,
          arxivId: node.arxivId,
          url: sanitizeHttpPaperUrl(node.url),
          pdfUrl: safePdfUrl,
          isOpenAccess: Boolean(safePdfUrl),
          citationCount: node.citationCount,
        });
        targetPaperId = created.id;
      }
      return api.researchPaperIngestPdf(
        { paperId: targetPaperId, pdfUrl: safePdfUrl },
        (ev: PaperIngestEvent) => {
          if (ev.type === "downloading") {
            if (ev.totalBytes && ev.totalBytes > 0) {
              const pct = Math.min(100, Math.round((ev.bytesReceived / ev.totalBytes) * 100));
              setIngestProgress(t("research.search.downloadingProgress", { pct }));
            } else {
              setIngestProgress(
                t("research.search.downloadingBytes", {
                  kb: Math.max(1, Math.round(ev.bytesReceived / 1024)),
                }),
              );
            }
          } else if (ev.type === "importing") {
            setIngestProgress(
              t("research.search.importingStage", {
                stage: ev.stage,
                done: ev.done,
                total: ev.total,
              }),
            );
          }
        },
      );
    },
    onMutate: () => {
      setActionError(null);
      setIngestProgress(null);
    },
    onSuccess: async (ingested) => {
      setIngestProgress(null);
      await invalidateResearchCitationGraphMutation(qc, {
        projectId,
        paperId: ingested.id,
        paperAddedOrIngested: true,
        includeMaterials: true,
      });
    },
    onError: (err) => {
      setIngestProgress(null);
      setActionError(errorText(err));
    },
  });

  const rawGraph = graphQuery.data;
  const { visibleNodes, visibleEdges } = useMemo(() => {
    const allNodes = rawGraph?.nodes ?? [];
    const allEdges = rawGraph?.edges ?? [];

    const yMin = yearMin.trim() ? Number.parseInt(yearMin.trim(), 10) : null;
    const yMax = yearMax.trim() ? Number.parseInt(yearMax.trim(), 10) : null;
    const cMin = minCitations.trim() ? Number.parseInt(minCitations.trim(), 10) : null;

    const filteredEdges =
      edgeKindFilter === "all"
        ? allEdges
        : allEdges.filter((e) => e.edgeKind === edgeKindFilter);

    const edgeConnectedNodeIds = new Set<string>();
    if (edgeKindFilter !== "all") {
      for (const e of filteredEdges) {
        edgeConnectedNodeIds.add(e.sourceNodeId);
        edgeConnectedNodeIds.add(e.targetNodeId);
      }
    }

    const filteredNodes = allNodes.filter((n) => {
      if (hopFilter === "1" && n.hop > 1) return false;
      if (n.hop > 0) {
        if (yMin !== null && !Number.isNaN(yMin) && (n.year === null || n.year < yMin)) {
          return false;
        }
        if (yMax !== null && !Number.isNaN(yMax) && (n.year === null || n.year > yMax)) {
          return false;
        }
        if (cMin !== null && !Number.isNaN(cMin) && n.citationCount < cMin) {
          return false;
        }
        if (edgeKindFilter !== "all" && !edgeConnectedNodeIds.has(n.nodeId)) {
          return false;
        }
      }
      return true;
    });

    const nodeSet = new Set(filteredNodes.map((n) => n.nodeId));
    const finalEdges = filteredEdges.filter(
      (e) => nodeSet.has(e.sourceNodeId) && nodeSet.has(e.targetNodeId),
    );
    return { visibleNodes: filteredNodes, visibleEdges: finalEdges };
  }, [edgeKindFilter, hopFilter, minCitations, rawGraph, yearMax, yearMin]);

  const layout = useMemo(() => {
    if (visibleNodes.length === 0) {
      return {
        positions: [] as PositionedNode[],
        posById: new Map<string, PositionedNode>(),
        width: 680,
        height: 260,
      };
    }

    const byLayer = new Map<number, CitationGraphNode[]>();
    const minHop = Math.min(...visibleNodes.map((n) => n.hop));
    let maxLayer = 0;
    for (const n of visibleNodes) {
      const layer = Math.max(0, n.hop - minHop);
      maxLayer = Math.max(maxLayer, layer);
      const bucket = byLayer.get(layer) ?? [];
      bucket.push(n);
      byLayer.set(layer, bucket);
    }

    const nodeW = 200;
    const nodeH = 64;
    const colGap = 72;
    const rowGap = 22;
    const padX = 28;
    const padY = 28;

    let maxRows = 1;
    for (const bucket of byLayer.values()) {
      maxRows = Math.max(maxRows, bucket.length);
    }

    const positions: PositionedNode[] = [];
    const posById = new Map<string, PositionedNode>();
    for (let layer = 0; layer <= maxLayer; layer += 1) {
      const bucket = byLayer.get(layer) ?? [];
      for (let r = 0; r < bucket.length; r += 1) {
        const node = bucket[r];
        const x = padX + layer * (nodeW + colGap);
        const y = padY + r * (nodeH + rowGap);
        const item = { node, x, y, layer };
        positions.push(item);
        posById.set(node.nodeId, item);
      }
    }

    const width = Math.max(680, padX * 2 + 48 + (maxLayer + 1) * nodeW + maxLayer * colGap);
    const height = Math.max(260, padY * 2 + maxRows * nodeH + Math.max(0, maxRows - 1) * rowGap);
    return { positions, posById, width, height };
  }, [visibleNodes]);

  const selectedNode = useMemo(
    () =>
      visibleNodes.find((n) => n.nodeId === selectedNodeId) ??
      visibleNodes.find((n) => n.status === "recommended") ??
      visibleNodes[0] ??
      null,
    [selectedNodeId, visibleNodes],
  );

  const paperById = useMemo(() => {
    const map = new Map<string, PaperView>();
    for (const p of papers ?? []) {
      map.set(p.id, p);
    }
    const cachedLists = qc.getQueriesData<PaperListResponse>({ queryKey: ["researchPapers"] });
    for (const [, list] of cachedLists) {
      for (const p of list?.items ?? []) {
        if (!map.has(p.id)) map.set(p.id, p);
      }
    }
    return map;
  }, [papers, qc]);

  const selectedPaperQuery = useQuery({
    queryKey: ["researchPaper", selectedNode?.paperId ?? null],
    queryFn: () => api.researchPaperGet(selectedNode!.paperId!),
    enabled: Boolean(
      selectedNode?.paperId &&
        selectedNode.status !== "recommended" &&
        !paperById.has(selectedNode.paperId),
    ),
    retry: false,
  });

  const selectedLibraryPaper = useMemo(() => {
    if (!selectedNode?.paperId || selectedNode.status === "recommended") return null;
    return paperById.get(selectedNode.paperId) ?? selectedPaperQuery.data ?? null;
  }, [paperById, selectedNode, selectedPaperQuery.data]);

  const handleLocateOrOpenNode = (node: CitationGraphNode) => {
    if (!node.paperId || node.status === "recommended") return;
    const known =
      paperById.get(node.paperId) ??
      (selectedLibraryPaper?.id === node.paperId ? selectedLibraryPaper : null);
    if (known?.materialId) {
      navigate(`/reader/${known.materialId}`);
      return;
    }
    const params = new URLSearchParams({
      tab: "library",
      paperId: node.paperId,
    });
    if (node.title.trim()) {
      params.set("search", node.title.trim());
    }
    navigate(`/research?${params.toString()}`);
  };

  const dateFmt = useMemo(
    () =>
      new Intl.DateTimeFormat(i18n.language, {
        dateStyle: "medium",
        timeStyle: "short",
      }),
    [i18n.language],
  );

  return (
    <div className="space-y-4" data-testid="citation-graph-view">
      {/* Header & Refresh */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h3 className="text-base font-semibold">{t("research.graph.title")}</h3>
          <p className="text-xs text-muted-foreground">{t("research.graph.desc")}</p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          {rawGraph?.cachedAt ? (
            <span className="text-xs text-muted-foreground" data-testid="citation-graph-cached-at">
              {t("research.graph.cachedAt", {
                time: dateFmt.format(new Date(rawGraph.cachedAt)),
              })}
            </span>
          ) : null}
          <Button
            type="button"
            size="sm"
            data-testid="citation-graph-fetch-btn"
            disabled={fetchMutation.isPending || (!projectId && !paperId)}
            onClick={() => fetchMutation.mutate()}
          >
            {fetchMutation.isPending ? (
              <Loader2 className="size-3.5 animate-spin" />
            ) : (
              <RefreshCw className="size-3.5" />
            )}
            {fetchMutation.isPending
              ? t("research.graph.fetching")
              : t("research.graph.fetchBtn")}
          </Button>
        </div>
      </div>

      {/* Filters & Legend */}
      <div className="ks-glass-surface flex flex-wrap items-end justify-between gap-3 rounded-2xl border border-[var(--ks-glass-border)] p-3 text-xs">
        <div className="flex flex-wrap items-end gap-2.5">
          <div className="space-y-1">
            <Label className="text-[11px]">{t("research.graph.yearMin")}</Label>
            <Input
              type="number"
              data-testid="citation-graph-year-min"
              value={yearMin}
              onChange={(e) => setYearMin(e.target.value)}
              placeholder="2018"
              className="h-8 w-24 text-xs"
            />
          </div>
          <div className="space-y-1">
            <Label className="text-[11px]">{t("research.graph.yearMax")}</Label>
            <Input
              type="number"
              data-testid="citation-graph-year-max"
              value={yearMax}
              onChange={(e) => setYearMax(e.target.value)}
              placeholder="2026"
              className="h-8 w-24 text-xs"
            />
          </div>
          <div className="space-y-1">
            <Label className="text-[11px]">{t("research.graph.minCitations")}</Label>
            <Input
              type="number"
              min={0}
              data-testid="citation-graph-min-citations"
              value={minCitations}
              onChange={(e) => setMinCitations(e.target.value)}
              placeholder="0"
              className="h-8 w-24 text-xs"
            />
          </div>
          <Select
            data-testid="citation-graph-hop-filter"
            value={hopFilter}
            onChange={(e) => setHopFilter(e.target.value as "all" | "1")}
            className="h-8 w-32 text-xs"
          >
            <option value="all">{t("research.graph.hops.all")}</option>
            <option value="1">{t("research.graph.hops.one")}</option>
          </Select>
          <Select
            data-testid="citation-graph-edge-filter"
            value={edgeKindFilter}
            onChange={(e) => setEdgeKindFilter(e.target.value as "all" | CitationEdgeKind)}
            className="h-8 w-36 text-xs"
          >
            <option value="all">{t("research.graph.edgeKinds.all")}</option>
            <option value="cites">{t("research.graph.edgeKinds.cites")}</option>
            <option value="cited_by">{t("research.graph.edgeKinds.cited_by")}</option>
          </Select>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <div className="flex flex-wrap items-center gap-1.5">
            {(["finished", "in_library_pdf", "metadata_only", "recommended"] as const).map(
              (st) => (
                <Badge key={st} className={statusColors[st].badgeClass}>
                  {t(`research.graph.statuses.${st}`)}
                </Badge>
              ),
            )}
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
      </div>

      {actionError && (
        <div
          role="alert"
          data-testid="citation-graph-error"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
        >
          {actionError}
        </div>
      )}

      {ingestProgress && (
        <div className="flex items-center gap-2 rounded-lg border border-primary/30 bg-primary/5 px-3 py-2 text-xs text-primary">
          <Loader2 className="size-3.5 animate-spin" />
          <span>{ingestProgress}</span>
        </div>
      )}

      {graphQuery.isLoading ? (
        <div className="py-10 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
      ) : graphQuery.error ? (
        <div
          role="alert"
          className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive"
        >
          {errorText(graphQuery.error)}
        </div>
      ) : visibleNodes.length === 0 ? (
        <EmptyState
          icon={Network}
          title={t("research.graph.empty")}
          description={t("research.graph.emptyDesc")}
        />
      ) : (
        <div className="grid gap-4 lg:grid-cols-3">
          <div className="ks-glass-chrome overflow-auto rounded-2xl border border-[var(--ks-glass-border)] p-3 lg:col-span-2">
            <svg
              width={Math.round(layout.width * zoom)}
              height={Math.round(layout.height * zoom)}
              viewBox={`0 0 ${layout.width} ${layout.height}`}
              className="block min-w-full"
              data-testid="citation-graph-svg"
            >
              <defs>
                <marker
                  id="ks-cg-arrow"
                  markerWidth="8"
                  markerHeight="8"
                  refX="7"
                  refY="4"
                  orient="auto"
                >
                  <path d="M 0 1 L 7 4 L 0 7 z" fill={edgeStroke} />
                </marker>
                {layout.positions.map(({ x, y }, idx) => (
                  <clipPath key={idx} id={`${clipPrefix}_node_clip_${idx}`}>
                    <rect x={x + 10} y={y + 6} width={NODE_WIDTH - 20} height={NODE_HEIGHT - 12} rx={6} />
                  </clipPath>
                ))}
              </defs>

              {visibleEdges.map((edge) => {
                const from = layout.posById.get(edge.sourceNodeId);
                const to = layout.posById.get(edge.targetNodeId);
                if (!from || !to) return null;
                const d = computeCitationEdgePath(from, to);
                const highlighted =
                  selectedNode &&
                  (edge.sourceNodeId === selectedNode.nodeId ||
                    edge.targetNodeId === selectedNode.nodeId);
                return (
                  <path
                    key={edge.id}
                    data-testid={`cg-edge-${edge.id}`}
                    d={d}
                    fill="none"
                    stroke={highlighted ? edgeHighlight : edgeStroke}
                    strokeWidth={highlighted ? 2.2 : 1.4}
                    strokeDasharray={edge.edgeKind === "cited_by" ? "4 3" : undefined}
                    markerEnd="url(#ks-cg-arrow)"
                  />
                );
              })}

              {layout.positions.map(({ node, x, y }, idx) => {
                const palette = statusColors[node.status] ?? statusColors.recommended;
                const isSelected = selectedNode?.nodeId === node.nodeId;
                const label = truncateSvgNodeTitle(node.title, 24);
                const sub = `${node.year ?? "—"} · ${t("research.search.citationsCount", {
                  count: node.citationCount,
                })}`;
                const clipId = `${clipPrefix}_node_clip_${idx}`;
                return (
                  <g
                    key={node.nodeId}
                    role="button"
                    tabIndex={0}
                    data-testid={`cg-node-${node.nodeId}`}
                    data-status={node.status}
                    onClick={() => setSelectedNodeId(node.nodeId)}
                    onDoubleClick={() => handleLocateOrOpenNode(node)}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        setSelectedNodeId(node.nodeId);
                      }
                    }}
                    className="cursor-pointer focus:outline-none"
                  >
                    <title>{node.title}</title>
                    <rect
                      x={x}
                      y={y}
                      width={NODE_WIDTH}
                      height={NODE_HEIGHT}
                      rx={10}
                      fill={palette.fill}
                      stroke={palette.stroke}
                      strokeWidth={isSelected ? 3 : 1.5}
                    />
                    <g clipPath={`url(#${clipId})`}>
                      <text x={x + 12} y={y + 26} fontSize={13} fontWeight={600} fill={textPrimary}>
                        {label}
                      </text>
                      <text x={x + 12} y={y + 46} fontSize={11} fill={textSecondary}>
                        {sub}
                      </text>
                    </g>
                  </g>
                );
              })}
            </svg>
          </div>

          {selectedNode && (
            <Card data-testid="citation-graph-node-detail">
              <CardHeader className="pb-3">
                <div className="flex items-start justify-between gap-2">
                  <CardTitle className="text-sm leading-snug">{selectedNode.title}</CardTitle>
                  <Badge className={statusColors[selectedNode.status].badgeClass}>
                    {t(`research.graph.statuses.${selectedNode.status}`)}
                  </Badge>
                </div>
                <CardDescription className="text-xs">
                  {formatPaperByline(
                    { authors: selectedNode.authors, year: selectedNode.year },
                    3,
                  )}
                </CardDescription>
              </CardHeader>
              <CardContent className="space-y-3 text-xs">
                <div className="flex flex-wrap gap-1.5">
                  <Badge className="bg-muted">
                    {t("research.search.citationsCount", {
                      count: selectedNode.citationCount,
                    })}
                  </Badge>
                  {selectedNode.doi && (
                    <Badge className="bg-muted font-mono text-[10px]">
                      DOI: {selectedNode.doi}
                    </Badge>
                  )}
                </div>

                {selectedNode.abstractText && (
                  <p className="line-clamp-6 leading-5 text-muted-foreground">
                    {selectedNode.abstractText}
                  </p>
                )}

                <div className="flex flex-wrap gap-2 pt-1">
                  {selectedNode.status === "recommended" && (
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      data-testid="cg-bookmark-node-btn"
                      disabled={bookmarkMutation.isPending}
                      onClick={() => bookmarkMutation.mutate(selectedNode)}
                    >
                      <BookmarkPlus className="size-3.5" />
                      {t("research.graph.bookmarkToProject")}
                    </Button>
                  )}

                  {sanitizeHttpPaperUrl(selectedNode.pdfUrl) &&
                    (selectedNode.status === "recommended" ||
                      selectedNode.status === "metadata_only") && (
                      <Button
                        type="button"
                        size="sm"
                        data-testid="cg-ingest-node-btn"
                        disabled={ingestRecommendedMutation.isPending}
                        onClick={() => ingestRecommendedMutation.mutate(selectedNode)}
                      >
                        {ingestRecommendedMutation.isPending ? (
                          <Loader2 className="size-3.5 animate-spin" />
                        ) : (
                          <Download className="size-3.5" />
                        )}
                        {t("research.graph.downloadAndIngest")}
                      </Button>
                    )}

                  {sanitizeHttpPaperUrl(selectedNode.url) && (
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      onClick={() => void openExternalPaperUrl(selectedNode.url!)}
                    >
                      <ExternalLink className="size-3.5" />
                      {t("research.search.openExternal")}
                    </Button>
                  )}

                  {selectedLibraryPaper?.materialId && (
                    <Button
                      type="button"
                      size="sm"
                      data-testid="cg-open-reader-btn"
                      onClick={() => navigate(`/reader/${selectedLibraryPaper.materialId}`)}
                    >
                      <BookOpen className="size-3.5" />
                      {t("research.search.openReader")}
                    </Button>
                  )}

                  {projectId &&
                    selectedNode.paperId &&
                    selectedNode.status !== "recommended" &&
                    (!papers ||
                      papers.some((p) => p.id === selectedNode.paperId) ||
                      selectedLibraryPaper?.projectIds.includes(projectId)) && (
                      <>
                        <Button
                          type="button"
                          size="sm"
                          variant="outline"
                          data-testid="cg-deep-read-project-btn"
                          onClick={() =>
                            navigate(
                              buildResearchProjectUrl(projectId, {
                                tab: "reading",
                                paperId: selectedNode.paperId!,
                              }),
                            )
                          }
                        >
                          <BookOpen className="size-3.5" />
                          {t("researchFlow.handoffs.deepReadInProject")}
                        </Button>
                        <Button
                          type="button"
                          size="sm"
                          variant="ghost"
                          data-testid="cg-peer-review-project-btn"
                          onClick={() =>
                            navigate(
                              buildResearchProjectUrl(projectId, {
                                tab: "review",
                                paperId: selectedNode.paperId!,
                              }),
                            )
                          }
                        >
                          {t("researchFlow.handoffs.peerReviewInProject")}
                        </Button>
                      </>
                    )}

                  {selectedNode.paperId && selectedNode.status !== "recommended" && (
                    <Button
                      type="button"
                      size="sm"
                      variant="outline"
                      data-testid="cg-open-in-library-btn"
                      onClick={() => {
                        const params = new URLSearchParams({
                          tab: "library",
                          paperId: selectedNode.paperId!,
                        });
                        if (selectedNode.title.trim()) {
                          params.set("search", selectedNode.title.trim());
                        }
                        navigate(`/research?${params.toString()}`);
                      }}
                    >
                      {t("research.graph.openInLibrary")}
                    </Button>
                  )}
                </div>
              </CardContent>
            </Card>
          )}
        </div>
      )}
    </div>
  );
}
