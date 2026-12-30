import { api, type AttemptView, type KnowledgeGraphNode } from "./ipc";
import { invokeCommand } from "./invoke";

import { beforeEach, describe, expect, expectTypeOf, it, vi } from "vitest";
import {
  decodeCourseModeReq,
  decodePlanState,
  decodePlanDraft,
  decodeReviewQuote,
  decodeGuideCards,
  decodeGuideCard,
  decodeGradeQuote,
  decodeGradeItems,
  decodeRetestQuote,
  decodeRetestBatch,
  decodeRetestStart,
  decodeStages,
  decodeChapterReq,
  decodePrepareReq,
  decodePrepareQuote,
  decodeApplyReq,
  decodeApplyResult,
  decodeSourceList,
  decodeReviewDraft,
  decodeReviewMeta,
} from "./reviewIpc";
import personal from "./review-fixtures/personal.json";
import cards from "./review-fixtures/cards.json";
import grades from "./review-fixtures/grades.json";
import retest from "./review-fixtures/retest.json";
import mode from "./review-fixtures/mode.json";
import plan from "./review-fixtures/plan.json";
import source from "./review-fixtures/source.json";
import draft from "./review-fixtures/draft.json";
import quote from "./review-fixtures/quote.json";
import artifact from "./review-fixtures/artifact.json";
import mixed from "./review-fixtures/mixed.json";
import prepare from "./review-fixtures/prepare.json";
import invalid from "./review-fixtures/invalid.json";

vi.mock("./invoke", () => ({ invokeCommand: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ Channel: class { onmessage = null; } }));

describe("review contract", () => {
  beforeEach(() => {
    vi.mocked(invokeCommand).mockReset();
  });
  it("matches transcripts to a single page, revision and correction", async () => {
    const req = { materialId: "alpha", revision: "a1", page: 3 };
    const prior = { ...req, text: "F14", edited: false };
    const updated = { ...prior, text: "E14", revision: "a2", edited: true };
    const call = vi.mocked(invokeCommand);
    await expect(api.reviewTranscriptGet({ ...req, page: 0 })).rejects.toThrow();
    for (const text of ["\u0000", "[UNCLEAR]", "   ", "我".repeat(21846)])
      await expect(api.reviewTranscriptSave({ req, text })).rejects.toThrow();
    expect(call).not.toHaveBeenCalled();
    call.mockResolvedValueOnce(prior);
    await expect(api.reviewTranscriptGet(req)).resolves.toEqual(prior);
    expect(call).toHaveBeenCalledWith("review_transcript_get", { req });
    for (const change of [{ page: 4 }, { materialId: "b" }, { revision: "a2" }, { edited: 1 }, { raw: "..." }]) {
      call.mockResolvedValueOnce({ ...prior, ...change });
      await expect(api.reviewTranscriptGet(req)).rejects.toThrow();
    }
    for (const change of [{ text: "F14" }, { edited: false }, { page: 4 }, { materialId: "b" }]) {
      call.mockResolvedValueOnce({ ...updated, ...change });
      await expect(api.reviewTranscriptSave({ req, text: "E14" })).rejects.toThrow();
    }
    call.mockResolvedValueOnce(updated);
    await expect(api.reviewTranscriptSave({ req, text: " E14 " })).resolves.toEqual(updated);
    expect(call).toHaveBeenLastCalledWith("review_transcript_save", { req, text: "E14" });
  });
  it("sends each explicit course change once and preserves conflicts", async () => {
    const call = vi.mocked(invokeCommand).mockResolvedValue(plan);
    for (const value of Object.values(mode)) {
      const req = decodeCourseModeReq(value);
      expect(req).toEqual(value);
      await expect(api.reviewCourseMode(req)).resolves.toEqual(plan);
      expect(call).toHaveBeenLastCalledWith("review_course_mode", { req });
    }
    const req = decodeCourseModeReq(mode.chapter);
    const conflict = { ...plan, conflicts: [{ day: plan.draft.days[0].day, courseId: req.courseId,
      shortfallMinutes: 0, reason: "staleCursor", occurrenceKeys: [] }] };
    call.mockResolvedValueOnce(conflict);
    await expect(api.reviewCourseMode(req)).resolves.toEqual(conflict);
    call.mockResolvedValueOnce({ ...plan, modes: [{ ...req, mode: "unknown" }] });
    await expect(api.reviewCourseMode(req)).rejects.toMatchObject({ code: "review_output_invalid" });
    expect(call).toHaveBeenCalledTimes(Object.keys(mode).length + 2);
  });

  it("rejects an invalid course change before invoking the backend", async () => {
    const req = decodeCourseModeReq(mode.goal);
    await expect(api.reviewCourseMode({ ...req, courseId: "english" }))
      .rejects.toMatchObject({ code: "review_output_invalid" });
    expect(invokeCommand).not.toHaveBeenCalled();
  });

  it("rejects cross-course goals, ambiguous positions and malformed budgets", () => {
    const { free, chapter, page, goal } = mode;
    const [day] = goal.days;
    for (const val of [
      { ...free, mode: "other" }, { ...free, version: " " }, { ...free, days: [day] },
      { ...free, planId: undefined }, { ...chapter, cursor: null }, { ...chapter, planId: null },
      { ...chapter, cursor: { ...chapter.cursor, page: 2 } },
      { ...chapter, cursor: { ...chapter.cursor, chapterId: null } },
      { ...page, cursor: { ...page.cursor, page: -1 } },
      { ...page, cursor: { ...page.cursor, page: 2147483648 } },
      { ...goal, cursor: page.cursor }, { ...goal, goal: null }, { ...goal, courseId: "other" },
      { ...goal, planId: "other" }, { ...goal, days: [day, day] },
      { ...goal, days: [{ ...day, totalMinutes: 1441 }] },
      { ...goal, days: [{ ...day, allocations: [{ ...day.allocations[0], courseId: "other" }] }] },
    ]) expect(() => decodeCourseModeReq(val)).toThrow();
  });

  it("reads a scope and submits a separate preview and confirmed schedule", async () => {
    const call = vi.mocked(invokeCommand).mockResolvedValue(plan);
    const draft = decodePlanDraft(plan.draft);
    const scope = { courseIds: ["digital", "signal", "english"], planIds: ["term"] };
    await expect(api.reviewPlanState(scope)).resolves.toEqual(plan);
    expect(call).toHaveBeenLastCalledWith("review_plan_state", { req: scope });
    const over = { ...draft, days: [{ ...draft.days[0], totalMinutes: 45 }] };
    const conflict = { ...plan, draft: over, conflicts: [{ day: over.days[0].day, reason: "locked",
      shortfallMinutes: 15, occurrenceKeys: [], courseId: "english" }] };
    call.mockResolvedValueOnce(conflict);
    await expect(api.reviewPlanPreview(over)).resolves.toEqual(conflict);
    expect(call).toHaveBeenLastCalledWith("review_plan_preview", { req: over });
    const req = { draft, digest: plan.digest };
    await expect(api.reviewPlanApply(req)).resolves.toEqual(plan);
    expect(call).toHaveBeenLastCalledWith("review_plan_apply", { req });
    expect(call).toHaveBeenCalledTimes(3);
    call.mockResolvedValueOnce({ ...plan, tasks: [...plan.tasks, ...plan.tasks] });
    await expect(api.reviewPlanPreview(draft)).rejects.toMatchObject({ code: "review_output_invalid" });
  });

  it("refuses ambiguous plan scopes, incomplete drafts and blank confirmations before dispatch", async () => {
    const draft = decodePlanDraft(plan.draft);
    const error = { code: "review_output_invalid" };
    for (const req of [
      { courseIds: [], planIds: [] },
      { courseIds: ["digital", "digital"], planIds: [] },
      { courseIds: [], planIds: [" "] },
    ]) await expect(api.reviewPlanState(req)).rejects.toMatchObject(error);
    await expect(api.reviewPlanApply({ draft, digest: "" })).rejects.toMatchObject(error);
    for (const patch of [
      { version: "" },
      { days: [] },
      { courses: [] },
      { moves: [{ ...draft.moves[0], day: "2031-02-29" }] },
      { days: [{ ...draft.days[0], allocations: [{ courseId: "english", lockedMinutes: 60 }] }] },
    ]) await expect(api.reviewPlanPreview({ ...draft, ...patch } as typeof draft)).rejects.toMatchObject(error);
    expect(invokeCommand).not.toHaveBeenCalled();
  });

  it("checks the shared schedule, calendar, locks and occurrence identities", () => {
    expect(decodePlanState(plan)).toEqual(plan);
    const { tasks: [task], draft } = plan;
    const [day] = draft.days;
    const [first] = day.allocations;
    const [move] = draft.moves;
    for (const patch of [
      { days: [day, day] },
      { days: [{ ...day, totalMinutes: 1441 }] },
      { days: [{ ...day, day: "2031-02-29" }] },
      { days: [{ ...day, allocations: [first, first] }] },
      { days: [{ ...day, allocations: [{ ...first, lockedMinutes: -1 }] }] },
      { moves: [{ ...move, startMinute: 1430 }] },
      { moves: [move, move] },
      { courses: [{ ...draft.courses[0], goal: "anything" }] },
      { courses: [{ ...draft.courses[0], examMinute: 1441 }] },
      { confirmedLegacyTaskIds: ["dup","dup"] },
      { version: "" },
    ]) expect(() => decodePlanDraft({ ...draft, ...patch })).toThrow();
    for (const patch of [
      { tasks: [task, task] },
      { tasks: [{ ...task, minutes: 0 }] },
      { tasks: [{ ...task, manual: 1 }] },
      { tasks: [{ ...task, planIds: [] }] },
      { tasks: [{ ...task, stage: "unknown" }] },
      { modes: [{ courseId: "digital", mode: "classroom", cursor: { materialId: "a", revision: "r", chapterId: null, page: 0 } }] },
      { conflicts: [{ day: day.day, courseId: null, shortfallMinutes: -1, reason: "locked", occurrenceKeys: [] }] },
      { dayAllocations: [{ ...plan.dayAllocations[0], totalMinutes: 1441 }] },
      { tasks: [{ ...task, completedDay: "2031-02-31" }] },
      { digest: null },
    ]) expect(() => decodePlanState({ ...plan, ...patch })).toThrow();
    // Oversubscribed requests reach the scheduler to obtain an exact shortfall.
    const reduced = { ...draft, days: [{ ...day, totalMinutes: 45 }] };
    expect(decodePlanDraft(reduced)).toEqual(reduced);
  });
  it("authorizes history per type and validates the billed retest limit", () => {
    const scope = { scopeId: "digital", scopeKind: "course", sources: decodeSourceList(source) };
    expect(decodeReviewDraft(personal.draft, scope)).toEqual(personal.draft);
    expect(decodeReviewQuote(personal.quote)).toEqual(personal.quote);
    const grant = personal.draft.personal;
    const selection = grant.selections[0];
    const range = selection.ranges[0];
    for (const bad of [
      { ...grant, baseArtifactId: "original" },
      { selections: grant.selections },
      { ...grant, selections: [{ ...selection, ranges: [] }] },
      { ...grant, selections: [{ ...selection, recordType: "all" }] },
      ...[{ startPage: 7 }, { revision: "old" }, { materialId: "foreign" }].map((change) => ({
        ...grant, selections: [{ ...selection, ranges: [{ ...range, ...change }] }],
      })),
    ]) expect(() => decodeReviewDraft({ ...personal.draft, personal: bad }, scope)).toThrow();
    const append = { ...draft, personal: { ...grant, baseArtifactId: "general" } };
    expect(decodeReviewDraft(append, scope)).toEqual(append);
    expect(() => decodeReviewDraft({ ...append, forceReanalysis: true }, scope)).toThrow();
    expect(() => decodeReviewQuote({ ...personal.quote, maxRetestCount: 0 })).toThrow();
  });

  it("rejects impossible card, grade, stage and retest states", () => {
    expect(decodeGuideCards(cards.cards)).toEqual(cards.cards);
    expect(decodeGuideCard(cards.submitted)).toEqual(cards.submitted);
    expect(decodeStages(cards.stages)).toEqual(cards.stages);
    const card = cards.cards[0];
    for (const patch of [{ answerKey: "C" }, { rubric: "leak" }, { score: -1 },
      { status: "unknown" }, { status: "submitted" }, { questionId: "" }])
      expect(() => decodeGuideCard({ ...card, ...patch })).toThrow();
    expect(() => decodeGuideCards([card, card])).toThrow();
    const stage = cards.stages[0];
    for (const patch of [{ stage: "expert" }, { source: "unknown" }, { dueAt: 2 ** 53 }])
      expect(() => decodeStages([{ ...stage, ...patch }])).toThrow();
    const { quote, items } = grades;
    expect(decodeGradeQuote(quote)).toEqual(quote);
    expect(decodeGradeItems(items)).toEqual(items);
    for (const patch of [{ attemptIds: ["a", "a"] }, { completionTokens: -1 },
      { targets: [] }, { costCny: Number.NaN }])
      expect(() => decodeGradeQuote({ ...quote, ...patch })).toThrow();
    expect(() => decodeGradeItems([{ ...items[0], attemptId: "other" }])).toThrow();
    expect(() => decodeGradeItems([{ ...items[0], card: null }])).toThrow();
    expect(decodeRetestQuote(retest.quote)).toEqual(retest.quote);
    expect(decodeRetestBatch(retest.batch)).toEqual(retest.batch);
    expect(decodeRetestStart(retest.start)).toEqual(retest.start);
    expect(() => decodeRetestQuote({ ...retest.quote, missing: -1 })).toThrow();
    expect(() => decodeRetestBatch({ ...retest.batch, stem: "leak" })).toThrow();
    expect(() => decodeRetestStart({ questionIds: ["q3", "q3"] })).toThrow();
  });

  it("requires a graded source and matching submission evidence for every claimed advance", () => {
    const stage = cards.stages[0];
    const read = { ...stage, stage: "read", source: null, attemptId: null, evidenceIds: [], dueAt: null };
    expect(decodeStages([read])).toEqual([read]);
    for (const patch of [
      { evidenceIds: [] }, { evidenceIds: ["a7"] }, { attemptId: "other" }, { source: null },
      { stage: "read" }, { stage: "unseen" }, { dueAt: null }, { stage: "assisted" },
    ]) expect(() => decodeStages([{ ...stage, ...patch }])).toThrow();
    const done = grades.items[0];
    expect(() => decodeGradeItems([{ ...done, card: { ...done.card, source: "self" } }])).toThrow();
  });

  it("preserves a lost grading receipt only for submitted work awaiting AI grading", () => {
    const pending = { ...cards.submitted, gradeUncertain: true };
    const graded = { ...pending, status: "graded", score: 0.8, source: "self" };
    expect(decodeGuideCard(pending)).toEqual(pending);
    expect(decodeGuideCard(graded)).toEqual(graded);
    const regrade = { ...graded, source: "ai" };
    expect(decodeGuideCard(regrade)).toEqual(regrade);
    for (const invalid of [
      { ...graded, source: "objective" },
      { ...cards.cards[0], status: "new", gradeUncertain: true },
      ...[null, false, "true", 1, undefined].map((gradeUncertain) => ({ ...pending, gradeUncertain })),
    ]) expect(() => decodeGuideCard(invalid)).toThrow();
  });

  it("only accepts nonempty distinct references when a stage offers retests", () => {
    const fresh = cards.stages[0];
    const stage = { ...fresh, retestBatchIds: ["batch1", "batch2"] };
    expect(decodeStages([fresh])).toEqual([fresh]);
    expect(decodeStages([stage])).toEqual([stage]);
    for (const retestBatchIds of [[], ["x", "x"], [""], [null], undefined]) {
      expect(() => decodeStages([{ ...stage, retestBatchIds }])).toThrow();
    }
    expect(() => decodeStages([{ ...stage, stem: "hidden" }])).toThrow();
  });

  it("routes each learning action through its declared command and decodes the result", async () => {
    const call = vi.mocked(invokeCommand);
    const event = { ...cards.event, kind: "submit" as const };
    const grade = { attemptIds: grades.quote.attemptIds };
    const confirm = { ...grade, quoteId: "g" };
    const scope = { courseId: "digital", kpIds: ["kp1"] };
    const apply = { quoteId: "rq" }, start = { batchId: "b" };
    for (const [command, req, response, send] of [
      ["review_guide_state", cards.request, cards.cards, () => api.reviewGuideState(cards.request)],
      ["review_attempt_event", event, cards.submitted, () => api.reviewAttemptEvent(event)],
      ["review_grade_quote", grade, grades.quote, () => api.reviewGradeQuote(grade)],
      ["review_grade_apply", confirm, grades.items, () => api.reviewGradeApply(confirm)],
      ["review_stages", scope, cards.stages, () => api.reviewStages(scope)],
      ["review_retest_quote", retest.request, retest.quote, () => api.reviewRetestQuote(retest.request)],
      ["review_retest_apply", apply, retest.batch, () => api.reviewRetestApply(apply)],
      ["review_retest_start", start, retest.start, () => api.reviewRetestStart(start)],
    ] as const) {
      call.mockResolvedValueOnce(response);
      await expect(send()).resolves.toEqual(response);
      expect(call).toHaveBeenLastCalledWith(command, { req });
    }
    expect(call).toHaveBeenCalledTimes(8);
    call.mockResolvedValueOnce([]);
    await expect(api.reviewGuideState({ artifactId: "legacy" })).resolves.toEqual([]);
  });

  it("rejects mismatched learning results without accepting a different selection", async () => {
    const call = vi.mocked(invokeCommand);
    const invalid = { code: "review_output_invalid" };
    const attemptIds = ["a3", "a7"];
    for (const patch of [{ questionId: "q9" }, { sessionId: "s9" }, { cardKey: "other" }]) {
      call.mockResolvedValueOnce({ ...cards.submitted, ...patch });
      await expect(api.reviewAttemptEvent({ ...cards.event, kind: "submit" })).rejects.toMatchObject(invalid);
    }
    call.mockResolvedValueOnce(cards.cards);
    await expect(api.reviewGuideState({ artifactId: null, questionIds: ["q9"] })).rejects.toMatchObject(invalid);
    call.mockResolvedValueOnce({ ...grades.quote, attemptIds: ["a8", "a7"] });
    await expect(api.reviewGradeQuote({ attemptIds })).rejects.toMatchObject(invalid);
    call.mockResolvedValueOnce(grades.items.slice(1));
    await expect(api.reviewGradeApply({ quoteId: "g", attemptIds })).rejects.toMatchObject(invalid);
    call.mockResolvedValueOnce(cards.stages);
    await expect(api.reviewStages({ courseId: "digital", kpIds: ["kp2"] })).rejects.toMatchObject(invalid);
    for (const patch of [{ count: 4 }, { existingOnly: true }]) {
      call.mockResolvedValueOnce(retest.quote);
      await expect(api.reviewRetestQuote({ ...retest.request, ...patch })).rejects.toMatchObject(invalid);
    }
  });

  it("preserves per-range styles and explicit force without dropping pages", () => {
    const scope = { scopeId: "digital", scopeKind: "course", sources: decodeSourceList(source) };
    expect(decodeReviewDraft(mixed, scope)).toEqual(mixed);
    for (const style of ["layered", "primer", "cram", "exam"]) {
      const value = { ...draft, parts: draft.parts.map((part) => ({ ...part, style })) };
      expect(decodeReviewDraft(value, scope)).toEqual(value);
    }
  });
  it("accepts only scoped chapter and preparation requests", () => {
    const { chapter, request, apply } = prepare;
    expect(decodeChapterReq(chapter)).toEqual(chapter);
    expect(decodePrepareReq(request)).toEqual(request);
    expect(decodeApplyReq(apply)).toEqual(apply);
    for (const patch of [{ title: " " }, { startPage: 11 }, { endPage: 2 ** 31 }, { revision: null }]) {
      expect(() => decodeChapterReq({ ...chapter, ...patch })).toThrow();
    }
    const item = request.items[0];
    for (const items of [[], [{ ...item, pages: [-1] }], [{ ...item, pages: [], outline: false }],
      [item, { ...item, revision: "changed" }]]) {
      expect(() => decodePrepareReq({ items })).toThrow();
    }
    expect(() => decodeApplyReq({ ...apply, requestId: "forged" })).toThrow();
  });
  it("rejects unrelated, duplicated and malformed price lines or receipts", () => {
    const { quote, result } = prepare;
    const request = decodePrepareReq(prepare.request);
    expect(decodePrepareQuote(quote, request)).toEqual(quote);
    expect(decodePrepareQuote(quote, decodePrepareReq({
      items: [...request.items, { ...request.items[0], pages: [48, 48] }],
    }))).toEqual(quote);
    expect(decodeApplyResult(result)).toEqual(result);
    const line = quote.lines[1];
    for (const patch of [
      { page: 47 }, { page: null }, { materialId: "outside" }, { kind: "outline" },
      { costCny: -1 }, { costCny: 2 ** 53 }, { promptTokens: 0, completionTokens: 0 }, { promptTokens: 2 ** 53 }, { targets: [] }, { targets: [...line.targets, ...line.targets] },
    ]) {
      const lines = [quote.lines[0], { ...line, ...patch }, quote.lines[2]];
      expect(() => decodePrepareQuote({ ...quote, lines }, request)).toThrow();
    }
    for (const lines of [quote.lines.slice(1), [...quote.lines, line]]) {
      expect(() => decodePrepareQuote({ ...quote, lines }, request)).toThrow();
    }
    const done = result.items[0];
    for (const items of [[], [done, done], [{ ...done, code: "error" }], [{ ...done, page: 1 }],
      [{ ...done, status: "other" }], [{ ...done, status: "failed" }],
      [{ ...done, status: "failed", code: "C:/private-data" }]]) {
      expect(() => decodeApplyResult({ items })).toThrow();
    }
  });
  it("distinguishes recovery without a model call from incomplete price lines", () => {
    const { quote, request } = prepare;
    const recovered = {
      ...quote.lines[1], promptTokens: 0, completionTokens: 0, costCny: 0, targets: [],
    };
    const withLine = (patch: object) => ({
      ...quote, lines: [quote.lines[0], { ...recovered, ...patch }, quote.lines[2]],
    });
    expect(decodePrepareQuote(withLine({}), request)).toEqual(withLine({}));
    for (const patch of [
      { costCny: null }, { costCny: 1 }, { targets: quote.lines[1].targets },
      { promptTokens: 1 }, { completionTokens: 1 },
      { promptTokens: 1, targets: quote.lines[1].targets },
    ]) {
      expect(() => decodePrepareQuote(withLine(patch), request)).toThrow();
    }
  });
  it("pins one-off selections to text quotes while leaving page vision independent", async () => {
    const scope = { scopeId: "digital", scopeKind: "course", sources: decodeSourceList(source) };
    const modelOverride = { providerId: "synthetic", model: "fixture" };
    const req = decodeReviewDraft({ ...draft, modelOverride, directSource: true }, scope);
    const call = vi.mocked(invokeCommand).mockResolvedValue(quote);
    await expect(api.reviewEstimate(req)).resolves.toEqual(quote);
    expect(call).toHaveBeenCalledWith("review_estimate", { req: { ...draft, modelOverride, directSource: true } });
    await expect(api.reviewEstimate({ ...req, modelOverride: { ...modelOverride, providerId: "other" } })).rejects.toThrow();
    const outline = { ...prepare.request, modelOverride: { providerId: "local-mock", model: "text" } };
    call.mockResolvedValue(prepare.quote);
    await expect(api.reviewPrepareEstimate(outline)).resolves.toEqual(prepare.quote);
    expect(call).toHaveBeenLastCalledWith("review_prepare_estimate", { req: outline });
    await expect(api.reviewPrepareEstimate({ ...outline, modelOverride })).rejects.toThrow();
    for (const bad of [{}, { ...modelOverride, model: " " }, { ...modelOverride, default: true }]) {
      expect(() => decodeReviewDraft({ ...draft, modelOverride: bad }, scope)).toThrow();
      expect(() => decodePrepareReq({ ...prepare.request, modelOverride: bad })).toThrow();
    }
    expect(() => decodeReviewDraft({ ...draft, directSource: "yes" }, scope)).toThrow();
  });
  it("rejects malformed preparation requests before invocation", async () => {
    const calls = vi.mocked(invokeCommand).mock.calls.length;
    await expect(api.reviewChapterSave({ ...prepare.chapter, title: "" })).rejects.toThrow();
    await expect(api.reviewPrepareEstimate({ items: [] })).rejects.toThrow();
    await expect(api.reviewPrepareApply({ ...prepare.apply, digest: "" })).rejects.toThrow();
    expect(invokeCommand).toHaveBeenCalledTimes(calls);
  });
  it("sends a chapter, scoped quote and separate confirmation through registered commands", async () => {
    const invoke = vi.mocked(invokeCommand);
    const { chapter, request, apply, quote, result } = prepare;
    const saved = {
      ...source[0], revision: "a2",
      chapters: [...source[0].chapters, {
        id: "manual", title: chapter.title, startPage: 8, endPage: 10, origin: "manual",
      }],
    };
    invoke.mockResolvedValueOnce(saved);
    await expect(api.reviewChapterSave(chapter)).resolves.toEqual(saved);
    expect(invoke).toHaveBeenLastCalledWith("review_chapter_save", { req: chapter });
    invoke.mockResolvedValueOnce(quote);
    await expect(api.reviewPrepareEstimate(request)).resolves.toEqual(quote);
    expect(invoke).toHaveBeenLastCalledWith("review_prepare_estimate", { req: request });
    invoke.mockResolvedValueOnce(result);
    await expect(api.reviewPrepareApply(apply)).resolves.toEqual(result);
    expect(invoke).toHaveBeenLastCalledWith("review_prepare_apply", { req: apply });
    const bad = { code: "review_output_invalid" };
    invoke.mockResolvedValueOnce(source[1]);
    await expect(api.reviewChapterSave(chapter)).rejects.toMatchObject(bad);
    invoke.mockResolvedValueOnce(source[0]);
    await expect(api.reviewChapterSave(chapter)).rejects.toMatchObject(bad);
    invoke.mockResolvedValueOnce({ ...quote, lines: quote.lines.slice(1) });
    await expect(api.reviewPrepareEstimate(request)).rejects.toMatchObject(bad);
    invoke.mockResolvedValueOnce({ items: [] });
    await expect(api.reviewPrepareApply(apply)).rejects.toMatchObject(bad);
  });
  it("retains page positions and repeated images", () => {
    expect(decodeSourceList(source)).toEqual(source);
    const bad = structuredClone(source);
    bad[1].pages[13].readerPage = 12;
    expect(() => decodeSourceList(bad)).toThrow();
    bad[1].pages[13].readerPage = 14;
    expect(() => decodeSourceList(bad)).toThrow();
  });
  it("rejects stale, out of scope, unsafe and unsupported drafts", () => {
    const sources = decodeSourceList(source);
    const scope = { scopeId: "digital", scopeKind: "course", sources };
    expect(decodeReviewDraft(draft, scope)).toEqual(draft);
    for (const edit of invalid) {
      const value = structuredClone(draft);
      const keys = edit.path.split(".");
      const last = keys.pop()!;
      const parent = keys.reduce((obj, key) => Reflect.get(obj, key), value);
      if (edit.remove) Reflect.deleteProperty(parent, last);
      else Reflect.set(parent, last, edit.value);
      expect(() => decodeReviewDraft(value, scope), edit.path).toThrow();
    }
  });
  it("keeps a separate line for each distinct model in a deep quote", () => {
    const verifier = { ...quote.targets[1], modelId: "verifier" };
    const mixed = { ...quote, targets: [...quote.targets, verifier] };
    expect(() => decodeReviewQuote(mixed)).toThrow();
    const unknown = { ...quote.lines[1], costCny: null };
    const lines = [...quote.lines, unknown];
    expect(decodeReviewQuote({ ...mixed, lines }).lines).toEqual(lines);
    expect(() => decodeReviewQuote({ ...mixed, lines: [...lines, unknown] })).toThrow();
  });

  it("rejects incomplete targets and unsafe arithmetic, keeps cost unknown", () => {
    expect(decodeReviewQuote(quote)).toEqual(quote);
    for (const kind of ["personal_unknown", "retest"]) {
      expect(() =>
        decodeReviewQuote({
          ...quote,
          lines: [{ ...quote.lines[0], kind }],
          targets: [{ ...quote.targets[0], kind }],
        }),
      ).toThrow();
    }
    expect(() => decodeReviewQuote({ ...quote, maxRetestCount: 1 })).toThrow();
    expect(() =>
      decodeReviewQuote({
        ...quote,
        lines: [{ ...quote.lines[1], promptTokens: 0, completionTokens: 0 }],
        targets: [],
      }),
    ).toThrow();
    expect(() => decodeReviewQuote({ ...quote, targets: [] })).toThrow();
    expect(() =>
      decodeReviewQuote({ ...quote, lines: [{ ...quote.lines[0], promptTokens: 2 ** 53 }] }),
    ).toThrow();
  });
  it("only resolves references in the published range and revision", () => {
    expect(decodeReviewMeta(artifact)).toEqual(artifact);
    const first = artifact.parts[0];
    for (const revision of ["old", first.range.revision]) {
      expect(() =>
        decodeReviewMeta({
          ...artifact,
          parts: [...artifact.parts, { ...first, range: { ...first.range, revision } }],
        }),
      ).toThrow();
    }
    for (const bad of [
      { page: 11 },
      { revision: "old" },
      { state: "hidden" },
      { key: "beta-14" },
    ]) {
      expect(() =>
        decodeReviewMeta({
          ...artifact,
          refs: [{ ...artifact.refs[0], ...bad }, ...artifact.refs.slice(1)],
        }),
      ).toThrow();
    }
  });
  it("sends only named bundle, source and image requests and checks their responses", async () => {
    const invoke = vi.mocked(invokeCommand);
    const req = { materialIds: ["alpha", "beta"] };
    const bundle = { ...req, requestId: "r", title: "C" };
    const image = { materialId: "alpha", revision: "a1", imageId: "i" };
    const result = { dataUri: "data:image/png;base64,AAAA" };
    invoke.mockResolvedValueOnce(source);
    await expect(api.reviewSourceList(req)).resolves.toEqual(source);
    expect(invoke).toHaveBeenLastCalledWith("review_source_list", { req });
    invoke.mockResolvedValueOnce({ id: "digital" });
    await expect(api.reviewBundleCreate(bundle)).resolves.toMatchObject({ id: "digital" });
    expect(invoke).toHaveBeenLastCalledWith("review_bundle_create", { req: bundle });
    invoke.mockResolvedValueOnce(result);
    await expect(api.reviewImageGet(image)).resolves.toEqual(result);
    expect(invoke).toHaveBeenLastCalledWith("review_image_get", { req: image });
    for (const dataUri of ["file:///private", "data:image/svg+xml;base64,AAAA", "data:image/png;base64,"]) {
      invoke.mockResolvedValueOnce({ dataUri });
      await expect(api.reviewImageGet(image)).rejects.toMatchObject({ code: "review_output_invalid" });
    }
    invoke.mockResolvedValueOnce([source[0], source[0]]);
    await expect(api.reviewSourceList(req)).rejects.toMatchObject({ code: "review_output_invalid" });
    invoke.mockResolvedValueOnce([source[0]]);
    await expect(api.reviewSourceList(req)).rejects.toMatchObject({ code: "review_output_invalid" });
    invoke.mockResolvedValueOnce([source[1], source[0]]);
    await expect(api.reviewSourceList(req)).rejects.toMatchObject({ code: "review_output_invalid" });
  });
  it("sends a decoded quote, a separate confirmation, and a live channel", async () => {
    const selection = decodeReviewDraft(draft, {
      scopeKind: "course",
      scopeId: "digital",
      sources: decodeSourceList(source),
    });
    const invoke = vi.mocked(invokeCommand);
    invoke.mockResolvedValueOnce(quote);
    await expect(api.reviewEstimate(selection)).resolves.toEqual(quote);
    expect(invoke).toHaveBeenLastCalledWith("review_estimate", { req: selection });
    invoke.mockResolvedValueOnce({ ...quote, targets: [] });
    await expect(api.reviewEstimate(selection)).rejects.toMatchObject({ code: "review_output_invalid" });
    const req = { quoteId: quote.quoteId, digest: quote.digest, requestId: "r" };
    const onEvent = vi.fn();
    const event = { type: "started", task: { id: "generated" } };
    invoke.mockResolvedValueOnce(event.task);
    await expect(api.reviewStart(req, onEvent)).resolves.toEqual(event.task);
    expect(invoke).toHaveBeenLastCalledWith("review_start", { req, onEvent: expect.anything() });
    const args = invoke.mock.calls.at(-1)?.[1] as unknown as { onEvent: { onmessage: (e: unknown) => void } };
    args.onEvent.onmessage(event);
    expect(onEvent).toHaveBeenCalledWith(event);
  });
});

it("locates blocked preparation targets only within the current request", async () => {
  const { blockedPreparationTarget } = await import("./reviewIpc");
  const locate = (message: string, code = "review_prepare_unavailable") =>
    blockedPreparationTarget({ code, message }, prepare.request);
  expect(locate("prepare:2:0")).toEqual({ materialId: "beta", page: null });
  expect(locate("prepare:1:48", "review_image_unavailable")).toEqual({ materialId: "alpha", page: 48 });
  expect(locate("prepare:1:48", "http")).toBeUndefined();
  for (const input of ["prepare:1:1", "prepare:2:48", "prepare:3:0", "prepare:0:48",
    "prepare:1:48/secret", "prepare:01:48", "prepare:1:048", "file:///path"]) {
    expect(locate(input)).toBeUndefined();
  }
  expect(blockedPreparationTarget(null, prepare.request)).toBeUndefined();
  expect(blockedPreparationTarget({ code: "review_scope_invalid", message: "prepare:1:0" },
    { items: [{ ...prepare.request.items[0], outline: false }] })).toBeUndefined();
});

it("preserves the self assessment source in persisted history", () => {
  expectTypeOf<KnowledgeGraphNode["courseId"]>().toEqualTypeOf<string | undefined>();
  expectTypeOf<AttemptView["gradingMode"]>().toEqualTypeOf<"objective" | "rubric" | "self">();
});
