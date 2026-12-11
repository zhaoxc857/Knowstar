import React, { useEffect, useMemo, useState } from "react";
import { getTemplateUi, resolveTemplateLang, type TemplateLang } from "../../shared/i18n";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { TemplateShell } from "../../shared/TemplateShell";
import { QUIZ_SAMPLE, type QuizData, type QuizQuestion } from "./sampleData";

function normalizeQuizData(raw: QuizData): QuizData {
  if (!raw || !Array.isArray(raw.questions) || raw.questions.length === 0) {
    return QUIZ_SAMPLE;
  }
  const questions: QuizQuestion[] = raw.questions.map((q) => ({
    id: typeof q.id === "string" && q.id.trim() ? q.id : undefined,
    type: q.type,
    prompt: typeof q.prompt === "string" ? q.prompt : "",
    options: Array.isArray(q.options) ? q.options : undefined,
    answer: q.answer,
    explanation: typeof q.explanation === "string" && q.explanation.trim() ? q.explanation : undefined,
    knowledgePoint:
      typeof q.knowledgePoint === "string" && q.knowledgePoint.trim() ? q.knowledgePoint : undefined,
  }));
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : "",
    subtitle: typeof raw.subtitle === "string" && raw.subtitle.trim() ? raw.subtitle : undefined,
    lang: typeof raw.lang === "string" && raw.lang.trim() ? raw.lang : undefined,
    questions,
  };
}

function getEffectiveOptions(q: QuizQuestion, lang: TemplateLang = "zh-CN"): string[] {
  if (q.type === "tf") {
    return Array.isArray(q.options) && q.options.length === 2
      ? q.options
      : [...getTemplateUi(lang).quiz.defaultTfOptions];
  }
  return Array.isArray(q.options) ? q.options : [];
}

function parseOptionIndexString(trimmed: string, optionsLen: number): number | null {
  if (trimmed.length === 0 || !/^\d+$/.test(trimmed)) {
    return null;
  }
  const asInt = Number(trimmed);
  if (Number.isInteger(asInt) && asInt >= 0 && asInt < optionsLen) {
    return asInt;
  }
  return null;
}

function resolveSingleTargetIndex(q: QuizQuestion, options: string[]): number {
  if (typeof q.answer === "number") {
    return Number.isInteger(q.answer) && q.answer >= 0 && q.answer < options.length ? q.answer : -1;
  }
  if (typeof q.answer === "string") {
    const trimmed = q.answer.trim();
    if (trimmed.length === 0) {
      return -1;
    }
    const numIdx = parseOptionIndexString(trimmed, options.length);
    if (numIdx !== null) {
      return numIdx;
    }
    if (/^[A-Za-z]$/.test(trimmed)) {
      const letterIdx = trimmed.toUpperCase().charCodeAt(0) - 65;
      if (letterIdx >= 0 && letterIdx < options.length) return letterIdx;
    }
    const idx = options.findIndex((o) => o.trim() === trimmed);
    if (idx >= 0) return idx;
  }
  return -1;
}

function resolveMultiTargetIndices(q: QuizQuestion, options: string[]): number[] {
  let rawList: Array<unknown>;
  if (Array.isArray(q.answer)) {
    rawList = q.answer;
  } else if (
    typeof q.answer === "string" &&
    q.answer.includes(",") &&
    options.findIndex((o) => o.trim() === String(q.answer).trim()) < 0
  ) {
    rawList = q.answer.split(",");
  } else {
    rawList = [q.answer];
  }

  const indices = new Set<number>();
  for (const item of rawList) {
    if (typeof item === "number") {
      if (Number.isInteger(item) && item >= 0 && item < options.length) {
        indices.add(item);
      }
    } else if (typeof item === "string") {
      const trimmed = item.trim();
      if (trimmed.length === 0) continue;
      const numIdx = parseOptionIndexString(trimmed, options.length);
      if (numIdx !== null) {
        indices.add(numIdx);
      } else if (/^[A-Za-z]$/.test(trimmed)) {
        const li = trimmed.toUpperCase().charCodeAt(0) - 65;
        if (li >= 0 && li < options.length) indices.add(li);
      } else {
        const idx = options.findIndex((o) => o.trim() === trimmed);
        if (idx >= 0) indices.add(idx);
      }
    }
  }
  return [...indices].sort((a, b) => a - b);
}

function interpretTfOptionBool(optText: string, optIdx: number): boolean {
  const s = optText.trim().toLowerCase();
  if (/^(false|错误|错|否)\b/.test(s)) return false;
  if (/^(true|正确|对|是)\b/.test(s)) return true;
  return optIdx === 0;
}

function normalizeTfBoolean(raw: unknown, customOptions?: string[]): boolean | null {
  if (typeof raw === "boolean") return raw;
  const hasCustomTwo = Array.isArray(customOptions) && customOptions.length === 2;
  if (typeof raw === "string") {
    const trimmed = raw.trim();
    if (trimmed.length === 0) return null;
    const lower = trimmed.toLowerCase();
    if (
      lower === "true" ||
      lower === "t" ||
      lower === "yes" ||
      lower === "y" ||
      lower === "正确" ||
      lower === "对" ||
      lower === "是"
    ) {
      return true;
    }
    if (
      lower === "false" ||
      lower === "f" ||
      lower === "no" ||
      lower === "n" ||
      lower === "错误" ||
      lower === "错" ||
      lower === "否"
    ) {
      return false;
    }
    if (hasCustomTwo) {
      if (customOptions[0].trim().toLowerCase() === lower) {
        return interpretTfOptionBool(customOptions[0], 0);
      }
      if (customOptions[1].trim().toLowerCase() === lower) {
        return interpretTfOptionBool(customOptions[1], 1);
      }
      if (lower === "0" || lower === "a") return interpretTfOptionBool(customOptions[0], 0);
      if (lower === "1" || lower === "b") return interpretTfOptionBool(customOptions[1], 1);
    } else {
      if (lower === "1" || lower === "a") return true;
      if (lower === "0" || lower === "b") return false;
    }
    return null;
  }
  if (typeof raw === "number" && Number.isInteger(raw)) {
    if (hasCustomTwo) {
      if (raw === 0 || raw === 1) return interpretTfOptionBool(customOptions[raw], raw);
    } else {
      if (raw === 1) return true;
      if (raw === 0) return false;
    }
  }
  return null;
}

function resolveTfAnswer(q: QuizQuestion): boolean | null {
  return normalizeTfBoolean(q.answer, q.options);
}

function resolveFillAnswers(q: QuizQuestion): string[] {
  if (Array.isArray(q.answer)) {
    return q.answer.map((a) => String(a).trim()).filter(Boolean);
  }
  return [String(q.answer ?? "").trim()].filter(Boolean);
}

type UserResponse = number | number[] | boolean | string;

function isQuestionAnswered(q: QuizQuestion, resp: UserResponse | undefined): boolean {
  if (resp === undefined) return false;
  if (q.type === "single") return typeof resp === "number";
  if (q.type === "multi") return Array.isArray(resp) && resp.length > 0;
  if (q.type === "tf") return normalizeTfBoolean(resp, q.options) !== null;
  if (q.type === "fill") return typeof resp === "string" && resp.trim().length > 0;
  return false;
}

function gradeQuestion(q: QuizQuestion, resp: UserResponse | undefined, lang: TemplateLang = "zh-CN"): boolean {
  if (!isQuestionAnswered(q, resp)) return false;
  const options = getEffectiveOptions(q, lang);
  if (q.type === "single") {
    const targetIdx = resolveSingleTargetIndex(q, options);
    return targetIdx >= 0 && resp === targetIdx;
  }
  if (q.type === "multi") {
    const expected = resolveMultiTargetIndices(q, options);
    const actual = Array.isArray(resp) ? [...resp].sort((a, b) => a - b) : [];
    return expected.length > 0 && expected.length === actual.length && expected.every((v, i) => v === actual[i]);
  }
  if (q.type === "tf") {
    const expectedTf = resolveTfAnswer(q);
    const actualTf = normalizeTfBoolean(resp, q.options);
    return expectedTf !== null && actualTf !== null && actualTf === expectedTf;
  }
  if (q.type === "fill") {
    const actual = String(resp).trim().toLowerCase();
    return resolveFillAnswers(q).some((ans) => ans.toLowerCase() === actual);
  }
  return false;
}

function formatExpectedAnswer(q: QuizQuestion, lang: TemplateLang = "zh-CN"): string {
  const options = getEffectiveOptions(q, lang);
  if (q.type === "single") {
    const idx = resolveSingleTargetIndex(q, options);
    return idx >= 0 ? options[idx] : String(q.answer);
  }
  if (q.type === "multi") {
    const idxs = resolveMultiTargetIndices(q, options);
    return idxs.map((i) => options[i]).join(" / ");
  }
  if (q.type === "tf") {
    const expected = resolveTfAnswer(q);
    if (expected === null) return String(q.answer);
    const matchIdx = options.findIndex((opt, i) => interpretTfOptionBool(opt, i) === expected);
    return matchIdx >= 0 ? options[matchIdx] : expected ? options[0] : options[1];
  }
  return resolveFillAnswers(q).join(" / ");
}

function formatUserResponse(
  q: QuizQuestion,
  resp: UserResponse | undefined,
  lang: TemplateLang = "zh-CN",
): string {
  const ui = getTemplateUi(lang).quiz;
  if (!isQuestionAnswered(q, resp)) return ui.unanswered;
  const options = getEffectiveOptions(q, lang);
  if (q.type === "single" && typeof resp === "number") return options[resp] ?? String(resp);
  if (q.type === "multi" && Array.isArray(resp)) return resp.map((i) => options[i] ?? String(i)).join(" / ");
  if (q.type === "tf") {
    const val = normalizeTfBoolean(resp, q.options);
    if (val !== null) {
      const matchIdx = options.findIndex((opt, i) => interpretTfOptionBool(opt, i) === val);
      return matchIdx >= 0 ? options[matchIdx] : val ? options[0] : options[1];
    }
  }
  return String(resp);
}

export interface QuizAppProps {
  initialData?: QuizData;
}

export const QuizApp: React.FC<QuizAppProps> = ({ initialData }) => {
  const data = useMemo(
    () =>
      normalizeQuizData(
        initialData ??
          readKsData<QuizData>(
            QUIZ_SAMPLE,
            (r) => Array.isArray(r.questions) && r.questions.length > 0,
          ),
      ),
    [initialData],
  );

  const lang = useMemo(
    () =>
      resolveTemplateLang(data, [
        data.title,
        data.subtitle,
        ...data.questions.slice(0, 6).flatMap((q) => [q.prompt, q.explanation, ...(q.options ?? [])]),
      ]),
    [data],
  );
  const ui = getTemplateUi(lang).quiz;
  const displayTitle = data.title || ui.defaultTitle;

  const [responses, setResponses] = useState<Record<number, UserResponse>>({});
  const [graded, setGraded] = useState<Record<number, boolean>>({});
  const [openExplanations, setOpenExplanations] = useState<Record<number, boolean>>({});
  const [wrongOnly, setWrongOnly] = useState(false);

  useEffect(() => {
    setResponses({});
    setGraded({});
    setOpenExplanations({});
    setWrongOnly(false);
  }, [data]);

  const summary = useMemo(() => {
    let gradedCount = 0;
    let correctCount = 0;
    const wrongIndices: number[] = [];
    data.questions.forEach((q, idx) => {
      if (graded[idx]) {
        gradedCount++;
        if (gradeQuestion(q, responses[idx], lang)) {
          correctCount++;
        } else {
          wrongIndices.push(idx);
        }
      }
    });
    return {
      total: data.questions.length,
      gradedCount,
      correctCount,
      wrongIndices,
    };
  }, [data.questions, graded, responses, lang]);

  const handleGradeOne = (idx: number) => {
    const q = data.questions[idx];
    if (!q || !isQuestionAnswered(q, responses[idx])) return;
    setGraded((prev) => ({ ...prev, [idx]: true }));
    setOpenExplanations((prev) => ({ ...prev, [idx]: true }));
  };

  const handleGradeAll = () => {
    const nextGraded: Record<number, boolean> = {};
    const nextExp: Record<number, boolean> = {};
    data.questions.forEach((_, idx) => {
      nextGraded[idx] = true;
      nextExp[idx] = true;
    });
    setGraded(nextGraded);
    setOpenExplanations(nextExp);
  };

  const handleReset = () => {
    setResponses({});
    setGraded({});
    setOpenExplanations({});
    setWrongOnly(false);
  };

  const toggleMultiOption = (qIdx: number, optIdx: number) => {
    setResponses((prev) => {
      const current = Array.isArray(prev[qIdx]) ? [...(prev[qIdx] as number[])] : [];
      const exists = current.includes(optIdx);
      const next = exists ? current.filter((i) => i !== optIdx) : [...current, optIdx];
      return { ...prev, [qIdx]: next };
    });
  };

  const displayedIndices = wrongOnly && summary.wrongIndices.length > 0
    ? summary.wrongIndices
    : data.questions.map((_, idx) => idx);

  const typeLabel: Record<QuizQuestion["type"], string> = ui.types;

  return (
    <TemplateShell
      title={displayTitle}
      subtitle={data.subtitle}
      badge={ui.badge(summary.total)}
      lang={lang}
      actions={
        <>
          <button type="button" className="ks-btn ks-btn-primary" onClick={handleGradeAll} data-testid="quiz-grade-all">
            {ui.gradeAll}
          </button>
          <button type="button" className="ks-btn" onClick={handleReset} data-testid="quiz-reset">
            {ui.reset}
          </button>
        </>
      }
    >
      <div
        className="ks-card"
        style={{ marginBottom: "16px", display: "flex", flexWrap: "wrap", gap: "12px", justifyContent: "space-between", alignItems: "center" }}
      >
        <div style={{ display: "flex", gap: "10px", flexWrap: "wrap", alignItems: "center" }}>
          <span className="ks-badge ks-badge-accent" data-testid="quiz-score">
            {ui.scoreSummary(summary.gradedCount, summary.total, summary.correctCount)}
          </span>
          {summary.gradedCount > 0 ? (
            <span className={`ks-badge ${summary.wrongIndices.length === 0 ? "ks-badge-success" : "ks-badge-danger"}`}>
              {ui.wrongCount(summary.wrongIndices.length)}
            </span>
          ) : null}
        </div>
        {summary.wrongIndices.length > 0 ? (
          <button
            type="button"
            className={`ks-btn ${wrongOnly ? "ks-btn-active" : ""}`}
            onClick={() => setWrongOnly((v) => !v)}
            data-testid="quiz-wrong-only"
          >
            {wrongOnly ? ui.showAllQuestions : ui.wrongOnlyBtn(summary.wrongIndices.length)}
          </button>
        ) : null}
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: "14px" }}>
        {displayedIndices.map((qIdx) => {
          const q = data.questions[qIdx];
          const resp = responses[qIdx];
          const answered = isQuestionAnswered(q, resp);
          const isGraded = Boolean(graded[qIdx]);
          const isCorrect = isGraded ? gradeQuestion(q, resp, lang) : false;
          const options = getEffectiveOptions(q, lang);
          const showExp = Boolean(openExplanations[qIdx]);
          const respTf = q.type === "tf" ? normalizeTfBoolean(resp, q.options) : null;

          return (
            <section key={q.id || qIdx} className="ks-card" data-testid={`quiz-question-${qIdx}`}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: "8px", marginBottom: "10px", flexWrap: "wrap" }}>
                <div style={{ display: "flex", gap: "8px", alignItems: "center", flexWrap: "wrap" }}>
                  <span className="ks-badge ks-badge-accent">{ui.questionIndex(qIdx + 1)}</span>
                  <span className="ks-badge">{typeLabel[q.type]}</span>
                  {q.knowledgePoint ? <span className="ks-badge">{q.knowledgePoint}</span> : null}
                </div>
                {isGraded ? (
                  <span
                    className={`ks-badge ${isCorrect ? "ks-badge-success" : "ks-badge-danger"}`}
                    data-testid={`quiz-result-${qIdx}`}
                  >
                    {isCorrect ? ui.correctBadge : ui.wrongBadge}
                  </span>
                ) : null}
              </div>

              <div style={{ fontSize: "1.02rem", fontWeight: 500, marginBottom: "12px" }}>
                <MathText text={q.prompt} />
              </div>

              {q.type === "single" || q.type === "tf" ? (
                <div style={{ display: "flex", flexDirection: "column", gap: "8px" }}>
                  {options.map((opt, optIdx) => {
                    const optBool = q.type === "tf" ? interpretTfOptionBool(opt, optIdx) : false;
                    const selected =
                      q.type === "tf"
                        ? respTf !== null && respTf === optBool
                        : resp === optIdx;
                    return (
                      <label
                        key={optIdx}
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: "10px",
                          padding: "9px 12px",
                          borderRadius: "8px",
                          border: `1px solid ${selected ? "var(--ks-accent)" : "var(--ks-border)"}`,
                          background: selected ? "var(--ks-accent-soft)" : "var(--ks-surface-muted)",
                          cursor: isGraded ? "default" : "pointer",
                        }}
                      >
                        <input
                          type="radio"
                          name={`quiz-q-${qIdx}`}
                          checked={selected}
                          disabled={isGraded}
                          onChange={() =>
                            setResponses((prev) => ({
                              ...prev,
                              [qIdx]: q.type === "tf" ? optBool : optIdx,
                            }))
                          }
                        />
                        <span>
                          <MathText text={opt} />
                        </span>
                      </label>
                    );
                  })}
                </div>
              ) : null}

              {q.type === "multi" ? (
                <div style={{ display: "flex", flexDirection: "column", gap: "8px" }}>
                  {options.map((opt, optIdx) => {
                    const selected = Array.isArray(resp) && resp.includes(optIdx);
                    return (
                      <label
                        key={optIdx}
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: "10px",
                          padding: "9px 12px",
                          borderRadius: "8px",
                          border: `1px solid ${selected ? "var(--ks-accent)" : "var(--ks-border)"}`,
                          background: selected ? "var(--ks-accent-soft)" : "var(--ks-surface-muted)",
                          cursor: isGraded ? "default" : "pointer",
                        }}
                      >
                        <input
                          type="checkbox"
                          checked={selected}
                          disabled={isGraded}
                          onChange={() => toggleMultiOption(qIdx, optIdx)}
                        />
                        <span>
                          <MathText text={opt} />
                        </span>
                      </label>
                    );
                  })}
                </div>
              ) : null}

              {q.type === "fill" ? (
                <div>
                  <input
                    type="text"
                    className="ks-input"
                    placeholder={ui.fillPlaceholder}
                    value={typeof resp === "string" ? resp : ""}
                    disabled={isGraded}
                    onChange={(e) => setResponses((prev) => ({ ...prev, [qIdx]: e.target.value }))}
                    data-testid={`quiz-fill-${qIdx}`}
                  />
                </div>
              ) : null}

              <div style={{ display: "flex", gap: "8px", marginTop: "12px", flexWrap: "wrap", alignItems: "center" }}>
                {!isGraded ? (
                  <button
                    type="button"
                    className="ks-btn ks-btn-primary"
                    disabled={!answered}
                    onClick={() => handleGradeOne(qIdx)}
                    data-testid={`quiz-check-${qIdx}`}
                  >
                    {ui.submitOne}
                  </button>
                ) : null}
                {q.explanation ? (
                  <button
                    type="button"
                    className="ks-btn"
                    onClick={() => setOpenExplanations((prev) => ({ ...prev, [qIdx]: !showExp }))}
                    data-testid={`quiz-explain-toggle-${qIdx}`}
                  >
                    {showExp ? ui.hideExplanation : ui.showExplanation}
                  </button>
                ) : null}
                {isGraded && !isCorrect ? (
                  <span className="ks-subtle">
                    {ui.referenceAnswer}
                    <strong style={{ color: "var(--ks-success)" }}>
                      <MathText text={formatExpectedAnswer(q, lang)} />
                    </strong>
                  </span>
                ) : null}
              </div>

              {showExp && q.explanation ? (
                <div
                  data-testid={`quiz-explain-body-${qIdx}`}
                  style={{
                    marginTop: "10px",
                    padding: "10px 12px",
                    borderRadius: "8px",
                    background: "var(--ks-surface-muted)",
                    borderLeft: "3px solid var(--ks-accent)",
                    fontSize: "0.92rem",
                  }}
                >
                  <strong>{ui.explanationLabel}</strong>
                  <MathText text={q.explanation} />
                </div>
              ) : null}
            </section>
          );
        })}
      </div>

      {summary.wrongIndices.length > 0 ? (
        <section className="ks-card" style={{ marginTop: "18px", borderColor: "var(--ks-danger)" }} data-testid="quiz-wrong-summary">
          <h2 style={{ margin: "0 0 10px", fontSize: "1.08rem", color: "var(--ks-danger)" }}>
            {ui.wrongSummaryTitle(summary.wrongIndices.length)}
          </h2>
          <div style={{ display: "flex", flexDirection: "column", gap: "10px" }}>
            {summary.wrongIndices.map((idx) => {
              const q = data.questions[idx];
              return (
                <div
                  key={idx}
                  style={{
                    padding: "10px 12px",
                    borderRadius: "8px",
                    background: "var(--ks-surface-muted)",
                  }}
                >
                  <div style={{ fontWeight: 600, marginBottom: "4px" }}>
                    {ui.questionPrefix(idx + 1)}
                    <MathText text={q.prompt} />
                  </div>
                  <div className="ks-subtle">
                    {ui.yourAnswer}
                    <span style={{ color: "var(--ks-danger)" }}>
                      <MathText text={formatUserResponse(q, responses[idx], lang)} />
                    </span>
                    {" · "}
                    {ui.correctAnswer}
                    <span style={{ color: "var(--ks-success)" }}>
                      <MathText text={formatExpectedAnswer(q, lang)} />
                    </span>
                  </div>
                </div>
              );
            })}
          </div>
        </section>
      ) : null}
    </TemplateShell>
  );
};
