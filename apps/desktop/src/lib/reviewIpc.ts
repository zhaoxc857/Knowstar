import { Channel } from "@tauri-apps/api/core";
import type { TauriCommandArgs } from "./generated/commandRegistry";
import { invokeCommand as invoke } from "./invoke";
import type { Course, ModelRef, TaskEvent, TaskView } from "./ipc";

function invalid(code = "review_output_invalid"): never {
  throw Object.assign(new Error(code), { code });
}
function object(value: unknown, keys: string): Record<string, unknown> {
  const expected = keys.split(" ");
  if (
    !isObject(value) ||
    Object.keys(value).length !== expected.length ||
    !expected.every((key) => Object.hasOwn(value, key))
  )
    invalid();
  return value;
}
function isObject(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === "object" && !Array.isArray(value);
}
function id(value: unknown) {
  return typeof value === "string" && value.trim() ? value : invalid();
}
function optional(value: unknown) {
  return value === null || typeof value === "string" ? value : invalid();
}
function count(value: unknown, min = 0) {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= min
    ? value
    : invalid();
}
function page(value: unknown) {
  return count(value, 1) <= 2147483647 ? count(value) : invalid();
}
function list<T>(value: unknown, decode: (entry: unknown) => T): T[] {
  return Array.isArray(value) ? value.map((entry) => decode(entry)) : invalid();
}
function choice<const T extends readonly string[]>(value: unknown, ...choices: T): T[number] {
  return choices.find((item) => item === value) ?? invalid();
}
function unique(values: string[]) {
  if (new Set(values).size !== values.length) invalid();
}

// Fields decoded with Rust's nullable adapter must be present even when null.
type DraftArgs = Required<TauriCommandArgs["review_estimate"]["req"]>;
export type ReviewDraft = Omit<DraftArgs, "personal" | "modelOverride" | "directSource"> & {
  personal: PersonalScope | null;
  modelOverride?: ModelRef | null;
  directSource?: boolean | null;
};
export type ReviewPart = ReviewDraft["parts"][number];
export type ReviewStyle = ReviewPart["style"];
export type SourceRange = ReviewPart["range"];
export type PersonalScope = Required<NonNullable<DraftArgs["personal"]>>;
export type PersonalSelection = PersonalScope["selections"][number];
export type ReviewStart = TauriCommandArgs["review_start"]["req"];
export type BundleReq = TauriCommandArgs["review_bundle_create"]["req"];
export type ImageReq = TauriCommandArgs["review_image_get"]["req"];
export type SourceListReq = TauriCommandArgs["review_source_list"]["req"];

function decodeRange(value: unknown): SourceRange {
  const r = object(value, "materialId revision startPage endPage");
  const range = {
    materialId: id(r.materialId),
    revision: id(r.revision),
    startPage: page(r.startPage),
    endPage: page(r.endPage),
  };
  if (range.startPage > range.endPage) invalid();
  return range;
}

function decodePersonalScope(value: unknown, parts: ReviewPart[]): PersonalScope {
  const scope = object(value, "baseArtifactId selections");
  const baseArtifactId = scope.baseArtifactId === null ? null : id(scope.baseArtifactId);
  const ordered = parts.map((p) => p.range).sort((a, b) => a.startPage - b.startPage);
  const selections = list(scope.selections, (entry) => {
    const item = object(entry, "recordType ranges");
    const recordType = choice(item.recordType, "mistakes", "notes", "mastery", "attempts");
    const ranges = list(item.ranges, decodeRange);
    if (!ranges.length) invalid("review_history_denied");
    for (const range of ranges) {
      let next = range.startPage;
      for (const part of ordered) {
        if (part.startPage > next) break;
        if (part.materialId === range.materialId && part.revision === range.revision)
          next = Math.max(next, part.endPage + 1);
      }
      if (next <= range.endPage) invalid("review_history_denied");
    }
    return { recordType, ranges };
  });
  if (!selections.length) invalid("review_history_denied");
  return { baseArtifactId, selections };
}

function decodePart(value: unknown): ReviewPart {
  const part = object(value, "range style");
  const range = decodeRange(part.range);
  return { range, style: choice(part.style, "layered", "primer", "cram", "exam") };
}

function decodeSource(value: unknown) {
  const s = withOptionals(value, "materialId revision title pageCount pages chapters", "pdfPreview");
  if (Object.hasOwn(s, "pdfPreview") && s.pdfPreview !== true) invalid();
  const pageCount = count(s.pageCount);
  const revision = pageCount ? id(s.revision) : s.revision === "" ? "" : invalid();
  let lastReader = 0;
  const pages = list(s.pages, (item) => {
    const p = withOptionals(item, "page readerPage state imageIds warnings", "recognized");
    if (Object.hasOwn(p, "recognized") &&
      (p.recognized !== true || (p.state !== "ready" && p.state !== "partial"))) invalid();
    const readerPage = p.readerPage === null ? null : page(p.readerPage);
    const state = choice(p.state, "ready", "partial", "unreadable", "hidden");
    const imageIds = list(p.imageIds, id);
    if (state === "hidden" && (readerPage !== null || imageIds.length)) invalid();
    if (readerPage !== null) {
      if (readerPage !== lastReader + 1 || readerPage > page(p.page)) invalid();
      lastReader = readerPage;
    }
    return {
      page: page(p.page), readerPage, state, imageIds, warnings: list(p.warnings, id),
      ...(p.recognized === true ? { recognized: true } : {}),
    };
  });
  if (pages.length !== pageCount || pages.some((p, i) => p.page !== i + 1)) invalid();
  const chapters = list(s.chapters, (item) => {
    const c = object(item, "id title startPage endPage origin");
    const startPage = page(c.startPage),
      endPage = page(c.endPage);
    if (startPage > endPage || endPage > pageCount) invalid();
    return {
      id: id(c.id),
      title: id(c.title),
      startPage,
      endPage,
      origin: choice(c.origin, "local", "ai", "manual"),
    };
  });
  unique(chapters.map((c) => c.id));
  return {
    materialId: id(s.materialId), title: id(s.title), revision, pageCount, pages, chapters,
    ...(s.pdfPreview && pageCount ? { pdfPreview: true } : {}),
  };
}
export type SourceSummary = ReturnType<typeof decodeSource>;
export function decodeSourceList(value: unknown) {
  const sources = list(value, decodeSource);
  unique(sources.map((s) => s.materialId));
  return sources;
}

function decodeModelOption(input: Record<string, unknown>) {
  if (!Object.hasOwn(input, "modelOverride")) return {};
  if (input.modelOverride === null) return { modelOverride: null };
  const ref = object(input.modelOverride, "providerId model");
  return { modelOverride: { providerId: id(ref.providerId), model: id(ref.model) } };
}

function checkModel(ref: ModelRef | null | undefined, targets: { providerId: string; modelId: string }[]) {
  if (ref && targets.some((t) => t.providerId !== ref.providerId || t.modelId !== ref.model))
    invalid();
}

export function decodeReviewDraft(
  value: unknown,
  scope: { scopeKind: string; scopeId: string; sources: SourceSummary[] },
): ReviewDraft {
  const d = withOptionals(
    value,
    "scopeKind scopeId parts outLang detail title customPrompt addonSkillIds forceReanalysis personal prepareRetests",
    "modelOverride", "directSource",
  );
  const parts = list(d.parts, decodePart);
  const addonSkillIds = list(d.addonSkillIds, id);
  unique(addonSkillIds.map((s) => s.trim()));
  let readable = false;
  if (
    !parts.length ||
    d.scopeKind !== scope.scopeKind ||
    d.scopeId !== scope.scopeId ||
    addonSkillIds.length > 4 ||
    typeof d.forceReanalysis !== "boolean" ||
    typeof d.prepareRetests !== "boolean"
  )
    invalid("review_scope_invalid");
  for (const { range } of parts) {
    const s = scope.sources.find((item) => item.materialId === range.materialId);
    if (!s || s.revision !== range.revision) invalid("review_source_stale");
    if (
      range.endPage > s.pageCount ||
      (d.scopeKind === "material" && d.scopeId !== s.materialId)
    )
      invalid("review_scope_invalid");
    readable ||= s.pages
      .slice(range.startPage - 1, range.endPage)
      .some((p) => p.state === "ready" || p.state === "partial");
  }
  if (!readable) invalid("review_scope_invalid");
  const personal = d.personal === null ? null : decodePersonalScope(d.personal, parts);
  if (personal?.baseArtifactId && (d.forceReanalysis || d.prepareRetests))
    invalid("review_history_denied");
  return {
    scopeKind: choice(d.scopeKind, "course", "material", "plan"),
    scopeId: id(d.scopeId),
    parts,
    outLang: choice(d.outLang, "zh-CN", "en-US"),
    detail: choice(d.detail, "brief", "standard", "deep"),
    title: optional(d.title),
    customPrompt: optional(d.customPrompt),
    addonSkillIds,
    forceReanalysis: d.forceReanalysis,
    personal,
    prepareRetests: d.prepareRetests,
    ...decodeModelOption(d),
    ...(Object.hasOwn(d, "directSource")
      ? { directSource: d.directSource === null || typeof d.directSource === "boolean" ? d.directSource : invalid() }
      : {}),
  };
}

function quoteKind(value: unknown) {
  return choice(
    value,
    "analysis",
    "compose",
    "overview",
    "personal_mistakes",
    "personal_notes",
    "personal_mastery",
    "personal_attempts",
    "retest",
  );
}
export function decodeReviewQuote(value: unknown) {
  const q = object(value, "quoteId digest lines warnings maxRetestCount targets");
  const targets = list(q.targets, (item) => {
    const t = object(item, "kind providerId modelId");
    return { kind: quoteKind(t.kind), providerId: id(t.providerId), modelId: id(t.modelId) };
  });
  unique(targets.map((t) => JSON.stringify(t)));
  const lines = list(q.lines, (item) => {
    const l = object(item, "kind promptTokens completionTokens costCny reusedUnits");
    const kind = quoteKind(l.kind);
    const costCny = l.costCny;
    if (
      costCny !== null &&
      (typeof costCny !== "number" ||
        !Number.isFinite(costCny) ||
        costCny < 0 ||
        costCny > Number.MAX_SAFE_INTEGER)
    )
      invalid();
    const promptTokens = count(l.promptTokens),
      completionTokens = count(l.completionTokens);
    if (!promptTokens && !completionTokens && costCny) invalid();
    if ((promptTokens || completionTokens) && !targets.some((t) => t.kind === kind)) invalid();
    return { kind, promptTokens, completionTokens, costCny, reusedUnits: count(l.reusedUnits) };
  });
  if (
    (count(q.maxRetestCount) > 0) !== lines.some((l) => l.kind === "retest") ||
    !lines.length ||
    targets.some(
      (t) =>
        lines.filter((l) => t.kind === l.kind && (l.promptTokens || l.completionTokens)).length !==
        targets.filter((other) => other.kind === t.kind).length,
    )
  )
    invalid();
  return {
    quoteId: id(q.quoteId),
    digest: id(q.digest),
    lines,
    targets,
    warnings: list(q.warnings, id),
    maxRetestCount: count(q.maxRetestCount),
  };
}
export type ReviewQuote = ReturnType<typeof decodeReviewQuote>;
export type QuoteLine = ReviewQuote["lines"][number];

export function decodeReviewMeta(value: unknown) {
  const m = object(value, "version digest kind baseArtifactId parts refs coverage");
  const parts = list(m.parts, decodePart);
  const kind = choice(m.kind, "general", "personal");
  if (m.version !== 1 || !parts.length || (kind === "general") !== (m.baseArtifactId === null))
    invalid();
  const sorted = parts
    .map((p) => p.range)
    .sort((a, b) =>
      a.materialId === b.materialId
        ? a.startPage - b.startPage
        : a.materialId < b.materialId
          ? -1
          : 1,
    );
  for (let i = 1; i < sorted.length; i++) {
    const a = sorted[i - 1],
      b = sorted[i];
    if (a.materialId === b.materialId && (a.revision !== b.revision || a.endPage >= b.startPage))
      invalid();
  }
  const baseArtifactId = m.baseArtifactId === null ? null : id(m.baseArtifactId);
  const hasPage = (material: string, n: number, revision?: string) =>
    parts.some(
      ({ range: r }) =>
        r.materialId === material &&
        (!revision || revision === r.revision) &&
        r.startPage <= n &&
        n <= r.endPage,
    );
  const covered = new Map<string, string>();
  const coverage = list(m.coverage, (item) => {
    const c = object(item, "materialId page state");
    const materialId = id(c.materialId),
      n = page(c.page);
    const key = JSON.stringify([materialId, n]);
    if (covered.has(key) || !hasPage(materialId, n)) invalid();
    const state = choice(c.state, "complete", "partial", "unreadable");
    covered.set(key, state);
    return { materialId, page: n, state };
  });
  const refs = list(m.refs, (item) => {
    const r = object(item, "key materialId materialTitle revision page chunkId imageId state");
    const materialId = id(r.materialId),
      revision = id(r.revision),
      n = page(r.page),
      materialTitle = id(r.materialTitle);
    const state = choice(r.state, "ready", "partial", "unreadable");
    if (
      /[\\/]/.test(materialTitle) ||
      !hasPage(materialId, n, revision) ||
      covered.get(JSON.stringify([materialId, n])) !== (state === "ready" ? "complete" : state)
    )
      invalid();
    return {
      key: id(r.key),
      materialId,
      materialTitle,
      revision,
      page: n,
      state,
      chunkId: r.chunkId === null ? null : id(r.chunkId),
      imageId: r.imageId === null ? null : id(r.imageId),
    };
  });
  unique(refs.map((ref) => ref.key));
  if (!coverage.length) invalid();
  return { version: 1 as const, digest: id(m.digest), kind, baseArtifactId, parts, refs, coverage };
}
export type ReviewMeta = ReturnType<typeof decodeReviewMeta>;

export function decodeChapterReq(value: unknown) {
  const item = object(value, "materialId revision title startPage endPage");
  const startPage = page(item.startPage);
  const endPage = page(item.endPage);
  if (endPage < startPage) invalid("review_scope_invalid");
  return {
    materialId: id(item.materialId), revision: id(item.revision), title: id(item.title),
    startPage, endPage,
  };
}
export type TranscriptReq = TauriCommandArgs["review_transcript_get"]["req"];
export type TranscriptSave = TauriCommandArgs["review_transcript_save"];
export type TranscriptResult = TranscriptReq & { text: string; edited: boolean };

export function validCorrection(text: string) {
  const value = text.trim();
  if (!value || value.includes("\0") || new TextEncoder().encode(value).length > 65_536)
    return false;
  // Same rule as source_store::has_transcription. Strip only the empty
  // structure around uncertainty markers, never a standalone formula.
  const rest = value.replace(/\[unclear\]/gi, "");
  return rest === value || /[^\s|*•,，、.。:：;；–—-]/u.test(rest);
}

function transcriptReq(value: unknown): TranscriptReq {
  const r = object(value, "materialId revision page");
  return { materialId: id(r.materialId), revision: id(r.revision), page: page(r.page) };
}

function transcriptResult(value: unknown, req: TranscriptReq, correction?: string): TranscriptResult {
  const r = object(value, "materialId revision page text edited");
  const text = id(r.text);
  const revision = id(r.revision);
  if (r.materialId !== req.materialId || r.page !== req.page || typeof r.edited !== "boolean" ||
    (correction === undefined ? revision !== req.revision :
      text.trim() !== correction || (revision !== req.revision && !r.edited))) invalid();
  return { ...req, revision, text, edited: r.edited };
}

export type ChapterReq = TauriCommandArgs["review_chapter_save"]["req"];

export function decodePrepareReq(value: unknown) {
  const revisions = new Map<string, string>();
  const input = withOptionals(value, "items", "modelOverride");
  const items = list(input.items, (raw) => {
    const item = withOptionals(raw, "materialId revision outline pages", "detailPages");
    const materialId = id(item.materialId);
    const revision = id(item.revision);
    if (revisions.has(materialId) && revisions.get(materialId) !== revision)
      invalid("review_source_stale");
    revisions.set(materialId, revision);
    const pages = list(item.pages, page);
    if (typeof item.outline !== "boolean" || (!item.outline && !pages.length))
      invalid("review_scope_invalid");
    const detailPages = "detailPages" in item ? list(item.detailPages, page) : [];
    const scope = new Set(pages);
    if (new Set(detailPages).size !== detailPages.length || detailPages.some(p => !scope.has(p)))
      invalid("review_scope_invalid");
    return { materialId, revision, outline: item.outline, pages, ...(detailPages.length && { detailPages }) };
  });
  if (!items.length) invalid("review_scope_invalid");
  return { items, ...decodeModelOption(input) };
}
export type PrepareReq = TauriCommandArgs["review_prepare_estimate"]["req"];

export function blockedPreparationTarget(
  error: unknown, request: PrepareReq,
): { materialId: string; page: number | null } | undefined {
  if (!isObject(error) || typeof error.message !== "string" ||
    (error.code !== "review_image_unavailable" && error.code !== "review_prepare_unavailable" &&
      error.code !== "review_scope_invalid")) return;
  const match = /^prepare:([1-9]\d{0,9}):(0|[1-9]\d{0,9})$/.exec(error.message);
  if (!match || Number(match[1]) > 2147483647 || Number(match[2]) > 2147483647) return;
  const ids = new Set(request.items.map((item) => item.materialId));
  const materialId = [...ids][Number(match[1]) - 1];
  const physical = Number(match[2]);
  if (materialId && request.items.some((item) => item.materialId === materialId &&
    (physical === 0 ? item.outline : item.pages.includes(physical)))) {
    return { materialId, page: physical || null };
  }
}

function prepareTarget(item: Record<string, unknown>) {
  const kind = choice(item.kind, "outline", "page");
  const physical = kind === "page" ? page(item.page) : null;
  if (physical !== item.page) invalid();
  return { materialId: id(item.materialId), kind, page: physical };
}
function targetKey(materialId: string, physical: number | null) {
  return JSON.stringify([materialId, physical]);
}

export function decodeApplyReq(value: unknown) {
  const req = object(value, "quoteId digest");
  return { quoteId: id(req.quoteId), digest: id(req.digest) };
}
export type ApplyReq = TauriCommandArgs["review_prepare_apply"]["req"];

export function decodePrepareQuote(value: unknown, request: PrepareReq) {
  const quote = object(value, "quoteId digest lines");
  const expected = new Set<string>();
  const detailed = new Set<string>();
  for (const item of request.items) {
    if (item.outline) expected.add(targetKey(item.materialId, null));
    for (const physical of item.pages) expected.add(targetKey(item.materialId, physical));
    for (const p of item.detailPages ?? []) detailed.add(targetKey(item.materialId, p));
  }
  const lines = list(quote.lines, (raw) => {
    const line = withOptionals(raw, "materialId kind page promptTokens completionTokens costCny targets", "detail");
    const target = prepareTarget(line);
    const key = targetKey(target.materialId, target.page);
    if (!expected.delete(key) || ("detail" in line && line.detail !== true) || detailed.has(key) !== (line.detail === true))
      invalid();
    const targets = list(line.targets, (model) => {
      const t = object(model, "providerId modelId");
      return { providerId: id(t.providerId), modelId: id(t.modelId) };
    });
    unique(targets.map((t) => JSON.stringify(t)));
    if (target.kind === "outline") checkModel(request.modelOverride, targets);
    const costCny = line.costCny;
    const promptTokens = count(line.promptTokens);
    const completionTokens = count(line.completionTokens);
    if (!targets.length) {
      // A recovered target has a verified output and only needs publication.
      if (promptTokens !== 0 || completionTokens !== 0 || costCny !== 0) invalid();
    } else if (!promptTokens || !completionTokens || (costCny !== null &&
        (typeof costCny !== "number" || !Number.isFinite(costCny) || costCny < 0 ||
          costCny > Number.MAX_SAFE_INTEGER))) invalid();
    return { ...target, promptTokens, completionTokens, costCny, targets, ...(line.detail === true && { detail: true }) };
  });
  if (!lines.length || expected.size) invalid();
  count(lines.reduce((sum, line) => sum + line.promptTokens + line.completionTokens, 0));
  return { quoteId: id(quote.quoteId), digest: id(quote.digest), lines };
}
export type PrepareQuote = ReturnType<typeof decodePrepareQuote>;

export function decodeApplyResult(value: unknown) {
  const items = list(object(value, "items").items, (raw) => {
    const result = object(raw, "materialId kind page status code");
    const status = choice(result.status, "done", "failed", "skipped");
    const code = optional(result.code);
    if (status === "done" ? code !== null : !code || !/^[a-z][a-z0-9_]{0,95}$/.test(code)) invalid();
    return { ...prepareTarget(result), status, code };
  });
  if (!items.length) invalid();
  unique(items.map((item) => targetKey(item.materialId, item.page)));
  return { items };
}
export type ApplyResult = ReturnType<typeof decodeApplyResult>;

export type ReviewGuideStateReq = TauriCommandArgs["review_guide_state"]["req"] & {
  artifactId: string | null;
};
export type ReviewAttemptEventReq = TauriCommandArgs["review_attempt_event"]["req"] & {
  artifactId: string | null;
  cardKey: string | null;
  kind: "read" | "hint" | "reveal" | "submit" | "selfGrade";
  answerJson?: string;
  score?: number;
};
export type ReviewGradeQuoteReq = TauriCommandArgs["review_grade_quote"]["req"];
export type ReviewGradeApplyReq = TauriCommandArgs["review_grade_apply"]["req"];
export type ReviewStagesReq = TauriCommandArgs["review_stages"]["req"];
export type RetestRequest = TauriCommandArgs["review_retest_quote"]["req"] & {
  difficulty?: "basic" | "intermediate" | "challenge";
};
export type ReviewRetestApplyReq = TauriCommandArgs["review_retest_apply"]["req"];
export type ReviewRetestStartReq = TauriCommandArgs["review_retest_start"]["req"];

function nullableId(value: unknown) {
  return value === null ? null : id(value);
}
function scoreSource(value: unknown) {
  return value === null ? null : choice(value, "objective", "self", "ai");
}
function distinctIds(value: unknown, allowEmpty = false) {
  const ids = list(value, id);
  if (!allowEmpty && !ids.length) invalid();
  unique(ids);
  return ids;
}
export function decodeGuideCard(value: unknown) {
  const fields = "cardKey questionId sessionId attemptId status assisted score source feedback answerJson rubric answerKey";
  const uncertain = isObject(value) && Object.hasOwn(value, "gradeUncertain");
  const explained = isObject(value) && Object.hasOwn(value, "explanation");
  const c = object(value, fields + (uncertain ? " gradeUncertain" : "") + (explained ? " explanation" : ""));
  const status = choice(c.status, "new", "started", "submitted", "graded");
  const sessionId = nullableId(c.sessionId), attemptId = nullableId(c.attemptId);
  const score = c.score, source = scoreSource(c.source);
  const answerJson = optional(c.answerJson), answerKey = optional(c.answerKey);
  const feedback = optional(c.feedback), rubric = optional(c.rubric);
  const submitted = status === "submitted" || status === "graded";
  if (
    (uncertain && (c.gradeUncertain !== true || !submitted || source === "objective")) ||
    (explained && !answerKey?.trim()) ||
    typeof c.assisted !== "boolean" ||
    (status === "new") !== (sessionId === null) ||
    submitted !== (attemptId !== null) || submitted !== (answerJson !== null) ||
    (status === "graded") !== (source !== null) ||
    (status === "graded") !== (score !== null) ||
    (status !== "graded" && feedback !== null) ||
    (status === "new" && c.assisted) ||
    (!submitted && !c.assisted && (rubric !== null || answerKey !== null)) ||
    (score !== null && (typeof score !== "number" || !Number.isFinite(score) || score < 0 || score > 1))
  ) invalid();
  if (answerJson !== null) {
    try { JSON.parse(answerJson); } catch { invalid(); }
  }
  return {
    cardKey: id(c.cardKey), questionId: id(c.questionId), sessionId, attemptId,
    status, assisted: c.assisted, score, source, feedback, answerJson, rubric, answerKey,
    ...(uncertain ? { gradeUncertain: true as const } : {}),
    ...(explained ? { explanation: id(c.explanation) } : {}),
  };
}
export type GuideCardState = ReturnType<typeof decodeGuideCard>;
export function decodeGuideCards(value: unknown) {
  const cards = list(value, decodeGuideCard);
  unique(cards.map((card) => card.cardKey));
  return cards;
}
export function decodeStages(value: unknown) {
  const stages = list(value, (entry) => {
    const fields = "kpId stage source attemptId evidenceIds dueAt needsPractice ruleVersion";
    const resumable = isObject(entry) && Object.hasOwn(entry, "retestBatchIds");
    const s = object(entry, resumable ? fields + " retestBatchIds" : fields);
    if (typeof s.needsPractice !== "boolean") invalid();
    const stage = choice(s.stage, "unseen", "read", "assisted", "independent", "transfer", "retained");
    const source = scoreSource(s.source), attemptId = nullableId(s.attemptId);
    const evidenceIds = distinctIds(s.evidenceIds, true);
    const dueAt = s.dueAt === null ? null : count(s.dueAt);
    const graded = stage !== "unseen" && stage !== "read";
    const independent = graded && stage !== "assisted";
    const paired = stage === "transfer" || stage === "retained";
    if (graded !== (source !== null) || (evidenceIds.at(-1) ?? null) !== attemptId ||
      independent !== (dueAt !== null) || evidenceIds.length !== (paired ? 2 : graded ? 1 : 0)) invalid();
    return {
      kpId: id(s.kpId), stage, source, attemptId, evidenceIds, dueAt,
      needsPractice: s.needsPractice, ruleVersion: id(s.ruleVersion),
      ...(resumable ? { retestBatchIds: distinctIds(s.retestBatchIds) } : {}),
    };
  });
  unique(stages.map((stage) => stage.kpId));
  return stages;
}
export type StageView = ReturnType<typeof decodeStages>[number];

function usage(value: Record<string, unknown>) {
  const targets = list(value.targets, (entry) => {
    const t = object(entry, "providerId modelId");
    return { providerId: id(t.providerId), modelId: id(t.modelId) };
  });
  unique(targets.map((t) => JSON.stringify(t)));
  const promptTokens = count(value.promptTokens), completionTokens = count(value.completionTokens);
  count(promptTokens + completionTokens);
  const costCny = value.costCny;
  if (costCny !== null && (typeof costCny !== "number" || !Number.isFinite(costCny) ||
    costCny < 0 || costCny > Number.MAX_SAFE_INTEGER)) invalid();
  if (targets.length ? !promptTokens || !completionTokens : promptTokens || completionTokens || costCny !== 0)
    invalid();
  return { promptTokens, completionTokens, costCny, targets };
}
export type ReviewUsage = ReturnType<typeof usage>;
export function decodeGradeQuote(value: unknown) {
  const q = object(value, "promptTokens completionTokens costCny targets quoteId attemptIds");
  const amounts = usage(q);
  if (!amounts.targets.length) invalid();
  return { ...amounts, quoteId: id(q.quoteId), attemptIds: distinctIds(q.attemptIds) };
}
export type GradeQuote = ReturnType<typeof decodeGradeQuote>;
export function decodeGradeItems(value: unknown) {
  const items = list(value, (entry) => {
    const item = object(entry, "attemptId status code card");
    const attemptId = id(item.attemptId), code = nullableId(item.code);
    const status = choice(item.status, "done", "failed", "skipped");
    const card = item.card === null ? null : decodeGuideCard(item.card);
    if ((status === "done") !== (code === null) || (status === "done") !== (card !== null) ||
      (card && (card.attemptId !== attemptId || card.status !== "graded" || card.source !== "ai"))) invalid();
    return { attemptId, status, code, card };
  });
  if (!items.length) invalid();
  unique(items.map((item) => item.attemptId));
  return items;
}
export type GradeItem = ReturnType<typeof decodeGradeItems>[number];
export function decodeRetestQuote(value: unknown) {
  const q = object(value, "promptTokens completionTokens costCny targets quoteId available missing");
  const amounts = usage(q);
  const available = count(q.available), missing = count(q.missing);
  count(available + missing, 1);
  if (!missing && amounts.targets.length) invalid();
  return { ...amounts, quoteId: id(q.quoteId), available, missing };
}
export type RetestQuote = ReturnType<typeof decodeRetestQuote>;
export function decodeRetestBatch(value: unknown) {
  const b = object(value, "batchId ready missing code");
  return { batchId: id(b.batchId), ready: count(b.ready), missing: count(b.missing), code: nullableId(b.code) };
}
export type RetestBatch = ReturnType<typeof decodeRetestBatch>;
export function decodeRetestStart(value: unknown) {
  return { questionIds: distinctIds(object(value, "questionIds").questionIds) };
}
export type RetestStart = ReturnType<typeof decodeRetestStart>;

function requireSelection(expected: readonly string[], actual: string[]) {
  if (actual.length !== expected.length || actual.some((id, i) => id !== expected[i])) invalid();
}

function withOptionals(value: unknown, required: string, ...keys: string[]) {
  if (!isObject(value)) invalid();
  return object(value, [required, ...keys.filter((key) => Object.hasOwn(value, key))].join(" "));
}

function calendarDay(value: unknown) {
  const day = id(value);
  if (!/^\d{4}-\d{2}-\d{2}$/.test(day)) invalid();
  const date = new Date(day + "T00:00:00Z");
  return Number.isFinite(date.getTime()) && date.toISOString().startsWith(day) ? day : invalid();
}
function minutes(value: unknown, min = 0) {
  const n = count(value, min);
  return n <= 1440 ? n : invalid();
}
function flag(value: unknown) {
  return typeof value === "boolean" ? value : invalid();
}
function timedActivity(a: Record<string, unknown>) {
  const startMinute = a.startMinute === null ? null : count(a.startMinute);
  const duration = minutes(a.minutes, 1);
  if ((startMinute ?? 0) + duration > 1440) invalid();
  return { occurrenceKey: id(a.occurrenceKey), day: calendarDay(a.day), startMinute, minutes: duration };
}

function decodeGoal(value: unknown) {
  const g = withOptionals(value, "courseId planId goal examDay focusKpIds", "examMinute");
  return {
    courseId: id(g.courseId), planId: id(g.planId), goal: choice(g.goal, "pass", "highScore", "coverage"),
    examDay: calendarDay(g.examDay), focusKpIds: distinctIds(g.focusKpIds, true),
    ...("examMinute" in g ? { examMinute: g.examMinute === null ? null : minutes(g.examMinute, 1) } : {}),
  };
}
function decodeDay(value: unknown) {
  const d = object(value, "day totalMinutes allocations");
  const allocations = list(d.allocations, (item) => {
    const a = object(item, "courseId lockedMinutes requestedMinutes");
    return {
      courseId: id(a.courseId),
      lockedMinutes: a.lockedMinutes === null ? null : minutes(a.lockedMinutes),
      requestedMinutes: a.requestedMinutes === null ? null : minutes(a.requestedMinutes),
    };
  });
  unique(allocations.map((a) => a.courseId));
  return { day: calendarDay(d.day), totalMinutes: minutes(d.totalMinutes), allocations };
}
export function decodePlanDraft(value: unknown) {
  const d = withOptionals(value, "courses days moves version", "confirmedLegacyTaskIds");
  const courses = list(d.courses, decodeGoal);
  const days = list(d.days, decodeDay);
  const moves = list(d.moves, (item) => timedActivity(object(item, "occurrenceKey day startMinute minutes")));
  unique(courses.map((c) => c.courseId));
  unique(days.map((d) => d.day));
  unique(moves.map((m) => m.occurrenceKey));
  return {
    courses, days, moves, version: id(d.version),
    ...("confirmedLegacyTaskIds" in d ? { confirmedLegacyTaskIds: distinctIds(d.confirmedLegacyTaskIds, true) } : {}),
  };
}
function decodeScheduled(value: unknown) {
  const t = withOptionals(value, "occurrenceKey day courseId planIds kpId stage minutes startMinute manual completed",
    "taskId", "legacy", "completedDay", "completedDayEstimated");
  return {
    ...timedActivity(t), courseId: id(t.courseId), planIds: distinctIds(t.planIds), kpId: nullableId(t.kpId),
    stage: choice(t.stage, "preview", "learn", "practice", "mistakes", "review"),
    manual: flag(t.manual), completed: flag(t.completed),
    ...("taskId" in t ? { taskId: nullableId(t.taskId) } : {}),
    ...("legacy" in t ? { legacy: flag(t.legacy) } : {}),
    ...("completedDay" in t ? { completedDay: t.completedDay === null ? null : calendarDay(t.completedDay) } : {}),
    ...("completedDayEstimated" in t ? { completedDayEstimated: flag(t.completedDayEstimated) } : {}),
  };
}
function decodeDayAllocation(value: unknown) {
  const d = object(value, "day totalMinutes unallocatedMinutes allocations");
  const allocations = list(d.allocations, (item) => {
    const a = object(item, "courseId minutes committedMinutes scheduledMinutes frozen");
    // Conflict previews can report a committed total above the daily limit.
    return {
      courseId: id(a.courseId), minutes: count(a.minutes), committedMinutes: count(a.committedMinutes),
      scheduledMinutes: count(a.scheduledMinutes), frozen: flag(a.frozen),
    };
  });
  unique(allocations.map((a) => a.courseId));
  return { day: calendarDay(d.day), totalMinutes: minutes(d.totalMinutes),
    unallocatedMinutes: minutes(d.unallocatedMinutes), allocations };
}
function decodeCursor(value: unknown) {
  if (value === null) return null;
  const c = object(value, "materialId revision chapterId page");
  if ((c.chapterId === null) === (c.page === null)) invalid();
  return { materialId: id(c.materialId), revision: id(c.revision), chapterId: nullableId(c.chapterId),
    page: c.page === null ? null : page(c.page) };
}
export function decodePlanState(value: unknown) {
  const p = withOptionals(value, "version digest draft modes tasks omitted conflicts", "dayAllocations");
  const modes = list(p.modes, (entry) => {
    const m = object(entry, "courseId mode cursor");
    return { courseId: id(m.courseId), mode: choice(m.mode, "goal", "classroom", "free"), cursor: decodeCursor(m.cursor) };
  });
  const tasks = list(p.tasks, decodeScheduled);
  unique(modes.map((m) => m.courseId));
  unique(tasks.map((t) => t.occurrenceKey));
  const omitted = list(p.omitted, (entry) => {
    const o = object(entry, "courseId kpId minutes reason");
    return { courseId: id(o.courseId), kpId: nullableId(o.kpId), minutes: count(o.minutes, 1),
      reason: choice(o.reason, "capacity", "prerequisite", "deadline", "outsideScope") };
  });
  const conflicts = list(p.conflicts, (entry) => {
    const c = object(entry, "day courseId shortfallMinutes reason occurrenceKeys");
    return { day: calendarDay(c.day), courseId: nullableId(c.courseId), shortfallMinutes: count(c.shortfallMinutes),
      reason: choice(c.reason, "locked", "completed", "manual", "overlap", "staleCursor"),
      occurrenceKeys: distinctIds(c.occurrenceKeys, true) };
  });
  const dayAllocations = "dayAllocations" in p ? list(p.dayAllocations, decodeDayAllocation) : undefined;
  if (dayAllocations) unique(dayAllocations.map((d) => d.day));
  return { version: id(p.version), digest: id(p.digest), draft: decodePlanDraft(p.draft), modes, tasks, omitted,
    conflicts, ...(dayAllocations ? { dayAllocations } : {}) };
}
export type PlanDraft = ReturnType<typeof decodePlanDraft>;
export type CourseGoal = PlanDraft["courses"][number];
export type DayInput = PlanDraft["days"][number];
export type Allocation = DayInput["allocations"][number];
export type Move = PlanDraft["moves"][number];
export type PlanState = ReturnType<typeof decodePlanState>;
export type CourseMode = PlanState["modes"][number];
export type Cursor = NonNullable<CourseMode["cursor"]>;
export type Scheduled = PlanState["tasks"][number];
export type Omitted = PlanState["omitted"][number];
export type Conflict = PlanState["conflicts"][number];
export type ReviewPlanStateReq = TauriCommandArgs["review_plan_state"]["req"];
export type ReviewPlanApplyReq = Omit<TauriCommandArgs["review_plan_apply"]["req"], "draft"> & { draft: PlanDraft };

export type ReviewCourseModeReq = Required<TauriCommandArgs["review_course_mode"]["req"]> &
  CourseMode & { goal: CourseGoal | null; days: DayInput[] };

export function decodeCourseModeReq(value: unknown): ReviewCourseModeReq {
  const req = object(value, "courseId planId mode cursor version goal days");
  const courseId = id(req.courseId);
  const planId = nullableId(req.planId);
  const mode = choice(req.mode, "free", "classroom", "goal");
  const cursor = decodeCursor(req.cursor);
  const goal = req.goal === null ? null : decodeGoal(req.goal);
  const days = list(req.days, decodeDay);
  unique(days.map((d) => d.day));
  if (mode !== "free" && planId === null) invalid();
  if ((mode === "classroom") !== (cursor !== null)) invalid();
  if (mode === "free" && (goal || days.length)) invalid();
  if (mode === "goal" && !goal) invalid();
  if (goal && (goal.courseId !== courseId || goal.planId !== planId)) invalid();
  if (days.some((day) => day.allocations.some((a) => a.courseId !== courseId))) invalid();
  return { courseId, planId, mode, cursor, version: id(req.version), goal, days };
}

function scheduleInput(req: PlanDraft) {
  const draft = decodePlanDraft(req);
  if (!draft.days.length || !draft.courses.length) invalid();
  return draft;
}

export interface ReviewPort {
  reviewCourseMode(req: ReviewCourseModeReq): Promise<PlanState>;
  reviewPlanState(req: ReviewPlanStateReq): Promise<PlanState>;
  reviewPlanPreview(req: PlanDraft): Promise<PlanState>;
  reviewPlanApply(req: ReviewPlanApplyReq): Promise<PlanState>;
  reviewGuideState(req: ReviewGuideStateReq): Promise<GuideCardState[]>;
  reviewAttemptEvent(req: ReviewAttemptEventReq): Promise<GuideCardState>;
  reviewGradeQuote(req: ReviewGradeQuoteReq): Promise<GradeQuote>;
  reviewGradeApply(req: ReviewGradeApplyReq): Promise<GradeItem[]>;
  reviewStages(req: ReviewStagesReq): Promise<StageView[]>;
  reviewRetestQuote(req: RetestRequest): Promise<RetestQuote>;
  reviewRetestApply(req: ReviewRetestApplyReq): Promise<RetestBatch>;
  reviewRetestStart(req: ReviewRetestStartReq): Promise<RetestStart>;
  reviewTranscriptGet(req: TranscriptReq): Promise<TranscriptResult>;
  reviewTranscriptSave(input: TranscriptSave): Promise<TranscriptResult>;
  reviewChapterSave(req: ChapterReq): Promise<SourceSummary>;
  reviewPrepareEstimate(req: PrepareReq): Promise<PrepareQuote>;
  reviewPrepareApply(req: ApplyReq): Promise<ApplyResult>;
  reviewBundleCreate(req: BundleReq): Promise<Course>;
  reviewSourceList(req: SourceListReq): Promise<SourceSummary[]>;
  reviewImageGet(req: ImageReq): Promise<{ dataUri: string }>;
  reviewEstimate(req: ReviewDraft): Promise<ReviewQuote>;
  reviewStart(req: ReviewStart, onEvent: (event: TaskEvent) => void): Promise<TaskView>;
}
export const reviewApi: ReviewPort = {
  async reviewCourseMode(req) {
    return decodePlanState(await invoke<unknown>("review_course_mode", { req: decodeCourseModeReq(req) }));
  },
  async reviewPlanState(req) {
    object(req, "courseIds planIds");
    const courseIds = distinctIds(req.courseIds, true);
    const planIds = distinctIds(req.planIds, true);
    if (!courseIds.length && !planIds.length) invalid();
    return decodePlanState(await invoke<unknown>("review_plan_state", { req: { courseIds, planIds } }));
  },
  async reviewPlanPreview(req) {
    return decodePlanState(await invoke<unknown>("review_plan_preview", { req: scheduleInput(req) }));
  },
  async reviewPlanApply(req) {
    object(req, "draft digest");
    const draft = scheduleInput(req.draft);
    return decodePlanState(await invoke<unknown>("review_plan_apply", { req: { draft, digest: id(req.digest) } }));
  },
  async reviewGuideState(req) {
    const rows = decodeGuideCards(await invoke<unknown>("review_guide_state", { req }));
    if (req.questionIds) {
      requireSelection(req.questionIds, rows.map((row) => row.questionId));
      if (rows.some((row) => row.cardKey !== row.questionId)) invalid();
    }
    return rows;
  },
  async reviewAttemptEvent(req) {
    const row = decodeGuideCard(await invoke<unknown>("review_attempt_event", { req }));
    if (row.questionId !== req.questionId || row.sessionId !== req.sessionId ||
      row.cardKey !== (req.cardKey ?? req.questionId)) invalid();
    return row;
  },
  async reviewGradeQuote(req) {
    const quote = decodeGradeQuote(await invoke<unknown>("review_grade_quote", { req }));
    requireSelection(req.attemptIds, quote.attemptIds);
    return quote;
  },
  async reviewGradeApply(req) {
    const rows = decodeGradeItems(await invoke<unknown>("review_grade_apply", { req }));
    requireSelection(req.attemptIds, rows.map((row) => row.attemptId));
    return rows;
  },
  async reviewStages(req) {
    const rows = decodeStages(await invoke<unknown>("review_stages", { req }));
    requireSelection([...new Set(req.kpIds)], rows.map((row) => row.kpId));
    return rows;
  },
  async reviewRetestQuote(req) {
    const quote = decodeRetestQuote(await invoke<unknown>("review_retest_quote", { req }));
    if (quote.available + quote.missing !== req.count || (req.existingOnly && quote.targets.length)) invalid();
    return quote;
  },
  async reviewRetestApply(req) {
    return decodeRetestBatch(await invoke<unknown>("review_retest_apply", { req }));
  },
  async reviewRetestStart(req) {
    return decodeRetestStart(await invoke<unknown>("review_retest_start", { req }));
  },
  async reviewTranscriptGet(input) {
    const req = transcriptReq(input);
    return transcriptResult(await invoke<unknown>("review_transcript_get", { req }), req);
  },
  async reviewTranscriptSave(input) {
    const args = object(input, "req text");
    const req = transcriptReq(args.req);
    const text = id(args.text).trim();
    if (!validCorrection(text)) invalid();
    return transcriptResult(await invoke<unknown>("review_transcript_save", { req, text }), req, text);
  },
  async reviewChapterSave(input) {
    const req = decodeChapterReq(input);
    const saved = decodeSource(await invoke<unknown>("review_chapter_save", { req }));
    if (saved.materialId !== req.materialId || !saved.chapters.some((chapter) =>
      chapter.origin === "manual" && chapter.title === req.title.trim() &&
      chapter.startPage === req.startPage && chapter.endPage === req.endPage
    )) invalid();
    return saved;
  },
  async reviewPrepareEstimate(input) {
    const req = decodePrepareReq(input);
    return decodePrepareQuote(await invoke<unknown>("review_prepare_estimate", { req }), req);
  },
  async reviewPrepareApply(input) {
    const req = decodeApplyReq(input);
    return decodeApplyResult(await invoke<unknown>("review_prepare_apply", { req }));
  },
  reviewBundleCreate: (req) => invoke<Course>("review_bundle_create", { req }),
  async reviewSourceList(req) {
    const expected = [...new Set(req.materialIds)];
    const result = decodeSourceList(await invoke<unknown>("review_source_list", { req }));
    if (
      result.length !== expected.length ||
      result.some((item, i) => item.materialId !== expected[i])
    ) invalid();
    return result;
  },
  async reviewImageGet(req) {
    const image = object(await invoke<unknown>("review_image_get", { req }), "dataUri");
    const dataUri = id(image.dataUri);
    if (!/^data:image\/(?:png|jpeg|gif|webp|bmp);base64,[A-Za-z0-9+/]+={0,2}$/.test(dataUri)) invalid();
    return { dataUri };
  },
  async reviewEstimate(req) {
    const result = decodeReviewQuote(await invoke<unknown>("review_estimate", { req }));
    checkModel(req.modelOverride, result.targets);
    return result;
  },
  reviewStart(req, onEvent) {
    const channel = new Channel<TaskEvent>();
    channel.onmessage = onEvent;
    return invoke<TaskView>("review_start", { req, onEvent: channel });
  },
};
