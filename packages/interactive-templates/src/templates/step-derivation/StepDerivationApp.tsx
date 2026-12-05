import React, { useEffect, useMemo, useState } from "react";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { TemplateShell } from "../../shared/TemplateShell";
import { STEP_DERIVATION_SAMPLE, type StepDerivationData } from "./sampleData";

function normalizeDerivationData(raw: StepDerivationData): StepDerivationData {
  const steps = Array.isArray(raw.steps) && raw.steps.length > 0 ? raw.steps : STEP_DERIVATION_SAMPLE.steps;
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : STEP_DERIVATION_SAMPLE.title,
    subtitle: typeof raw.subtitle === "string" ? raw.subtitle : STEP_DERIVATION_SAMPLE.subtitle,
    problem: typeof raw.problem === "string" && raw.problem.trim() ? raw.problem : STEP_DERIVATION_SAMPLE.problem,
    conclusion: typeof raw.conclusion === "string" ? raw.conclusion : STEP_DERIVATION_SAMPLE.conclusion,
    steps,
  };
}

export interface StepDerivationAppProps {
  initialData?: StepDerivationData;
}

export const StepDerivationApp: React.FC<StepDerivationAppProps> = ({ initialData }) => {
  const data = useMemo(
    () =>
      normalizeDerivationData(
        initialData ??
          readKsData<StepDerivationData>(
            STEP_DERIVATION_SAMPLE,
            (r) => Array.isArray(r.steps) && r.steps.length > 0,
          ),
      ),
    [initialData],
  );

  const [revealedCount, setRevealedCount] = useState(1);
  const [hintsOpen, setHintsOpen] = useState<Record<number, boolean>>({});

  useEffect(() => {
    setRevealedCount(1);
    setHintsOpen({});
  }, [data]);

  const total = data.steps.length;
  const activeIdx = Math.min(revealedCount - 1, total - 1);
  const activeStep = data.steps[activeIdx];
  const allRevealed = revealedCount >= total;

  return (
    <TemplateShell
      title={data.title}
      subtitle={data.subtitle}
      badge={`分步推导 · ${revealedCount} / ${total} 步`}
      actions={
        <>
          <button
            type="button"
            className="ks-btn"
            onClick={() => setRevealedCount(1)}
            data-testid="sd-reset"
          >
            ↺ 重置
          </button>
          <button
            type="button"
            className="ks-btn ks-btn-primary"
            onClick={() => setRevealedCount(total)}
            disabled={allRevealed}
            data-testid="sd-reveal-all"
          >
            全部展开
          </button>
        </>
      }
    >
      <section className="ks-card" style={{ marginBottom: "16px", borderLeft: "4px solid var(--ks-accent)" }}>
        <div className="ks-badge ks-badge-accent" style={{ marginBottom: "8px" }}>
          已知条件 / 命题
        </div>
        <div style={{ fontSize: "1.03rem" }}>
          <MathText text={data.problem} />
        </div>
      </section>

      {activeStep ? (
        <section
          className="ks-card"
          style={{
            marginBottom: "16px",
            background: "var(--ks-accent-soft)",
            borderColor: "var(--ks-accent)",
            display: "flex",
            flexWrap: "wrap",
            justifyContent: "space-between",
            alignItems: "center",
            gap: "10px",
          }}
          data-testid="sd-active-rule"
        >
          <div>
            <div className="ks-subtle" style={{ color: "var(--ks-accent-text)", fontWeight: 600 }}>
              当前高亮变换依据（第 {activeIdx + 1} 步）
            </div>
            <div style={{ fontWeight: 700, fontSize: "1rem", marginTop: "2px" }}>
              <MathText text={activeStep.rule} />
            </div>
          </div>
          <div style={{ display: "flex", gap: "8px" }}>
            <button
              type="button"
              className="ks-btn"
              disabled={revealedCount <= 1}
              onClick={() => setRevealedCount((c) => Math.max(1, c - 1))}
              data-testid="sd-prev"
            >
              ← 上一步
            </button>
            <button
              type="button"
              className="ks-btn ks-btn-primary"
              disabled={allRevealed}
              onClick={() => setRevealedCount((c) => Math.min(total, c + 1))}
              data-testid="sd-next"
            >
              下一步 →
            </button>
          </div>
        </section>
      ) : null}

      <div style={{ display: "flex", flexDirection: "column", gap: "12px" }}>
        {data.steps.slice(0, revealedCount).map((step, idx) => {
          const isActive = idx === activeIdx;
          const isHintOpen = Boolean(hintsOpen[idx]);
          return (
            <article
              key={step.id || idx}
              className="ks-card"
              style={{
                borderColor: isActive ? "var(--ks-accent)" : "var(--ks-border)",
                boxShadow: isActive ? "0 0 0 2px var(--ks-accent-soft)" : undefined,
              }}
              data-testid={`sd-step-${idx}`}
            >
              <div style={{ display: "flex", justifyContent: "space-between", alignItems: "center", gap: "8px", flexWrap: "wrap", marginBottom: "8px" }}>
                <div style={{ display: "flex", gap: "8px", alignItems: "center", flexWrap: "wrap" }}>
                  <span className={`ks-badge ${isActive ? "ks-badge-accent" : ""}`}>步骤 {idx + 1}</span>
                  <strong>{step.title}</strong>
                </div>
                <span className="ks-badge ks-badge-success">
                  依据：<MathText text={step.rule} />
                </span>
              </div>

              <div
                style={{
                  padding: "12px",
                  borderRadius: "8px",
                  background: "var(--ks-surface-muted)",
                  marginBottom: "10px",
                }}
              >
                <MathText text={step.expression} />
              </div>

              <p style={{ margin: "0 0 8px", fontSize: "0.94rem" }}>
                <MathText text={step.explanation} />
              </p>

              {step.hint ? (
                <div>
                  <button
                    type="button"
                    className="ks-btn"
                    onClick={() => setHintsOpen((prev) => ({ ...prev, [idx]: !isHintOpen }))}
                    data-testid={`sd-hint-toggle-${idx}`}
                  >
                    {isHintOpen ? "隐藏思路提示" : "💡 思路提示"}
                  </button>
                  {isHintOpen ? (
                    <div
                      data-testid={`sd-hint-body-${idx}`}
                      style={{
                        marginTop: "8px",
                        padding: "9px 12px",
                        borderRadius: "8px",
                        background: "var(--ks-warning-soft)",
                        fontSize: "0.9rem",
                      }}
                    >
                      <MathText text={step.hint} />
                    </div>
                  ) : null}
                </div>
              ) : null}
            </article>
          );
        })}
      </div>

      {allRevealed && data.conclusion ? (
        <section
          className="ks-card"
          style={{ marginTop: "16px", borderColor: "var(--ks-success)", background: "var(--ks-success-soft)" }}
          data-testid="sd-conclusion"
        >
          <div className="ks-badge ks-badge-success" style={{ marginBottom: "6px" }}>
            推导结论
          </div>
          <div style={{ fontSize: "1.03rem" }}>
            <MathText text={data.conclusion} />
          </div>
        </section>
      ) : null}
    </TemplateShell>
  );
};
