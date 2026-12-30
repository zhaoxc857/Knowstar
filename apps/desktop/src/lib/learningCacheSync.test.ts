import { QueryClient } from "@tanstack/react-query";
import { renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { useErrorText } from "./errors";
import {
  invalidateLearningSkillTaskOutputs,
  invalidateAfterAgentTurn,
  invalidateAfterExamImport,
  invalidateAfterFlashcardCreate,
  invalidateAfterMistakeMutation,
  invalidateAfterReviewRating,
  invalidateAfterPlanMutation,
  invalidateAfterMaterialOrCourseMutation,
  invalidateAfterPracticeAttempt,
  invalidateAfterQuestionBankMutation,
  LEARNING_MATERIAL_SCOPE_QUERY_KEYS,
} from "./learningCacheSync";

it("invalidates review scopes after import, move, local reindex or deletion", async () => {
  const qc = new QueryClient();
  const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();
  await invalidateAfterMaterialOrCourseMutation(qc);
  for (const name of [
    "reviewSourceList",
    "reviewPlanState",
    "reviewEstimate",
    "reviewPrepareEstimate",
    "reviewGuideState",
    "reviewStages",
    "reviewRetest",
    "material",
    "plans",
  ]) {
    expect(LEARNING_MATERIAL_SCOPE_QUERY_KEYS).toContain(name);
    expect(spy).toHaveBeenCalledWith({ queryKey: [name] });
  }
});

it("invalidates the object key used by QuizRunner without erasing unrelated attempts", async () => {
  const qc = new QueryClient();
  const a = ["attempts", { questionId: "q1" }];
  const b = ["attempts", { questionId: "q2" }];
  for (const key of [a, b, ["reviewStages"], ["reviewGuideState"], ["reviewPlanState"]]) {
    qc.setQueryData(key, "stored");
  }
  await invalidateAfterPracticeAttempt(qc, "q1");
  expect(qc.getQueryState(a)?.isInvalidated).toBe(true);
  expect(qc.getQueryState(b)?.isInvalidated).toBe(false);
  for (const name of ["reviewStages", "reviewGuideState", "reviewPlanState"]) {
    expect(qc.getQueryState([name])?.isInvalidated).toBe(true);
  }
  await invalidateAfterQuestionBankMutation(qc, "q1");
  expect(qc.getQueryData(a)).toBeUndefined();
  expect(qc.getQueryData(b)).toBe("stored");
});

it("shows stable localized review errors without echoing provider output", async () => {
  for (const lang of ["en-US", "zh-CN"]) {
    await i18n.changeLanguage(lang);
    const { result, unmount } = renderHook(() => useErrorText());
    for (const code of [
      "review_scope_invalid",
      "review_source_stale",
      "review_quote_stale",
      "review_request_conflict",
      "review_move_conflict",
      "review_incomplete",
      "review_output_invalid",
      "review_history_denied",
      "review_unavailable",
      "review_confirmation_required",
      "review_prepare_interrupted",
      "review_prepare_running",
      "review_prepare_invalid",
      "review_prepare_unavailable",
      "review_image_unavailable",
    ]) {
      expect(i18n.exists("errors." + code)).toBe(true);
      expect(result.current({ code, message: "private-response" })).toBe(i18n.t("errors." + code));
    }
    expect(result.current({ code: "review_unknown", message: "private-response" })).not.toContain(
      "private-response",
    );
    unmount();
  }
});

it("describes physical page selection, confirmation and uncertain charges in both languages", () => {
  for (const [language, page, confirmation, charge] of [
    ["zh-CN", /页/, /确认/, /计费/],
    ["en-US", /page/i, /confirm/i, /charg/i],
  ] as const) {
    const t = i18n.getFixedT(language);
    expect(t("review.studyGuide.scopeCustom")).toMatch(page);
    expect(t("reviewStudio.step2Title")).toMatch(confirmation);
    expect(t("errors.review_prepare_interrupted")).toMatch(charge);
  }
});

it("refreshes usage after confirmed processing, including ambiguous outcomes", async () => {
  const qc = new QueryClient();
  const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();
  await invalidateAfterMaterialOrCourseMutation(qc);
  for (const name of ["usageSummary", "providerBalance"]) {
    expect(spy).not.toHaveBeenCalledWith({ queryKey: [name] });
  }
  await invalidateAfterMaterialOrCourseMutation(qc, { includeUsage: true });
  for (const name of ["usageSummary", "providerBalance"]) {
    expect(spy).toHaveBeenCalledWith({ queryKey: [name] });
  }
});

it("localizes the optional preparation and style controls", async () => {
  for (const language of ["zh-CN", "en-US"]) {
    await i18n.changeLanguage(language);
    for (const key of [
      "prepare", "prepareHint", "outline", "pages", "allOutlines",
      "allPages", "estimate", "apply", "skip", "done",
      "failed", "skipped", "retryFailed", "chapterTitle", "saveChapter",
      "chapterSaved", "reviewRange", "working", "preview", "page",
      "primer", "cram", "exam", "style", "force",
      "generalVersion", "personalVersion", "version", "noImages", "figuresOnly", "pageRender", "mixed", "recovered",
    ]) {
      expect(i18n.getResource(language, "translation", "review.v1." + key)).toBeTruthy();
    }
  }
});

it("refreshes reservations and guide evidence on question bank changes", async () => {
  const qc = new QueryClient();
  const keys = ["reviewGuideState", "reviewStages", "reviewPlanState", "reviewRetest"];
  for (const key of keys) qc.setQueryData([key, "course"], "old");
  await invalidateAfterQuestionBankMutation(qc);
  for (const key of keys) expect(qc.getQueryState([key, "course"])?.isInvalidated).toBe(true);
});

it("provides explicit personal scope, retest and grading consent in both languages", () => {
  for (const lng of ["zh-CN", "en-US"]) {
    for (const key of [
      "review.v1.personalHint", "review.v1.appendHint", "review.v1.retestHint",
      "practice.review.confirm", "practice.review.selfGrade", "practice.review.claim",
      "review.v1.guideRead", "review.v1.guideHint", "review.v1.guideHintText", "review.v1.guideHelped",
      "review.v1.guideOriginal", "review.v1.guideRubric", "review.v1.guideRetry", "review.v1.guideRetest",
      "practice.review.unverified", "practice.review.evidenceUnavailable",
      "practice.review.legacyUnavailable", "practice.review.retained", "practice.review.independent", "practice.review.assisted",
    ]) expect(i18n.getResource(lng, "translation", key)).toBeTruthy();
    const t = i18n.getFixedT(lng);
    expect(t("review.v1.guideNumber", { n: 37 })).toContain("37");
    expect(t("practice.review.due", { date: "2026-12-31" })).toContain("2026-12-31");
    expect(t("practice.review.withSource", { stage: "X", source: "Y" })).toMatch(/X.*Y/);
    expect(t("practice.review.batchLimit", { max: 20 })).toContain("20");
    expect(t("practice.review.available", { available: 12, missing: 6 })).toMatch(/12.*6/);
    expect(t("practice.review.usage", { prompt: 11, completion: 22, cost: "?" })).toMatch(/11.*22.*\?/);
  }
});

it("invalidates every plan source and dated home entry after publishing, moving or completing", async () => {
  for (const invalidate of [invalidateAfterPlanMutation, invalidateAfterMaterialOrCourseMutation, invalidateAfterPracticeAttempt]) {
    const qc = new QueryClient();
    const prefixes = ["plans", "planSchedule", "planDailyTasks", "todayTasks", "homeTodayTasks",
      "homeDashboardSummary", "reviewPlanState"];
    for (const name of [...prefixes, "unrelated"]) qc.setQueryData([name, "2031-01-01"], 1);
    await invalidate(qc);
    for (const name of prefixes) {
      expect(qc.getQueryState([name, "2031-01-01"])?.isInvalidated, name).toBe(true);
    }
    expect(qc.getQueryState(["unrelated", "2031-01-01"])?.isInvalidated).toBe(false);
  }
});

it("asks for a fresh preview on a stale plan snapshot in both languages", () => {
  expect(i18n.getFixedT("zh-CN")("errors.review_request_conflict")).toMatch(/重新预览/);
  expect(i18n.getFixedT("en-US")("errors.review_request_conflict")).toMatch(/preview again/);
});

it.each([
  invalidateAfterReviewRating,
  invalidateAfterFlashcardCreate,
  invalidateAfterExamImport,
  invalidateAfterMistakeMutation,
  invalidateAfterAgentTurn,
  invalidateAfterQuestionBankMutation,
])("expires schedule snapshots after evidence or due rounds change via %s", async (invalidate) => {
  const qc = new QueryClient();
  for (const prefix of ["planSchedule", "todayTasks", "homeDashboardSummary", "reviewPlanState"]) {
    const key = [prefix, { courseIds: ["digital"], planIds: ["daily", "exam"] }];
    qc.setQueryData(key, "old");
    await invalidate(qc);
    expect(qc.getQueryState(key)?.isInvalidated, prefix).toBe(true);
  }
});

it("invalidates drafts on new knowledge, mastery or review rounds without touching lecture-only work", () => {
  const qc = new QueryClient();
  const key = ["reviewPlanState", "course"];
  for (const skill of ["ks.learn.lecture-notes", "ks.learn.extract-kp", "ks.practice.grade-subjective", "ks.review.flashcards"]) {
    qc.setQueryData(key, 1);
    expect(invalidateLearningSkillTaskOutputs(qc, skill)).toBe(true);
    expect(qc.getQueryState(key)?.isInvalidated, skill).toBe(skill !== "ks.learn.lecture-notes");
  }
});
