import React, { useEffect, useMemo, useState } from "react";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { TemplateShell } from "../../shared/TemplateShell";
import { QUIZ_SAMPLE, type QuizData, type QuizQuestion } from "./sampleData";

function normalizeQuizData(raw: QuizData): QuizData {
  const questions =
    Array.isArray(raw.questions) && raw.questions.length > 0 ? raw.questions : QUIZ_SAMPLE.questions;
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : QUIZ_SAMPLE.title,
    subtitle: typeof raw.subtitle === "string" ? raw.subtitle : QUIZ_SAMPLE.subtitle,
    questions,
  };
}

function getEffectiveOptions(q: QuizQuestion): string[] {
  if (q.type === "tf") {
    return Array.isArray(q.options) && q.options.length === 2 ? q.options : ["正确 (True)", "错误 (False)"];
  }
  return Array.isArray(q.options) ? q.options : [];
}

function resolveSingleTargetIndex(q: QuizQuestion, options: string[]): number {
  if (typeof q.answer === "number") return q.answer;
  if (typeof q.answer === "string") {
    const trimmed = q.answer.trim();
    const asInt = Number(trimmed);
    if (Number.isInteger(asInt) && asInt >= 0 && asInt < options.length) {
      return asInt;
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
  const rawList = Array.isArray(q.answer) ? q.answer : [q.answer];
  const indices = new Set<number>();
  for (const item of rawList) {
    if (typeof item === "number" && item >= 0 && item < options.length) {
      indices.add(item);
    } else if (typeof item === "string") {
      const trimmed = item.trim();
      if (/^[A-Za-z]$/.test(trimmed)) {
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

function resolveTfAnswer(q: QuizQuestion): boolean {
  if (typeof q.answer === "boolean") return q.answer;
  if (typeof q.answer === "number") return q.answer === 0;
  if (typeof q.answer === "string") {
    const s = q.answer.trim().toLowerCase();
    return s === "true" || s === "t" || s === "1" || s === "正确" || s === "对";
  }
  return false;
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
  if (q.type === "tf") return typeof resp === "boolean";
  if (q.type === "fill") return typeof resp === "string" && resp.trim().length > 0;
  return false;
}

function gradeQuestion(q: QuizQuestion, resp: UserResponse | undefined): boolean {
  if (!isQuestionAnswered(q, resp)) return false;
  const options = getEffectiveOptions(q);
  if (q.type === "single") {
    return resp === resolveSingleTargetIndex(q, options);
  }
  if (q.type === "multi") {
    const expected = resolveMultiTargetIndices(q, options);
    const actual = Array.isArray(resp) ? [...resp].sort((a, b) => a - b) : [];
    return expected.length === actual.length && expected.every((v, i) => v === actual[i]);
  }
  if (q.type === "tf") {
    return resp === resolveTfAnswer(q);
  }
  if (q.type === "fill") {
    const actual = String(resp).trim().toLowerCase();
    return resolveFillAnswers(q).some((ans) => ans.toLowerCase() === actual);
  }
  return false;
}

function formatExpectedAnswer(q: QuizQuestion): string {
  const options = getEffectiveOptions(q);
  if (q.type === "single") {
    const idx = resolveSingleTargetIndex(q, options);
    return idx >= 0 ? options[idx] : String(q.answer);
  }
  if (q.type === "multi") {
    const idxs = resolveMultiTargetIndices(q, options);
    return idxs.map((i) => options[i]).join(" / ");
  }
  if (q.type === "tf") {
    return resolveTfAnswer(q) ? options[0] : options[1];
  }
  return resolveFillAnswers(q).join(" / ");
}

function formatUserResponse(q: QuizQuestion, resp: UserResponse | undefined): string {
  if (!isQuestionAnswered(q, resp)) return "未作答";
  const options = getEffectiveOptions(q);
  if (q.type === "single" && typeof resp === "number") return options[resp] ?? String(resp);
  if (q.type === "multi" && Array.isArray(resp)) return resp.map((i) => options[i] ?? String(i)).join(" / ");
  if (q.type === "tf" && typeof resp === "boolean") return resp ? options[0] : options[1];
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
        if (gradeQuestion(q, responses[idx])) {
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
  }, [data.questions, graded, responses]);

  const handleGradeOne = (idx: number) => {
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

  const typeLabel: Record<QuizQuestion["type"], string> = {
    single: "单选题",
    multi: "多选题",
    tf: "判断题",
    fill: "填空题",
  };

  return (
    <TemplateShell
      title={data.title}
      subtitle={data.subtitle}
      badge={`测验 · ${summary.total} 题`}
      actions={
        <>
          <button type="button" className="ks-btn ks-btn-primary" onClick={handleGradeAll} data-testid="quiz-grade-all">
            ✓ 全部判分
          </button>
          <button type="button" className="ks-btn" onClick={handleReset} data-testid="quiz-reset">
            ↺ 重新作答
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
            已判分 {summary.gradedCount} / {summary.total} · 正确 {summary.correctCount}
          </span>
          {summary.gradedCount > 0 ? (
            <span className={`ks-badge ${summary.wrongIndices.length === 0 ? "ks-badge-success" : "ks-badge-danger"}`}>
              错题 {summary.wrongIndices.length} 道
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
            {wrongOnly ? "显示全部题目" : `只看错题 (${summary.wrongIndices.length})`}
          </button>
        ) : null}
      </div>

      <div style={{ display: "flex", flexDirection: "column", gap: "14px" }}>
        {displayedIndices.map((qIdx) => {
          const q = data.questions[qIdx];
          const resp = responses[qIdx];
          const isGraded = Boolean(graded[qIdx]);
          const isCorrect = isGraded ? gradeQuestion(q, resp) : false;
          const options = getEffectiveOptions(q);
          const showExp = Boolean(openExplanations[qIdx]);

          return (
            <section key={q.id || qIdx} className="ks-card" data-testid={`quiz-question-${qIdx}`}>
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: "8px", marginBottom: "10px", flexWrap: "wrap" }}>
                <div style={{ display: "flex", gap: "8px", alignItems: "center", flexWrap: "wrap" }}>
                  <span className="ks-badge ks-badge-accent">第 {qIdx + 1} 题</span>
                  <span className="ks-badge">{typeLabel[q.type]}</span>
                  {q.knowledgePoint ? <span className="ks-badge">{q.knowledgePoint}</span> : null}
                </div>
                {isGraded ? (
                  <span
                    className={`ks-badge ${isCorrect ? "ks-badge-success" : "ks-badge-danger"}`}
                    data-testid={`quiz-result-${qIdx}`}
                  >
                    {isCorrect ? "✓ 回答正确" : "✕ 回答有误"}
                  </span>
                ) : null}
              </div>

              <div style={{ fontSize: "1.02rem", fontWeight: 500, marginBottom: "12px" }}>
                <MathText text={q.prompt} />
              </div>

              {q.type === "single" || q.type === "tf" ? (
                <div style={{ display: "flex", flexDirection: "column", gap: "8px" }}>
                  {options.map((opt, optIdx) => {
                    const selected =
                      q.type === "tf"
                        ? (resp === true && optIdx === 0) || (resp === false && optIdx === 1)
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
                          cursor: "pointer",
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
                              [qIdx]: q.type === "tf" ? optIdx === 0 : optIdx,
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
                          cursor: "pointer",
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
                    placeholder="请输入答案..."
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
                    onClick={() => handleGradeOne(qIdx)}
                    data-testid={`quiz-check-${qIdx}`}
                  >
                    提交本题
                  </button>
                ) : null}
                {q.explanation ? (
                  <button
                    type="button"
                    className="ks-btn"
                    onClick={() => setOpenExplanations((prev) => ({ ...prev, [qIdx]: !showExp }))}
                    data-testid={`quiz-explain-toggle-${qIdx}`}
                  >
                    {showExp ? "收起解析" : "查看解析"}
                  </button>
                ) : null}
                {isGraded && !isCorrect ? (
                  <span className="ks-subtle">
                    参考答案：<strong style={{ color: "var(--ks-success)" }}><MathText text={formatExpectedAnswer(q)} /></strong>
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
                  <strong>解析：</strong>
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
            错题汇总（{summary.wrongIndices.length} 道）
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
                    第 {idx + 1} 题：<MathText text={q.prompt} />
                  </div>
                  <div className="ks-subtle">
                    你的回答：<span style={{ color: "var(--ks-danger)" }}><MathText text={formatUserResponse(q, responses[idx])} /></span>
                    {" · "}
                    正确答案：<span style={{ color: "var(--ks-success)" }}><MathText text={formatExpectedAnswer(q)} /></span>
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
