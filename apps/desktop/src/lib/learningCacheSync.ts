/**
 * Centralized 6-Stage Learning Closed-Loop React Query Cache Invalidation Matrix.
 *
 * Exported Symbols (Shared Read-Only Contract for Learning Slices 2, 3, and 4):
 * - `LEARNING_MATERIAL_SCOPE_QUERY_KEYS`: readonly string[]
 * - `getBuiltinLearningSkillInvalidationKeys(skillId: string): readonly string[] | null`
 * - `invalidateLearningSkillTaskOutputs(qc: QueryClient, skillId: string): boolean`
 * - `invalidateQueryKeys(qc: QueryClient, keys: readonly (readonly unknown[])[]): Promise<void>`
 * - `invalidateHomeDashboard(qc: QueryClient): Promise<void>`
 * - `invalidateAfterQuestionBankMutation(qc: QueryClient, deletedQuestionId?: string | null): Promise<void>`
 * - `invalidateAfterExamImport(qc: QueryClient): Promise<void>`
 * - `invalidateAfterPracticeAttempt(qc: QueryClient, questionId?: string | null): Promise<void>`
 * - `invalidateAfterMistakeMutation(qc: QueryClient, opts?: { includeUsage?: boolean }): Promise<void>`
 * - `invalidateAfterReviewRating(qc: QueryClient): Promise<void>`
 * - `invalidateAfterFlashcardCreate(qc: QueryClient): Promise<void>`
 * - `invalidateAfterAgentTurn(qc: QueryClient): Promise<void>`
 * - `invalidateAfterArtifactMutation(qc: QueryClient, opts?: { includeResearch?: boolean }): Promise<void>`
 * - `invalidateAfterMaterialOrCourseMutation(qc: QueryClient): Promise<void>`
 */

import type { QueryClient } from "@tanstack/react-query";

/**
 * Full workspace query-key prefix list invalidated when materials are moved or deleted across courses.
 */
export const LEARNING_MATERIAL_SCOPE_QUERY_KEYS = [
  "materials",
  "material",
  "courses",
  "knowledgePoints",
  "artifacts",
  "artifact",
  "questions",
  "question",
  "attempts",
  "mistakes",
  "reviewDueCards",
  "flashcards",
  "knowledgeGraph",
  "prereqCheck",
  "plans",
  "planSchedule",
  "planDailyTasks",
  "todayTasks",
  "homeTodayTasks",
  "homeDashboardSummary",
  "tutorSessions",
  "tutorSession",
] as const;

const BUILTIN_LEARNING_SKILL_KEYS: Readonly<Record<string, readonly string[]>> = {
  "ks.learn.extract-kp": ["knowledgePoints", "knowledgeGraph", "prereqCheck", "artifacts"],
  "ks.learn.lecture-notes": ["artifacts"],
  "ks.preview.guide": ["artifacts"],
  "ks.preview.prereq-check": ["prereqCheck", "artifacts"],
  "ks.preview.diagnostic-quiz": ["questions", "artifacts"],
  "ks.practice.generate": ["questions", "artifacts"],
  "ks.practice.parse-exam": ["questions", "artifacts"],
  "ks.practice.grade-subjective": [
    "attempts",
    "mistakes",
    "knowledgeGraph",
    "prereqCheck",
    "todayTasks",
    "planSchedule",
    "artifacts",
  ],
  "ks.practice.transfer-challenge": ["questions", "attempts", "artifacts"],
  "ks.mistakes.classify": ["mistakes", "knowledgeGraph", "prereqCheck", "artifacts"],
  "ks.mistakes.variant": ["questions", "mistakes", "artifacts"],
  "ks.review.cram-sheet": ["artifacts"],
  "ks.review.study-guide": ["artifacts"],
  "ks.review.flashcards": ["flashcards", "reviewDueCards", "knowledgeGraph", "artifacts"],
};

/**
 * Returns the exact scoped React Query root keys to invalidate when a builtin learning skill
 * completes, or `null` if `skillId` is not one of the 14 builtin learning skills.
 *
 * Preserves `TaskDrawer.test.tsx` per-skill scoping invariants (e.g., `ks.learn.lecture-notes`
 * never invalidates `researchPapers`, `questions`, `flashcards`, or `knowledgePoints`).
 */
export function getBuiltinLearningSkillInvalidationKeys(
  skillId: string,
): readonly string[] | null {
  const trimmed = skillId.trim();
  return BUILTIN_LEARNING_SKILL_KEYS[trimmed] ?? null;
}

/**
 * Fires non-blocking invalidations for a completed builtin learning skill task (including
 * `["homeDashboardSummary"]`) and returns `true` when `skillId` matched a builtin learning skill.
 */
export function invalidateLearningSkillTaskOutputs(
  qc: QueryClient,
  skillId: string,
): boolean {
  const keys = getBuiltinLearningSkillInvalidationKeys(skillId);
  if (!keys) {
    return false;
  }
  for (const key of keys) {
    void qc.invalidateQueries({ queryKey: [key] });
  }
  void qc.invalidateQueries({ queryKey: ["homeDashboardSummary"] });
  return true;
}

/**
 * Batch-invalidates an array of React Query keys concurrently.
 */
export async function invalidateQueryKeys(
  qc: QueryClient,
  keys: readonly (readonly unknown[])[],
): Promise<void> {
  await Promise.all(keys.map((queryKey) => qc.invalidateQueries({ queryKey })));
}

/**
 * Invalidates the Home dashboard aggregate summary (`["homeDashboardSummary"]`).
 */
export async function invalidateHomeDashboard(qc: QueryClient): Promise<void> {
  await qc.invalidateQueries({ queryKey: ["homeDashboardSummary"] });
}

/**
 * Invalidates question-bank and downstream mastery/prereq/mistake/home caches after question
 * deletion or bank mutation, removing stale per-question detail/attempt entries if deleted.
 */
export async function invalidateAfterQuestionBankMutation(
  qc: QueryClient,
  deletedQuestionId?: string | null,
): Promise<void> {
  const trimmedId = deletedQuestionId?.trim();
  if (trimmedId) {
    qc.removeQueries({ queryKey: ["question", trimmedId] });
    qc.removeQueries({ queryKey: ["attempts", trimmedId] });
  }
  await invalidateQueryKeys(qc, [
    ["questions"],
    ["knowledgeGraph"],
    ["prereqCheck"],
    ["mistakes"],
    ["homeDashboardSummary"],
  ]);
}

/**
 * Invalidates question bank, materials, tasks, study plans (for plan-linked exam imports),
 * and Home dashboard summary after `practice_import_exam`.
 */
export async function invalidateAfterExamImport(qc: QueryClient): Promise<void> {
  await invalidateQueryKeys(qc, [
    ["questions"],
    ["materials"],
    ["tasks"],
    ["plans"],
    ["homeDashboardSummary"],
  ]);
}

/**
 * Invalidates attempt history, prerequisite readiness, mistakes, mastery graph, today's tasks,
 * plan schedule, and Home dashboard summary after `question_submit_attempt` or `attempt_appeal`.
 */
export async function invalidateAfterPracticeAttempt(
  qc: QueryClient,
  questionId?: string | null,
): Promise<void> {
  const trimmedId = questionId?.trim();
  await invalidateQueryKeys(qc, [
    trimmedId ? ["attempts", trimmedId] : ["attempts"],
    ["prereqCheck"],
    ["mistakes"],
    ["knowledgeGraph"],
    ["todayTasks"],
    ["planSchedule"],
    ["homeDashboardSummary"],
  ]);
}

/**
 * Invalidates mistakes, mastery graph, prerequisite readiness, today's tasks, plan schedule,
 * and Home dashboard summary (plus optional LLM usage/balance meters) after mistake mutations.
 */
export async function invalidateAfterMistakeMutation(
  qc: QueryClient,
  opts?: { includeUsage?: boolean },
): Promise<void> {
  const keys: (readonly unknown[])[] = [
    ["mistakes"],
    ["knowledgeGraph"],
    ["prereqCheck"],
    ["todayTasks"],
    ["planSchedule"],
    ["homeDashboardSummary"],
  ];
  if (opts?.includeUsage) {
    keys.push(["usageSummary"], ["providerBalance"]);
  }
  await invalidateQueryKeys(qc, keys);
}

/**
 * Invalidates due review cards, mastery graph, prerequisite readiness, today's tasks,
 * plan schedule, and Home dashboard summary (`dueReviewCardsCount`) after FSRS rating submission.
 */
export async function invalidateAfterReviewRating(qc: QueryClient): Promise<void> {
  await invalidateQueryKeys(qc, [
    ["reviewDueCards"],
    ["knowledgeGraph"],
    ["prereqCheck"],
    ["todayTasks"],
    ["planSchedule"],
    ["homeDashboardSummary"],
  ]);
}

/**
 * Invalidates flashcards, due review cards, mastery graph, and Home dashboard summary
 * (`dueReviewCardsCount`) after quick flashcard creation.
 */
export async function invalidateAfterFlashcardCreate(qc: QueryClient): Promise<void> {
  await invalidateQueryKeys(qc, [
    ["flashcards"],
    ["reviewDueCards"],
    ["knowledgeGraph"],
    ["homeDashboardSummary"],
  ]);
}

/**
 * Invalidates all 6-stage learning & agent-memory caches after specialized learning agent tool
 * executions or session completion (`socratic-coach`, `feynman-examiner`, `misconception-diagnostician`).
 */
export async function invalidateAfterAgentTurn(qc: QueryClient): Promise<void> {
  await invalidateQueryKeys(qc, [
    ["knowledgeGraph"],
    ["knowledgePoints"],
    ["mistakes"],
    ["questions"],
    ["flashcards"],
    ["reviewDueCards"],
    ["prereqCheck"],
    ["todayTasks"],
    ["planSchedule"],
    ["homeDashboardSummary"],
    ["agentMemories"],
  ]);
}

/**
 * Invalidates artifact lists and Home dashboard summary (`artifactsCount`, `recentArtifacts`)
 * after saving Tutor notes or creating/deleting artifacts.
 */
export async function invalidateAfterArtifactMutation(
  qc: QueryClient,
  opts?: { includeResearch?: boolean },
): Promise<void> {
  const keys: (readonly unknown[])[] = [["artifacts"], ["homeDashboardSummary"]];
  if (opts?.includeResearch) {
    keys.push(["researchArtifacts"]);
  }
  await invalidateQueryKeys(qc, keys);
}

/**
 * Invalidates materials, courses, plans, and Home dashboard summary after material import,
 * deletion, or course bundling/promotion.
 */
export async function invalidateAfterMaterialOrCourseMutation(
  qc: QueryClient,
): Promise<void> {
  await invalidateQueryKeys(qc, [
    ["materials"],
    ["courses"],
    ["plans"],
    ["homeDashboardSummary"],
  ]);
}
