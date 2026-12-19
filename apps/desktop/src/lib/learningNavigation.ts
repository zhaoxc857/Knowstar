import type { LearningStage } from "@/lib/ipc";

/**
 * Formats a local Date into `YYYY-MM-DD` without UTC midnight timezone drift.
 */
export function formatLocalDateYmd(d = new Date()): string {
  const year = d.getFullYear();
  const month = String(d.getMonth() + 1).padStart(2, "0");
  const day = String(d.getDate()).padStart(2, "0");
  return `${year}-${month}-${day}`;
}

/**
 * Maps a 5-stage `LearningStage` enum value to its corresponding workspace URL `tab` key.
 */
export function stageToTab(stage: LearningStage): string {
  return stage === "learn" ? "generate" : stage;
}

/**
 * Builds a deep-link URL into a Study Plan's workspace tab, preserving `&kpId=...`
 * whenever a practice task targets a specific knowledge point.
 */
export function buildPlanTaskDeepLink(
  planId: string,
  stage: LearningStage,
  kpId?: string | null,
): string {
  const base = `/plans/${encodeURIComponent(planId)}?tab=${stageToTab(stage)}`;
  const trimmedKpId = kpId?.trim();
  if (stage === "practice" && trimmedKpId) {
    return `${base}&kpId=${encodeURIComponent(trimmedKpId)}`;
  }
  return base;
}
