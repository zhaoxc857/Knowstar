import { useCallback, useEffect, useMemo, useState } from "react";
import type { QuestionView } from "@/lib/ipc";
import type { GuideCardState } from "@/lib/reviewIpc";
import { clearPractice, readPractice, savePractice, type PracticePosition } from "@/lib/studyResume";

export type PracticeScope = {
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  kpId?: string | null;
  retestBatchId?: string;
};

export function quizContext(scope: PracticeScope, workspace: string | null, pathname: string) {
  const { courseId, materialId, planId, kpId, retestBatchId } = scope;
  const scopeKind: PracticePosition["scopeKind"] = planId ? "plan" : materialId ? "material" : "course";
  const scopeId = planId || materialId || courseId;
  if (!workspace || !scopeId || (retestBatchId && !kpId)) return null;
  const route = planId ? "/plans/" + encodeURIComponent(planId)
    : materialId && (pathname === "/files" || !courseId) ? "/files"
    : "/courses/" + encodeURIComponent(courseId!);
  const scopeKey = [workspace, scopeKind, scopeId, retestBatchId ?? null, kpId ?? null];
  return {
    workspace, scopeKind, scopeId, retestBatchId, kpId,
    key: (id: string) => "knowstar.practice.draft.v1:" + JSON.stringify([...scopeKey, id]),
    position(questionId: string, questionIds: string[], title: string) {
      const search = new URLSearchParams({ tab: "practice", resume: "1", questionId });
      if (materialId && !planId) search.set("materialId", materialId);
      if (kpId && retestBatchId) {
        search.set("kpId", kpId);
        search.set("retestBatchId", retestBatchId);
      }
      return { scopeKind, scopeId, questionIds, questionId, title,
        href: route + "?" + search.toString(), retestBatchId, kpId };
    },
  };
}
export type QuizContext = ReturnType<typeof quizContext>;

const empty = {
  selectedSingle: "",
  selectedMulti: [] as string[],
  textAnswer: "",
  previewOverride: null as boolean | null,
  selfScore: "",
};
type Answer = typeof empty;
type Draft = {
  answer: Answer;
  question: string;
  // Only a deliberate retry may supersede the matching graded attempt.
  retryOf: string | null;
  scoring: string | null;
  revision: string;
};
type Entry = Draft & { status: "saved" | "restored" | "failed" };

function identity(q: QuestionView) {
  return JSON.stringify([q.id, q.courseId, q.materialId, q.kind, q.updatedAt, q.stem, q.options]);
}

function filled(value: Answer) {
  return !!(value.textAnswer || value.selectedSingle || value.selectedMulti.length || value.selfScore);
}

function read(key: string): Entry | undefined {
  try {
    const data: Draft = JSON.parse(localStorage.getItem(key) ?? "null");
    const a = data?.answer;
    if (!a || typeof data.question !== "string" || typeof data.revision !== "string" ||
        !(data.retryOf === null || typeof data.retryOf === "string") ||
        !(data.scoring === null || typeof data.scoring === "string") ||
        typeof a.selectedSingle !== "string" || typeof a.textAnswer !== "string" ||
        typeof a.selfScore !== "string" || !Array.isArray(a.selectedMulti) ||
        !a.selectedMulti.every(x => typeof x === "string") ||
        !(a.previewOverride === null || typeof a.previewOverride === "boolean") || !filled(a)) return;
    return { ...data, status: "restored" };
  } catch { return; }
}

function remove(key: string, revision: string) {
  try {
    // A late submit must never remove a newer draft in a reopened quiz.
    if (read(key)?.revision === revision) localStorage.removeItem(key);
    return true;
  } catch { return false; }
}

function matches(entry: Entry, card?: GuideCardState | null) {
  if (card?.status === "submitted") return entry.scoring === card.attemptId;
  if (card?.status === "graded") return !!entry.retryOf && entry.retryOf === card.attemptId;
  return !entry.scoring;
}

export function useQuizProgress({
  context, questionIds, id, question, cards, ready, remote, restart,
}: {
  context: QuizContext;
  questionIds: string[];
  id: string;
  question?: QuestionView;
  cards: Map<string, GuideCardState>;
  ready: boolean;
  remote?: GuideCardState;
  restart: () => void;
}) {
  // QuizRunner is keyed by workspace and scope. Only the active question's
  // content is fetched. Inactive entries supply the draft badges on the sheet.
  const [entries, setEntries] = useState(() => {
    const map = new Map<string, Entry>();
    if (context) for (const qid of questionIds) {
      const value = read(context.key(qid));
      if (value) map.set(qid, value);
    }
    return map;
  });
  const card = cards.get(id);
  const stored = entries.get(id);
  const fingerprint = useMemo(() => question && identity(question), [question]);
  const valid = stored && stored.question === fingerprint && matches(stored, card);
  const entry = valid && (ready || stored.status !== "restored") ? stored : undefined;
  const answer = entry?.answer ?? empty;
  const [discardError, setDiscardError] = useState<string | null>(null);
  const discard = useCallback(() => {
    if (!stored) return;
    const removed = !context || remove(context.key(id), stored.revision);
    setDiscardError(removed ? null : id);
    setEntries(previous => {
      if (previous.get(id) !== stored) return previous;
      const next = new Map(previous);
      next.delete(id);
      return next;
    });
  }, [context, id, stored]);
  useEffect(() => {
    if (!stored || !ready || !question) return;
    if (!valid) discard();
    else if (card?.status === "graded") restart();
  }, [stored, ready, question, valid, discard, card?.status, restart]);

  const updateDraft = useCallback((patch: Partial<Answer>) => {
    if (!fingerprint) return;
    const value = { ...answer, ...patch };
    const draft: Draft = {
      answer: value, question: fingerprint, revision: crypto.randomUUID(),
      retryOf: remote?.status === "graded" ? remote.attemptId : null,
      scoring: card?.status === "submitted" ? card.attemptId : null,
    };
    let status: Entry["status"] = "failed";
    if (context) {
      const key = context.key(id);
      try {
        if (filled(value)) localStorage.setItem(key, JSON.stringify(draft));
        else localStorage.removeItem(key);
        status = "saved";
      } catch {
        if (stored) remove(key, stored.revision);
      }
    }
    setDiscardError(null);
    setEntries(previous => new Map(previous).set(id, { ...draft, status }));
  }, [answer, card, context, fingerprint, id, remote, stored]);

  const drafts = new Set<string>();
  for (const [qid, value] of entries) {
    if (filled(value.answer) && matches(value, cards.get(qid)) && (qid !== id || valid)) drafts.add(qid);
  }
  const next = questionIds.find(qid => qid !== id &&
    (cards.get(qid)?.status !== "graded" || drafts.has(qid)));
  const target = card?.status === "graded" && !drafts.has(id) ? next : id;
  const title = target === id ? question?.stem.slice(0, 100) : "";
  const hasDraft = !!entry;
  const record = useCallback((questionId: string | undefined, label: string) => {
    if (!context) return;
    if (questionId) {
      savePractice(context.workspace, context.position(questionId, questionIds, label));
    } else {
      const saved = readPractice(context.workspace);
      if (saved && saved.scopeId === context.scopeId && saved.scopeKind === context.scopeKind &&
          saved.retestBatchId === context.retestBatchId && questionIds.includes(saved.questionId)) {
        clearPractice(context.workspace, saved.questionId);
      }
    }
  }, [context, questionIds]);
  useEffect(() => {
    if (ready && question?.id === id) record(target, title ?? "");
  }, [ready, question?.id, id, target, title, record, hasDraft]);

  function committed(result: GuideCardState) {
    discard();
    if (!context || result.status !== "graded") return;
    const saved = readPractice(context.workspace);
    if (saved?.href !== context.position(id, questionIds, "").href ||
        saved.questionIds.join("\0") !== questionIds.join("\0") ||
        read(context.key(id))) return;
    record(next, "");
  }
  return { answer, updateDraft, drafts, committed, discard,
    status: filled(answer) ? entry?.status : discardError === id ? "discardFailed" : undefined };
}
