import { studyShortcut, useStudyArea } from "@/features/studyCapture/areas";
import {
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
} from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useInRouterContext, useLocation, useNavigate } from "react-router";
import { studyState, studyTarget, type StudyOrigin } from "@/components/learning/StudyNavigation";
import {
  AlertCircle,
  ArrowLeft,
  CheckCircle2,
  ChevronLeft,
  ChevronRight,
  Eye,
  Flag,
  Send,
  Sparkles,
} from "lucide-react";
import type { TFunction } from "i18next";
import { useTranslation } from "react-i18next";
import { DocRenderer } from "@/components/DocRenderer";
import { DocExcerpt } from "@/components/DocExcerpt";
import { mayContainMath } from "@/components/studyMath";
import { SpecializedAgentModal } from "@/features/tutor/SpecializedAgentModal";
import { Badge, Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input, Label, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { GradeSelection } from "./GradeSelection";
import { PracticeSource } from "./PracticeSource";
import { useReviewAttempt } from "./useReviewAttempt";
import { AnswerSheet } from "./AnswerSheet";
import { quizContext, useQuizProgress, type PracticeScope, type QuizContext } from "./quizProgress";
import { useWorkspaceInfo } from "@/lib/studyResume";
import { api, type AttemptView, type KnowledgePointView } from "@/lib/ipc";
import { invalidateAfterPracticeAttempt } from "@/lib/learningCacheSync";
import {
  hasOpenModalDialog,
  isImeComposing,
  isInteractiveControlTarget,
  isShortcutBlocked,
} from "@/lib/learningShortcuts";
import { cn } from "@/lib/utils";

export interface QuizRunnerProps {
  practiceScope?: PracticeScope;
  questionIds: string[];
  initialQuestionId?: string | null;
  kpById: Map<string, KnowledgePointView>;
  onBackToBank: () => void;
  /** One locally graded verification question inside a review sprint. */
  sprint?: {
    onPendingChange: (pending: boolean) => void;
    onAnswered: () => void;
    continueLabel: string;
    unavailableLabel: string;
  };
}

function buildOptionPrefixRegex(letter: string): RegExp {
  return new RegExp(
    `^(?:[（(]${letter}[）)]\\s*|${letter}\\s*[、：）]\\s*|${letter}\\s*[.:)](?:\\s+|$))`,
  );
}

export function stripRedundantOptionPrefix(
  raw: string,
  letter: string,
  allOptions?: readonly string[],
): string {
  const trimmed = raw.trim();
  if (!/^[A-Z]$/.test(letter)) return trimmed;
  const re = buildOptionPrefixRegex(letter);
  if (!re.test(trimmed)) return trimmed;

  if (allOptions && allOptions.length >= 2) {
    let matchedCount = 0;
    let firstMatchesA = false;
    for (let i = 0; i < allOptions.length; i += 1) {
      const expected = String.fromCharCode(65 + i);
      if (!/^[A-Z]$/.test(expected)) continue;
      if (buildOptionPrefixRegex(expected).test(allOptions[i].trim())) {
        matchedCount += 1;
        if (i === 0) firstMatchesA = true;
      }
    }
    if (matchedCount < 2 || (!firstMatchesA && matchedCount < allOptions.length - 1)) {
      return trimmed;
    }
  }

  const stripped = trimmed.replace(re, "").trim();
  return stripped.length > 0 ? stripped : trimmed;
}

function resolveTfOption(choiceOptions: readonly string[], targetBool: boolean): string {
  const matcher = targetBool ? /^(true|t|正确|对|是|1)$/ : /^(false|f|错误|错|否|0)$/;
  for (let i = 0; i < choiceOptions.length; i += 1) {
    const letter = String.fromCharCode(65 + i);
    const stripped = stripRedundantOptionPrefix(choiceOptions[i], letter, choiceOptions)
      .trim()
      .toLowerCase();
    if (matcher.test(stripped)) {
      return choiceOptions[i];
    }
  }
  return targetBool ? (choiceOptions[0] ?? "True") : (choiceOptions[1] ?? "False");
}

function localizeObjectiveFeedback(raw: string, t: TFunction): string {
  const trimmed = raw.trim();
  if (trimmed === "Correct" || trimmed === "Correct.") {
    return t("practice.runner.objectiveCorrectFeedback");
  }
  const incMatch = /^Incorrect\.\s*Reference answer:\s*(.+)$/is.exec(trimmed);
  if (incMatch) {
    return t("practice.runner.objectiveIncorrectFeedback", { answer: incMatch[1].trim() });
  }
  return raw;
}

function submittedText(raw: string | null) {
  if (!raw) return "";
  try {
    const answer = JSON.parse(raw);
    if (typeof answer === "string") return answer;
    if (typeof answer?.text === "string") return answer.text;
  } catch { return raw; }
  return raw;
}

function submittedChoices(raw: string | null) {
  if (!raw) return [];
  try {
    const answer = JSON.parse(raw);
    const value = answer?.selected ?? answer;
    return Array.isArray(value) ? value : [value];
  } catch {
    return [raw];
  }
}

function SubmittedAnswer({ value }: { value: string | null }) {
  const { t } = useTranslation();
  return (
    <div>
      <strong>{t("review.v1.guideOriginal")}</strong>
      <div className="max-w-full overflow-x-auto whitespace-pre-wrap break-words py-1">
        <DocExcerpt text={submittedText(value)} />
      </div>
    </div>
  );
}

export function QuizRunner(props: QuizRunnerProps) {
  const routed = useInRouterContext();
  if (routed && props.practiceScope && !props.sprint) {
    return <WorkspaceQuiz {...props} practiceScope={props.practiceScope} />;
  }
  return <QuizBody {...props} context={null} />;
}

function WorkspaceQuiz(props: QuizRunnerProps & { practiceScope: PracticeScope }) {
  const info = useWorkspaceInfo();
  const workspace = info.data?.dataDir || null;
  const location = useLocation();
  const { pathname } = location;
  const navigate = useNavigate();
  const { t } = useTranslation();
  const { courseId, materialId, planId, kpId, retestBatchId } = props.practiceScope;
  const context = useMemo(() => quizContext({ courseId, materialId, planId, kpId, retestBatchId }, workspace, pathname),
    [courseId, materialId, planId, kpId, retestBatchId, workspace, pathname]);
  if (info.isPending) {
    return <p role="status">{t("common.loading")}</p>;
  }
  return <QuizBody key={context?.key("")} {...props} context={context}
    onConcept={retestBatchId ? undefined : (kp, origin) => void navigate(
      studyTarget(pathname, "knowledgePoints", materialId, { kpId: kp.id }), { state: studyState(location, origin) },
    )} />;
}

function QuizBody({
  questionIds,
  initialQuestionId,
  kpById,
  onBackToBank,
  sprint,
  context,
  onConcept,
  practiceScope,
}: QuizRunnerProps & { context: QuizContext; onConcept?: (kp: KnowledgePointView, origin: StudyOrigin) => void }) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const runnerId = useId();
  const answerId = `quiz-answer-${runnerId}`;

  const [activeQuestionId, setActiveQuestionId] = useState<string | null>(() => {
    if (initialQuestionId && questionIds.includes(initialQuestionId)) {
      return initialQuestionId;
    }
    return questionIds[0] ?? null;
  });

  const appliedInitialIdRef = useRef<string | null>(
    initialQuestionId && questionIds.includes(initialQuestionId) ? initialQuestionId : null,
  );

  useEffect(() => {
    if (questionIds.length === 0) {
      appliedInitialIdRef.current = null;
      if (activeQuestionId !== null) setActiveQuestionId(null);
      return;
    }
    if (initialQuestionId !== appliedInitialIdRef.current) {
      if (initialQuestionId) {
        if (questionIds.includes(initialQuestionId)) {
          appliedInitialIdRef.current = initialQuestionId;
          setActiveQuestionId(initialQuestionId);
          return;
        }
      } else {
        appliedInitialIdRef.current = null;
      }
    }
    if (!activeQuestionId || !questionIds.includes(activeQuestionId)) {
      setActiveQuestionId(questionIds[0]);
    }
  }, [activeQuestionId, initialQuestionId, questionIds]);

  const rawIndex = activeQuestionId ? questionIds.indexOf(activeQuestionId) : -1;
  const index = rawIndex >= 0 ? rawIndex : 0;
  const currentQuestionId = questionIds[index] ?? "";
  const questionStart = useRef<HTMLDivElement>(null);
  const currentQuestionIdRef = useRef(currentQuestionId);
  currentQuestionIdRef.current = currentQuestionId;

  const questionQuery = useQuery({
    queryKey: ["question", currentQuestionId],
    queryFn: () => api.questionGet(currentQuestionId),
    enabled: Boolean(currentQuestionId),
  });

  // When switching from a long bank or attempt history, bring the question and controls into view.
  useEffect(() => {
    if (questionQuery.data?.id === currentQuestionId) {
      questionStart.current?.scrollIntoView?.({ block: "nearest" });
    }
  }, [currentQuestionId, questionQuery.data?.id]);

  const attemptsQuery = useQuery({
    queryKey: ["attempts", { questionId: currentQuestionId }],
    queryFn: () => api.attemptsList({ questionId: currentQuestionId }),
    enabled: !sprint && Boolean(currentQuestionId),
  });

  const guide = useQuery({
    queryKey: ["reviewGuideState", { questionIds: [currentQuestionId] }],
    queryFn: () => api.reviewGuideState({ artifactId: null, questionIds: [currentQuestionId] }),
    enabled: !sprint && Boolean(currentQuestionId),
    retry: false,
  });
  const {card,send,pending,restart,error:reviewError} = useReviewAttempt({
    questionId:currentQuestionId, artifactId:null, cardKey:null, state:guide.data?.[0]
  });
  const [sprintAttempt, setSprintAttempt] = useState<AttemptView | null>(null);
  const [submitError, setSubmitError] = useState<string | null>(null);

  const group = useQuery({
    queryKey: ["reviewGuideState", { questionIds }],
    queryFn: () => api.reviewGuideState({ artifactId: null, questionIds }),
    enabled: questionIds.length > 1,
    retry: false,
  });
  const cards = new Map((group.data ?? []).map(item => [item.questionId, item]));
  if (card) cards.set(currentQuestionId, card);
  const { answer, drafts, updateDraft, discard, status, committed } = useQuizProgress({
    context, questionIds, id: currentQuestionId, question: questionQuery.data,
    cards, ready: guide.isSuccess, remote: guide.data?.[0], restart,
  });
  const { selectedSingle, selectedMulti, textAnswer, previewOverride, selfScore } = answer;
  const showMathPreview = previewOverride ?? mayContainMath(textAnswer);
  const labels = new Map<string, string>();
  const uncertainIds = new Set<string>();
  questionIds.forEach((id, i) => {
    const item = cards.get(id);
    if (item?.attemptId && item.source !== "objective") {
      labels.set(item.attemptId, String(i + 1));
      if (item.gradeUncertain) uncertainIds.add(item.attemptId);
    }
  });
  const [appealingAttemptId, setAppealingAttemptId] = useState<string | null>(null);
  const [appealReason, setAppealReason] = useState("");
  const [appealError, setAppealError] = useState<string | null>(null);
  const [socraticOpen, setSocraticOpen] = useState(false);

  useEffect(() => {
    setSprintAttempt(null);
    setSubmitError(null);
    setAppealingAttemptId(null);
    setAppealReason("");
    setAppealError(null);
    setSocraticOpen(false);
  }, [currentQuestionId]);

  const { mutate: submitSprint, isPending: sprintPending } = useMutation({
    mutationFn: ({ questionId, answerJson }: { questionId: string; answerJson: string }) =>
      api.questionSubmitAttempt(questionId, answerJson),
    onMutate: () => {
      setSubmitError(null);
      sprint?.onPendingChange(true);
    },
    onSettled: () => sprint?.onPendingChange(false),
    onSuccess: async (attempt, variables) => {
      if (currentQuestionIdRef.current === variables.questionId) {
        setSprintAttempt(attempt);
        sprint?.onAnswered();
      }
      await Promise.all([
        invalidateAfterPracticeAttempt(qc, variables.questionId),
        qc.invalidateQueries({ queryKey: ["attempts", { questionId: variables.questionId }] }),
      ]);
    },
    onError: (err, variables) => {
      if (currentQuestionIdRef.current === variables.questionId) {
        setSubmitError(errorText(err));
      }
    },
  });

  const appealMutation = useMutation({
    mutationFn: ({
      attemptId,
      reason,
    }: {
      attemptId: string;
      reason: string;
      questionId: string;
    }) => api.attemptAppeal(attemptId, reason),
    onMutate: () => setAppealError(null),
    onSuccess: async (_updated, variables) => {
      if (currentQuestionIdRef.current === variables.questionId) {
        setAppealingAttemptId(null);
        setAppealReason("");

      }
      await Promise.all([
        invalidateAfterPracticeAttempt(qc, variables.questionId),
        qc.invalidateQueries({ queryKey: ["attempts", { questionId: variables.questionId }] }),
      ]);
    },
    onError: (err, variables) => {
      if (currentQuestionIdRef.current === variables.questionId) {
        setAppealError(errorText(err));
      }
    },
  });

  const q = questionQuery.data;
  const attempts = attemptsQuery.data ?? [];

  const isSubjective =
    q?.kind === "short_answer" || q?.kind === "calculation" || q?.kind === "proof";
  const isSingleChoice = q?.kind === "single_choice" || q?.kind === "mcq" || q?.kind === "tf";
  const isMultiChoice = q?.kind === "multi_choice";
  const isTextEntryKind = q?.kind === "fill_blank" || isSubjective;
  const unavailable = Boolean(sprint && q && (q.source !== "variant" ||
    !(isSingleChoice || isMultiChoice || q.kind === "fill_blank")));

  const choiceOptions = useMemo(() => {
    if (!q) return [];
    if (q.options.length > 0) return q.options;
    return q.kind === "tf" ? ["True", "False"] : [];
  }, [q]);

  const isSubmittingCurrentQuestion = sprint ? sprintPending : pending;
  const frozen = !sprint && (card?.status === "submitted" || card?.status === "graded");
  const frozenText = frozen && isTextEntryKind;
  const latestAttempt = sprint ? sprintAttempt : card?.status === "graded" ? attempts.find(a=>a.id===card.attemptId) ?? {
    questionId:card.questionId, score:card.score ?? 0, maxScore:1, feedback:card.feedback ?? "",
    gradingMode:card.source==="ai"?"rubric":card.source, mistakeId:null,
    rubricBreakdown:[], isCorrect:(card.score ?? 0)>=0.8,
  } : undefined;
  const legacyAvailable =
    guide.isSuccess && !card?.sessionId && !guide.data[0]?.sessionId && Boolean(q?.answerKey);
  const isAppealingCurrentQuestion =
    appealMutation.isPending && appealMutation.variables?.questionId === q?.id;
  const studyArea = useStudyArea(q && !isSubmittingCurrentQuestion && !isAppealingCurrentQuestion && !unavailable ? {
    kind: "practice", entityId: q.id, courseId: q.courseId, materialId: q.materialId,
  } : null);

  const hasAnswer = isSingleChoice
    ? Boolean(selectedSingle.trim())
    : isMultiChoice
      ? selectedMulti.length > 0
      : Boolean(textAnswer.trim());

  const hasLatestResult = Boolean(q && latestAttempt && latestAttempt.questionId === q.id);
  const origin: StudyOrigin | undefined = q && onConcept && !isSubmittingCurrentQuestion && !isAppealingCurrentQuestion
    ? { kind: "question", questionId: q.id, questionIds } : undefined;
  const locked = Boolean(sprint && (unavailable || hasLatestResult || isSubmittingCurrentQuestion));
  const answerLocked = locked || frozen || isSubmittingCurrentQuestion;
  const recordedChoices = frozen && !isTextEntryKind ? submittedChoices(card.answerJson) : null;

  const currentLearnerDraft = isSingleChoice
    ? selectedSingle.trim() || null
    : isMultiChoice
      ? selectedMulti.length > 0
        ? selectedMulti.join(", ")
        : null
      : textAnswer.trim() || null;



  const handleSubmit = useCallback(() => {
    if (!q || !hasAnswer || locked || frozen || isSubmittingCurrentQuestion) return;
    const answerJson = isSingleChoice
      ? JSON.stringify({ selected: selectedSingle })
      : isMultiChoice
        ? JSON.stringify({ selected: [...selectedMulti].sort() })
        : JSON.stringify({ text: textAnswer });
    setSubmitError(null);
    if (sprint) {
      submitSprint({ questionId: q.id, answerJson });
    } else {
      void send("submit", { answerJson }).then(committed).catch(() => {});
    }
  }, [
    hasAnswer,
    locked,
    isMultiChoice,
    isSingleChoice,
    send, frozen, isSubmittingCurrentQuestion, sprint, submitSprint,
    committed,
    q,
    selectedMulti,
    selectedSingle,
    textAnswer,
  ]);

  const toggleMultiOption = useCallback((opt: string) => {
    updateDraft({
      selectedMulti: selectedMulti.includes(opt)
        ? selectedMulti.filter(item => item !== opt)
        : [...selectedMulti, opt],
    });
  }, [selectedMulti, updateDraft]);

  const handleChoiceShortcutKey = useCallback(
    (key: string): boolean => {
      if (!q || answerLocked) return false;
      if (q.kind === "tf") {
        if (key === "1") {
          updateDraft({ selectedSingle: choiceOptions[0] ?? resolveTfOption(choiceOptions, true) });
          return true;
        }
        if (key === "2") {
          updateDraft({ selectedSingle: choiceOptions[1] ?? resolveTfOption(choiceOptions, false) });
          return true;
        }
        if (key === "t" || key === "T") {
          updateDraft({ selectedSingle: resolveTfOption(choiceOptions, true) });
          return true;
        }
        if (key === "f" || key === "F") {
          updateDraft({ selectedSingle: resolveTfOption(choiceOptions, false) });
          return true;
        }
        return false;
      }

      if (!isSingleChoice && !isMultiChoice) {
        return false;
      }

      let optionIdx = -1;
      if (/^[1-9]$/.test(key)) {
        optionIdx = Number(key) - 1;
      } else if (/^[a-fA-F]$/.test(key)) {
        optionIdx = key.toUpperCase().charCodeAt(0) - 65;
      }

      if (optionIdx < 0 || optionIdx >= choiceOptions.length) {
        return false;
      }

      const targetOpt = choiceOptions[optionIdx];
      if (isMultiChoice) {
        toggleMultiOption(targetOpt);
      } else {
        updateDraft({ selectedSingle: targetOpt });
      }
      return true;
    },
    [answerLocked, choiceOptions, isMultiChoice, isSingleChoice, q, toggleMultiOption, updateDraft],
  );

  const handleSubmitOrAdvanceOnEnter = useCallback((): boolean => {
    if (!hasLatestResult && hasAnswer && !isSubmittingCurrentQuestion) {
      handleSubmit();
      return true;
    }
    if (hasLatestResult && index < questionIds.length - 1) {
      setActiveQuestionId(questionIds[index + 1] ?? null);
      return true;
    }
    return false;
  }, [
    handleSubmit,
    hasAnswer,
    hasLatestResult,
    index,
    isSubmittingCurrentQuestion,
    questionIds,
  ]);

  useEffect(() => {
    if (!currentQuestionId || questionIds.length === 0 || !q || socraticOpen || locked) {
      return;
    }

    const onKeyDown = (e: KeyboardEvent) => {
      if (isShortcutBlocked(e)) {
        return;
      }

      // Several mistake cards can have an open retest. Only a single quiz can
      // safely accept page-wide shortcuts when focus is outside all of them.
      const target = e.target instanceof Element ? e.target : document.activeElement;
      const owner = target?.closest<HTMLElement>("[data-quiz-runner]");
      if (owner ? owner.dataset.quizRunner !== runnerId : document.querySelectorAll("[data-quiz-runner]").length > 1) {
        return;
      }

      if (e.key === "[" || e.key === "ArrowLeft") {
        if (index > 0) {
          e.preventDefault();
          setActiveQuestionId(questionIds[index - 1] ?? null);
        }
        return;
      }

      if (e.key === "]" || e.key === "ArrowRight") {
        if (index < questionIds.length - 1) {
          e.preventDefault();
          setActiveQuestionId(questionIds[index + 1] ?? null);
        }
        return;
      }

      if (e.key === "Enter") {
        const activeEl = typeof document !== "undefined" ? document.activeElement : null;
        if (isInteractiveControlTarget(e.target) || isInteractiveControlTarget(activeEl)) {
          return;
        }
        if (handleSubmitOrAdvanceOnEnter()) {
          studyShortcut(e, studyArea);
          e.preventDefault();
        }
        return;
      }

      if (handleChoiceShortcutKey(e.key)) {
        studyShortcut(e, studyArea);
        e.preventDefault();
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    currentQuestionId,
    handleChoiceShortcutKey,
    handleSubmitOrAdvanceOnEnter,
    index,
    locked,
    q,
    questionIds,
    runnerId,
    socraticOpen,
    studyArea,
  ]);

  if (!currentQuestionId || questionIds.length === 0) {
    return (
      <div className="space-y-3">
        <Button type="button" variant="outline" size="sm" onClick={onBackToBank}>
          <ArrowLeft className="size-4" />
          {t("practice.runner.backToBank")}
        </Button>
      </div>
    );
  }

  const formatChoiceDisplay = (opt: string, letter: string): string => {
    const stripped = stripRedundantOptionPrefix(opt, letter, choiceOptions);
    if (q?.kind !== "tf") return stripped;
    const normalized = stripped.trim().toLowerCase();
    if (/^(true|t|正确|对|是)$/.test(normalized)) {
      return t("practice.runner.tfTrue");
    }
    if (/^(false|f|错误|错|否)$/.test(normalized)) {
      return t("practice.runner.tfFalse");
    }
    return stripped;
  };

  const handleChoiceInputKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (
      e.defaultPrevented ||
      isImeComposing(e.nativeEvent) ||
      e.ctrlKey ||
      e.metaKey ||
      e.altKey ||
      socraticOpen ||
      hasOpenModalDialog()
    ) {
      return;
    }
    if (e.key === "[") {
      if (index > 0) {
        e.preventDefault();
        setActiveQuestionId(questionIds[index - 1] ?? null);
      }
      return;
    }
    if (e.key === "]") {
      if (index < questionIds.length - 1) {
        e.preventDefault();
        setActiveQuestionId(questionIds[index + 1] ?? null);
      }
      return;
    }
    if (e.key === "Enter") {
      if (handleSubmitOrAdvanceOnEnter()) {
        e.preventDefault();
      }
      return;
    }
    if (handleChoiceShortcutKey(e.key)) {
      e.preventDefault();
    }
  };

  const handleFillBlankKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (e.defaultPrevented || isImeComposing(e.nativeEvent) || socraticOpen || hasOpenModalDialog()) {
      return;
    }
    const isModEnter = e.key === "Enter" && (e.ctrlKey || e.metaKey) && !e.altKey;
    const isPlainEnter =
      e.key === "Enter" && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey;
    if ((isModEnter || isPlainEnter) && hasAnswer && !isSubmittingCurrentQuestion) {
      e.preventDefault();
      handleSubmit();
    }
  };

  const handleSubjectiveKeyDown = (e: ReactKeyboardEvent<HTMLTextAreaElement>) => {
    if (e.defaultPrevented || isImeComposing(e.nativeEvent) || socraticOpen || hasOpenModalDialog()) {
      return;
    }
    if (e.key === "Enter" && (e.ctrlKey || e.metaKey) && !e.altKey) {
      if (hasAnswer && !isSubmittingCurrentQuestion) {
        e.preventDefault();
        handleSubmit();
      }
    }
  };

  return (
    <div
      data-quiz-runner={runnerId}
      tabIndex={-1}
      data-study-area={studyArea}
      className="min-w-0 space-y-4 [overflow-wrap:anywhere]"
      data-testid="practice-quiz-runner"
    >
      {!sprint && <div className="ks-glass-chrome flex flex-wrap items-center justify-between gap-2 rounded-2xl border border-border p-3">
        <Button type="button" variant="ghost" size="sm" onClick={onBackToBank}>
          <ArrowLeft className="size-4" />
          {t("practice.runner.backToBank")}
        </Button>

        <div className="flex flex-col items-center gap-0.5 text-xs font-medium">
          <span>
            {t("practice.runner.progress", {
              current: index + 1,
              total: questionIds.length,
            })}
          </span>
          <span className="hidden text-[11px] font-normal text-muted-foreground @min-[820px]/practice:inline">
            {t("practice.shortcuts.barHint")}
          </span>
        </div>

        <div className="flex items-center gap-1.5">
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="quiz-prev-btn"
            title={t("practice.shortcuts.prevHint")}
            disabled={index <= 0}
            onClick={() => setActiveQuestionId(questionIds[Math.max(0, index - 1)] ?? null)}
          >
            <ChevronLeft className="size-4" />
            <span>{t("practice.runner.prev")}</span>
            <kbd
              aria-hidden="true"
              className="hidden rounded border border-border/70 bg-muted/60 px-1 py-0.5 font-mono text-[10px] leading-none text-muted-foreground @min-[640px]/practice:inline"
            >
              ←
            </kbd>
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="quiz-next-btn"
            title={t("practice.shortcuts.nextHint")}
            disabled={index >= questionIds.length - 1}
            onClick={() =>
              setActiveQuestionId(questionIds[Math.min(questionIds.length - 1, index + 1)] ?? null)
            }
          >
            <span>{t("practice.runner.next")}</span>
            <ChevronRight className="size-4" />
            <kbd
              aria-hidden="true"
              className="hidden rounded border border-border/70 bg-muted/60 px-1 py-0.5 font-mono text-[10px] leading-none text-muted-foreground @min-[640px]/practice:inline"
            >
              →
            </kbd>
          </Button>
        </div>
      </div>}

      {!sprint && (
        <AnswerSheet ids={questionIds} current={currentQuestionId} cards={cards} drafts={drafts}
          go={setActiveQuestionId} />
      )}
      {questionQuery.isLoading ? (
        <div className="py-8 text-center text-sm text-muted-foreground">{t("common.loading")}</div>
      ) : questionQuery.error ? (
        <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
          {errorText(questionQuery.error)}
        </div>
      ) : unavailable ? (
        <p role="alert" className="text-sm text-muted-foreground">{sprint?.unavailableLabel}</p>
      ) : q ? (
        <>
          <Card ref={questionStart} className="scroll-mt-20" data-testid={`quiz-question-${q.id}`}>
            <CardHeader className="pb-3">
              <div className="flex flex-wrap items-center gap-1.5">
                <Badge>{t(`practice.kinds.${q.kind}`)}</Badge>
                <Badge className="bg-muted">
                  {t(`practice.generate.difficulties.${q.difficulty}`)}
                </Badge>
                {q.kpIds.map((kid) => {
                  const kp = kpById.get(kid);
                  return kp ? (
                    <Badge key={kid} className="max-w-full whitespace-normal [overflow-wrap:anywhere] border-primary/30 bg-primary/10 text-primary">
                      {origin && onConcept && (hasLatestResult || card?.assisted) && kp.courseId === q.courseId &&
                        (!kp.materialId || kp.materialId === q.materialId)
                        ? <button type="button" className="text-left underline underline-offset-2"
                            onClick={() => onConcept(kp, origin)}><DocExcerpt text={kp.title} /></button>
                        : <DocExcerpt text={kp.title} />}
                    </Badge>
                  ) : null;
                })}
              </div>
            </CardHeader>

            <CardContent className="space-y-4">
              <DocRenderer content={q.stem} autoResolveCitations={false} />
              {!sprint && !frozen && !hasLatestResult && q.source === "ai" && (
                <PracticeSource key={q.id} question={q} origin={origin} kpById={kpById} hint={{
                  assisted: Boolean(card?.assisted),
                  pending: pending || guide.isFetching || !guide.isSuccess,
                  request: () => send("hint"),
                }} />
              )}

              <div className="space-y-2">
                {!frozenText && <div className="flex flex-wrap items-center justify-between gap-2">
                  <Label htmlFor={isTextEntryKind ? answerId : undefined}>{t("practice.runner.answerLabel")}</Label>
                  {isTextEntryKind && (
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      aria-pressed={showMathPreview}
                      onClick={() => updateDraft({ previewOverride: !showMathPreview })}
                    >
                      <Eye className="size-3.5" />
                      {t("practice.runner.mathPreviewToggle")}
                    </Button>
                  )}
                </div>}

                {isSingleChoice && (
                  <div className="space-y-2.5">
                    {choiceOptions.map((opt, idx) => {
                      const letter = String.fromCharCode(65 + idx);
                      const checked = recordedChoices ? recordedChoices.includes(opt) : selectedSingle === opt;
                      const displayOpt = formatChoiceDisplay(opt, letter);
                      return (
                        <label
                          key={`${idx}-${opt}`}
                          className={cn(
                            "flex cursor-pointer items-start gap-2.5 rounded-lg border px-3.5 py-3 text-sm transition-colors",
                            checked ? "border-primary bg-primary/5" : "border-border hover:bg-muted/40",
                          )}
                        >
                          <input
                            type="radio"
                            disabled={answerLocked}
                            name={`q-${runnerId}-${q.id}`}
                            checked={checked}
                            onChange={() => updateDraft({ selectedSingle: opt })}
                            onKeyDown={handleChoiceInputKeyDown}
                            className="mt-1 shrink-0"
                          />
                          <span className="mt-0.5 shrink-0 font-semibold text-muted-foreground">
                            {letter}.
                          </span>
                          <div className="min-w-0 flex-1">
                            <DocRenderer content={displayOpt} autoResolveCitations={false} inline />
                          </div>
                          {idx < 9 && (
                            <kbd
                              aria-hidden="true"
                              className="mt-0.5 shrink-0 rounded border border-border/70 bg-muted/50 px-1.5 py-0.5 font-mono text-[10px] leading-none text-muted-foreground"
                            >
                              {idx + 1}
                            </kbd>
                          )}
                        </label>
                      );
                    })}
                  </div>
                )}

                {isMultiChoice && (
                  <div className="space-y-2.5">
                    {choiceOptions.map((opt, idx) => {
                      const letter = String.fromCharCode(65 + idx);
                      const checked = (recordedChoices ?? selectedMulti).includes(opt);
                      const displayOpt = stripRedundantOptionPrefix(opt, letter, choiceOptions);
                      return (
                        <label
                          key={`${idx}-${opt}`}
                          className={cn(
                            "flex cursor-pointer items-start gap-2.5 rounded-lg border px-3.5 py-3 text-sm transition-colors",
                            checked ? "border-primary bg-primary/5" : "border-border hover:bg-muted/40",
                          )}
                        >
                          <input
                            type="checkbox"
                            disabled={answerLocked}
                            checked={checked}
                            onChange={() => toggleMultiOption(opt)}
                            onKeyDown={handleChoiceInputKeyDown}
                            className="mt-1 shrink-0"
                          />
                          <span className="mt-0.5 shrink-0 font-semibold text-muted-foreground">
                            {letter}.
                          </span>
                          <div className="min-w-0 flex-1">
                            <DocRenderer content={displayOpt} autoResolveCitations={false} inline />
                          </div>
                          {idx < 9 && (
                            <kbd
                              aria-hidden="true"
                              className="mt-0.5 shrink-0 rounded border border-border/70 bg-muted/50 px-1.5 py-0.5 font-mono text-[10px] leading-none text-muted-foreground"
                            >
                              {idx + 1}
                            </kbd>
                          )}
                        </label>
                      );
                    })}
                  </div>
                )}

                {!frozen && q.kind === "fill_blank" && (
                  <div className="space-y-1.5">
                    <Input
                      id={answerId}
                      disabled={answerLocked}
                      value={textAnswer}
                      onChange={(e) => updateDraft({ textAnswer: e.target.value })}
                      onKeyDown={handleFillBlankKeyDown}
                      placeholder={t("practice.runner.answerPlaceholder")}
                    />
                    <p className="text-[11px] text-muted-foreground">
                      {t("practice.shortcuts.textSubmitHint")}
                    </p>
                  </div>
                )}

                {!frozen && isSubjective && (
                  <Textarea
                    id={answerId}
                    className="max-h-[45vh] @max-[640px]/practice:h-24"
                    rows={5}
                    disabled={answerLocked}
                    value={textAnswer}
                    onChange={(e) => updateDraft({ textAnswer: e.target.value })}
                    onKeyDown={handleSubjectiveKeyDown}
                    placeholder={t("practice.runner.answerPlaceholder")}
                  />
                )}
                {isTextEntryKind && !frozen && showMathPreview && textAnswer.trim() && (
                  <div data-testid="quiz-draft-preview" className="max-h-64 overflow-auto rounded-lg border border-border bg-muted/30 p-3">
                    {previewOverride === true ? (
                      <DocRenderer content={textAnswer} autoResolveCitations={false} />
                    ) : (
                      <DocExcerpt text={textAnswer} />
                    )}
                  </div>
                )}
              </div>

              {!sprint && practiceScope && status && (
                <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
                  <span role="status" data-testid="quiz-draft-status"
                    className={status === "failed" || status === "discardFailed" ? "text-destructive" : "text-muted-foreground"}>
                    {t(`practice.sheet.${status}`)}
                  </span>
                  {status !== "discardFailed" && (
                    <Button type="button" size="sm" variant="ghost" data-testid="quiz-discard-draft"
                      disabled={isSubmittingCurrentQuestion} onClick={discard}>
                      {t("practice.sheet.discard")}
                    </Button>
                  )}
                </div>
              )}

              {(submitError || reviewError) && (
                <div
                  role="alert"
                  className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
                >
                  {submitError ?? errorText(reviewError)}
                </div>
              )}

              <div className="flex flex-wrap items-center gap-3">
                {!frozenText && <Button
                  type="button"
                  data-testid="quiz-submit-btn"
                  title={
                    isTextEntryKind
                      ? t("practice.shortcuts.submitTextKeyHint")
                      : t("practice.shortcuts.submitHint")
                  }
                  disabled={!hasAnswer || isSubmittingCurrentQuestion || locked || frozen}
                  onClick={handleSubmit}
                >
                  <Send className="size-4" />
                  <span>
                    {isSubmittingCurrentQuestion
                      ? t("practice.runner.submitting")
                      : t("practice.runner.submit")}
                  </span>
                  <kbd
                    aria-hidden="true"
                    className="rounded border border-primary-foreground/30 bg-primary-foreground/15 px-1.5 py-0.5 font-mono text-[10px] leading-none"
                  >
                    {isTextEntryKind ? "Ctrl+Enter" : "Enter"}
                  </kbd>
                </Button>}
                {!sprint && !frozen && !(latestAttempt && latestAttempt.questionId === q.id) && (
                  <Button
                    type="button"
                    variant="outline"
                    data-testid="quiz-socratic-hint-btn"
                    disabled={pending}
                    onClick={() => { void send("hint").then(()=>{
                      if (currentQuestionIdRef.current===q.id) setSocraticOpen(true);
                    }).catch(()=>{}); }}
                  >
                    <Sparkles className="size-4 text-amber-500" />
                    {t("agentsLearning.socraticHintTrigger")}
                  </Button>
                )}
                {card?.status==="graded" && <Button variant="outline" onClick={()=>{
                  restart();
                  discard();
                }}>{t("practice.review.restart")}</Button>}
                {isSubmittingCurrentQuestion && isSubjective && (
                  <span className="text-xs text-muted-foreground">
                    {t("practice.runner.gradingInProgress")}
                  </span>
                )}
              </div>
            </CardContent>
          </Card>

          {card?.status==="submitted" && (
            <Card data-testid="quiz-self-grade"><CardContent className="space-y-3 pt-4">
              <Badge>{t("practice.review.submitted")}</Badge>
              <SubmittedAnswer value={card.answerJson} />
              {card.answerKey && <div>
                <strong>{t("practice.runner.referenceAnswer")}</strong>
                <DocRenderer content={card.answerKey} autoResolveCitations={false} />
              </div>}
              {card.answerKey && card.explanation && <div>
                <strong>{t("practice.runner.explanation")}</strong>
                <div className="[overflow-wrap:anywhere]"><DocExcerpt text={card.explanation} /></div>
              </div>}
              {card.rubric && <div>
                <strong>{t("review.v1.guideRubric")}</strong>
                <DocRenderer content={card.rubric} autoResolveCitations={false} />
              </div>}
              <Label>{t("practice.review.selfScore")}
                <Input type="number" min={0} max={1} step="any" value={selfScore}
                  data-testid="quiz-self-score" disabled={pending} onChange={e=>updateDraft({ selfScore: e.target.value })}/>
              </Label>
              <Button data-testid="quiz-self-submit" disabled={pending || !selfScore || !(+selfScore>=0 && +selfScore<=1)}
                onClick={()=>{void send("selfGrade",{score:+selfScore}).then(committed).catch(()=>{});}}>
                {t("practice.review.selfGrade")}
              </Button>
            </CardContent></Card>
          )}
          <GradeSelection
            attemptIds={[...labels.keys()]}
            labels={labels}
            uncertainIds={uncertainIds}
            onDone={() => {}}
          />
          <SpecializedAgentModal
            isOpen={socraticOpen}
            onClose={() => setSocraticOpen(false)}
            agentId="socratic-coach"
            scopeKind="course"
            scopeId={q.courseId}
            questionId={q.id}
            kpId={q.kpId ?? q.kpIds[0] ?? null}
            learnerDraft={currentLearnerDraft}
            title={t("agentsLearning.socraticBadge")}
          />

          {latestAttempt && latestAttempt.questionId === q.id && (
            <Card data-testid="quiz-latest-result">
              <CardHeader className="pb-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    {latestAttempt.isCorrect ? (
                      <Badge className="border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300">
                        <CheckCircle2 className="mr-1 size-3.5" />
                        {t("practice.runner.correct")}
                      </Badge>
                    ) : (
                      <Badge className="border-destructive/40 bg-destructive/10 text-destructive">
                        <AlertCircle className="mr-1 size-3.5" />
                        {t("practice.runner.incorrect")}
                      </Badge>
                    )}
                    <Badge className="bg-muted">
                      {t("practice.runner.scoreLabel", {
                        score: latestAttempt.score.toFixed(2).replace(/\.00$/, ""),
                        max: latestAttempt.maxScore,
                      })}
                    </Badge>
                    <Badge className="bg-muted">
                      {latestAttempt.gradingMode==="self" ? t("practice.review.self") : t(`practice.runner.gradingModes.${latestAttempt.gradingMode}`)}
                    </Badge>
                    {latestAttempt.mistakeId && (
                      <Badge className="border-amber-500/40 bg-amber-500/10 text-amber-800 dark:text-amber-300">
                        {t("practice.runner.addedToMistakes")}
                      </Badge>
                    )}
                  </div>
                </div>
              </CardHeader>
              <CardContent className="space-y-3 text-sm">
                {frozenText && card?.answerJson && <SubmittedAnswer value={card.answerJson} />}
                <div>
                  <p className="mb-1 text-xs font-medium text-muted-foreground">
                    {t("practice.runner.feedbackLabel")}
                  </p>
                  <DocRenderer
                    content={localizeObjectiveFeedback(latestAttempt.feedback, t)}
                    autoResolveCitations={false}
                    inline
                  />
                </div>

                {latestAttempt.rubricBreakdown.length > 0 && (
                  <div className="space-y-1.5">
                    <p className="text-xs font-medium text-muted-foreground">
                      {t("practice.runner.rubricTitle")}
                    </p>
                    <div className="space-y-2 rounded-lg border border-border p-3 text-xs">
                      {latestAttempt.rubricBreakdown.map((item, idx) => (
                        <div key={idx} className="flex flex-wrap items-start justify-between gap-2">
                          <div className="min-w-0 flex-1 space-y-0.5">
                            <div className="font-medium leading-relaxed">{item.criterion}</div>
                            {item.comment && (
                              <DocRenderer
                                content={item.comment}
                                autoResolveCitations={false}
                                inline
                                className="text-xs text-muted-foreground"
                              />
                            )}
                          </div>
                          <Badge className="bg-muted">
                            {t("practice.runner.rubricPoints", {
                              awarded: item.awardedPoints ?? 0,
                              max: item.maxPoints,
                            })}
                          </Badge>
                        </div>
                      ))}
                    </div>
                  </div>
                )}

                {(card?.answerKey || q.answerKey) && (
                  <div className="space-y-2 rounded-lg border border-border bg-muted/30 p-3.5 text-xs">
                    <div className="space-y-1">
                      <div className="font-semibold text-foreground">
                        {t("practice.runner.referenceAnswer")}
                      </div>
                      <DocRenderer
                        content={card?.answerKey || q.answerKey}
                        autoResolveCitations={false}
                        inline
                        className="text-xs"
                      />
                    </div>
                    {q.explanation && (
                      <div className="space-y-1 border-t border-border/60 pt-2 text-muted-foreground">
                        <div className="font-semibold text-foreground">
                          {t("practice.runner.explanation")}
                        </div>
                        <DocRenderer
                          content={q.explanation}
                          autoResolveCitations={false}
                          inline
                          className="text-xs text-muted-foreground"
                        />
                      </div>
                    )}
                  </div>
                )}
                <PracticeSource key={q.id} question={q} origin={origin} kpById={kpById} />
                {sprint && (
                  <Button type="button" disabled={isSubmittingCurrentQuestion} onClick={onBackToBank}>
                    {sprint.continueLabel}
                  </Button>
                )}
              </CardContent>
            </Card>
          )}

          {!sprint && <Card data-testid="attempt-history-card">
            <CardHeader className="pb-2">
              <CardTitle className="text-base">{t("practice.attempts.title")}</CardTitle>
            </CardHeader>
            <CardContent className="space-y-3">
              {attempts.length === 0 ? (
                <p className="text-sm text-muted-foreground">{t("practice.attempts.empty")}</p>
              ) : (
                attempts.map((a) => {
                  const origScore = a.originalScore ?? a.score;
                  const origFeedback = a.originalFeedback ?? a.feedback;
                  return (
                    <div
                      key={a.id}
                      data-testid={`attempt-card-${a.id}`}
                      className="space-y-2 rounded-lg border border-border p-3 text-sm"
                    >
                      <div className="flex flex-wrap items-center justify-between gap-2">
                        <div className="flex flex-wrap items-center gap-2">
                          <Badge className="bg-muted">
                            {t("practice.attempts.originalResult")}: {origScore} / {a.maxScore}
                          </Badge>
                          <Badge
                            className={
                              a.isCorrect
                                ? "border-emerald-500/40 bg-emerald-500/10 text-emerald-700 dark:text-emerald-300"
                                : "border-destructive/40 bg-destructive/10 text-destructive"
                            }
                          >
                            {a.isCorrect ? t("practice.runner.correct") : t("practice.runner.incorrect")}
                          </Badge>
                        </div>

                        {!legacyAvailable && a.id !== card?.attemptId && (
                          <span data-testid={`legacy-disabled-${a.id}`} className="text-xs text-muted-foreground">
                            {t("practice.review.legacyUnavailable")}
                          </span>
                        )}
                        {legacyAvailable && ["objective", "rubric"].includes(a.gradingMode) && <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          data-testid={`attempt-appeal-btn-${a.id}`}
                          onClick={() => {
                            setAppealError(null);
                            setAppealingAttemptId((prev) => (prev === a.id ? null : a.id));
                          }}
                        >
                          <Flag className="size-3.5" />
                          {t("practice.attempts.appealAction")}
                        </Button>}
                      </div>

                      <div className="text-xs text-muted-foreground">
                        <DocRenderer
                          content={localizeObjectiveFeedback(origFeedback, t)}
                          autoResolveCitations={false}
                          inline
                          className="text-xs text-muted-foreground"
                        />
                      </div>

                      {a.appealed && (
                        <div
                          data-testid={`attempt-appeal-result-${a.id}`}
                          className="space-y-1.5 rounded-md border border-primary/30 bg-primary/5 p-3 text-xs"
                        >
                          <div className="flex flex-wrap items-center justify-between gap-2 font-medium">
                            <span>{t("practice.attempts.appealResultTitle")}</span>
                            <span>
                              {t("practice.attempts.appealedScoreLabel", {
                                score: a.appealedScore ?? a.score,
                                max: a.maxScore,
                              })}
                            </span>
                          </div>
                          {a.appealReason && (
                            <p className="leading-relaxed text-muted-foreground">
                              {t("practice.attempts.appealReasonLabel")}: {a.appealReason}
                            </p>
                          )}
                          <DocRenderer
                            content={a.appealedFeedback ?? a.feedback}
                            autoResolveCitations={false}
                            inline
                            className="text-xs"
                          />
                        </div>
                      )}

                      {legacyAvailable && appealingAttemptId === a.id && (
                        <div className="space-y-2 border-t border-border pt-2">
                          <Label htmlFor={`appeal-reason-${runnerId}-${a.id}`} className="text-xs">
                            {t("practice.attempts.appealReasonLabel")}
                          </Label>
                          <Textarea
                            id={`appeal-reason-${runnerId}-${a.id}`}
                            rows={2}
                            value={appealReason}
                            onChange={(e) => setAppealReason(e.target.value)}
                            placeholder={t("practice.attempts.appealReasonPlaceholder")}
                          />
                          {appealError && (
                            <div
                              role="alert"
                              className="rounded border border-destructive/40 bg-destructive/10 p-2 text-xs text-destructive"
                            >
                              {appealError}
                            </div>
                          )}
                          <div className="flex items-center gap-2">
                            <Button
                              type="button"
                              size="sm"
                              data-testid={`attempt-appeal-submit-${a.id}`}
                              disabled={!appealReason.trim() || isAppealingCurrentQuestion}
                              onClick={() =>
                                appealMutation.mutate({
                                  attemptId: a.id,
                                  reason: appealReason.trim(),
                                  questionId: q.id,
                                })
                              }
                            >
                              {isAppealingCurrentQuestion
                                ? t("practice.attempts.appealing")
                                : t("practice.attempts.appealSubmit")}
                            </Button>
                            <Button
                              type="button"
                              variant="ghost"
                              size="sm"
                              onClick={() => setAppealingAttemptId(null)}
                            >
                              {t("common.cancel")}
                            </Button>
                          </div>
                        </div>
                      )}
                    </div>
                  );
                })
              )}
            </CardContent>
          </Card>}
        </>
      ) : null}
    </div>
  );
}
