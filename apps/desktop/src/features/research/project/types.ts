import type { ProjectPaperRole } from "@/lib/ipc";
import type { EpistemicMode } from "@/lib/researchWorkbenchIpc";

export type ProjectTab =
  | "papers"
  | "reading"
  | "synthesis"
  | "review"
  | "graph"
  | "scout"
  | "datasets"
  | "results"
  | "experiments"
  | "manuscript";

export type ResearchStageId = 1 | 2 | 3 | 4 | 5;

export type StageCompletionStatus = "completed" | "in_progress" | "pending";

export interface ResearchStageMeta {
  id: ResearchStageId;
  num: string;
  title: string;
  short: string;
  desc: string;
  kpi: string;
  ctaLabel: string;
  status: StageCompletionStatus;
}

export const STAGE_IDS: readonly ResearchStageId[] = [1, 2, 3, 4, 5] as const;

export const STAGE_PRIMARY_TAB: Record<ResearchStageId, ProjectTab> = {
  1: "papers",
  2: "scout",
  3: "datasets",
  4: "experiments",
  5: "manuscript",
};

export const STAGE_TABS: Record<ResearchStageId, readonly ProjectTab[]> = {
  1: ["papers", "reading", "synthesis", "graph"],
  2: ["scout", "review"],
  3: ["datasets"],
  4: ["results", "experiments"],
  5: ["manuscript"],
};

export const ALL_PROJECT_TABS: readonly ProjectTab[] = [
  "papers",
  "reading",
  "synthesis",
  "graph",
  "scout",
  "review",
  "datasets",
  "results",
  "experiments",
  "manuscript",
] as const;

export const ROLES: readonly ProjectPaperRole[] = [
  "core",
  "baseline",
  "survey",
  "related",
] as const;

export const MAX_COMPARE_MATRIX_PAPERS = 50;

export const RECOMMENDED_REVIEW_ADDONS = [
  "community.brainstorming",
  "community.scientific-critical-thinking",
] as const;

export function getStageForTab(tab: ProjectTab): ResearchStageId {
  switch (tab) {
    case "papers":
    case "reading":
    case "synthesis":
    case "graph":
      return 1;
    case "scout":
    case "review":
      return 2;
    case "datasets":
      return 3;
    case "results":
    case "experiments":
      return 4;
    case "manuscript":
      return 5;
  }
}

export function getDefaultEpistemicModeForStage(stage: ResearchStageId): EpistemicMode {
  return stage <= 3 ? "exploration" : "grounded";
}

export function parseProjectTab(raw: string | null): ProjectTab {
  if (
    raw === "papers" ||
    raw === "reading" ||
    raw === "synthesis" ||
    raw === "review" ||
    raw === "graph" ||
    raw === "scout" ||
    raw === "datasets" ||
    raw === "results" ||
    raw === "experiments" ||
    raw === "manuscript"
  ) {
    return raw;
  }
  return "papers";
}

export function parseArtifactPaperId(metadataJson: string | null | undefined): string | null {
  if (!metadataJson) return null;
  try {
    const parsed = JSON.parse(metadataJson) as { paperId?: unknown };
    return typeof parsed.paperId === "string" && parsed.paperId.trim()
      ? parsed.paperId.trim()
      : null;
  } catch {
    return null;
  }
}
