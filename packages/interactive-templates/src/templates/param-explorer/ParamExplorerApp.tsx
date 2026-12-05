import React, { useEffect, useMemo, useRef, useState } from "react";
import { Chart, registerables } from "chart.js";
import { readKsData } from "../../shared/ksData";
import { compileExpression, evaluateAst, type ExprNode } from "../../shared/safeExpr";
import { TemplateShell } from "../../shared/TemplateShell";
import { PARAM_EXPLORER_SAMPLE, type ParamExplorerData } from "./sampleData";

Chart.register(...registerables);

const PALETTE = ["#2563eb", "#dc2626", "#16a34a", "#d97706", "#7c3aed"];

function normalizeParamData(raw: ParamExplorerData): ParamExplorerData {
  const params = Array.isArray(raw.params) && raw.params.length > 0 ? raw.params : PARAM_EXPLORER_SAMPLE.params;
  const series = Array.isArray(raw.series) && raw.series.length > 0 ? raw.series : PARAM_EXPLORER_SAMPLE.series;
  const xRange =
    raw.xRange && typeof raw.xRange.min === "number" && typeof raw.xRange.max === "number" && raw.xRange.max > raw.xRange.min
      ? raw.xRange
      : PARAM_EXPLORER_SAMPLE.xRange;
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : PARAM_EXPLORER_SAMPLE.title,
    subtitle: typeof raw.subtitle === "string" ? raw.subtitle : PARAM_EXPLORER_SAMPLE.subtitle,
    xLabel: raw.xLabel ?? "x",
    yLabel: raw.yLabel ?? "y",
    notes: raw.notes,
    xRange,
    params,
    series,
    presets: Array.isArray(raw.presets) ? raw.presets : PARAM_EXPLORER_SAMPLE.presets,
  };
}

function buildDefaults(data: ParamExplorerData): Record<string, number> {
  const out: Record<string, number> = {};
  for (const p of data.params) {
    out[p.name] = p.default;
  }
  return out;
}

export interface ParamExplorerAppProps {
  initialData?: ParamExplorerData;
}

export const ParamExplorerApp: React.FC<ParamExplorerAppProps> = ({ initialData }) => {
  const data = useMemo(
    () =>
      normalizeParamData(
        initialData ??
          readKsData<ParamExplorerData>(
            PARAM_EXPLORER_SAMPLE,
            (r) => Array.isArray(r.params) && Array.isArray(r.series) && r.params.length > 0 && r.series.length > 0,
          ),
      ),
    [initialData],
  );

  const [values, setValues] = useState<Record<string, number>>(() => buildDefaults(data));
  const [activePreset, setActivePreset] = useState<string | null>(null);
  const [canvasSupported, setCanvasSupported] = useState(true);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const chartRef = useRef<Chart | null>(null);

  useEffect(() => {
    setValues(buildDefaults(data));
    setActivePreset(null);
  }, [data]);

  const compiledSeries = useMemo(() => {
    return data.series.map((s, idx) => {
      try {
        return {
          ...s,
          color: s.color || PALETTE[idx % PALETTE.length],
          ast: compileExpression(s.expression) as ExprNode | null,
          error: null as string | null,
        };
      } catch (err) {
        return {
          ...s,
          color: s.color || PALETTE[idx % PALETTE.length],
          ast: null,
          error: err instanceof Error ? err.message : "表达式解析失败",
        };
      }
    });
  }, [data.series]);

  const computed = useMemo(() => {
    const { min, max } = data.xRange;
    const step = data.xRange.step && data.xRange.step > 0 ? data.xRange.step : (max - min) / 80;
    const xs: number[] = [];
    const maxPoints = 240;
    let count = 0;
    for (let x = min; x <= max + step * 0.001 && count < maxPoints; x += step) {
      xs.push(Number(x.toFixed(4)));
      count++;
    }

    const datasets = compiledSeries.map((s) => {
      const ys = xs.map((x) => {
        if (!s.ast) return Number.NaN;
        try {
          const y = evaluateAst(s.ast, { ...values, x, t: x });
          return Number.isFinite(y) ? Number(y.toFixed(5)) : Number.NaN;
        } catch {
          return Number.NaN;
        }
      });
      const validYs = ys.filter((v) => Number.isFinite(v));
      const yMin = validYs.length > 0 ? Math.min(...validYs) : 0;
      const yMax = validYs.length > 0 ? Math.max(...validYs) : 0;
      return {
        label: s.label,
        color: s.color,
        error: s.error,
        ys,
        yMin,
        yMax,
        startY: ys[0],
        endY: ys[ys.length - 1],
      };
    });

    const allFinite = datasets.flatMap((d) => d.ys.filter((v) => Number.isFinite(v)));
    const globalMin = allFinite.length > 0 ? Math.min(...allFinite) : -1;
    const globalMax = allFinite.length > 0 ? Math.max(...allFinite) : 1;

    return { xs, datasets, globalMin, globalMax };
  }, [data.xRange, compiledSeries, values]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;

    const ctx = (() => {
      try {
        return canvas.getContext("2d");
      } catch {
        return null;
      }
    })();

    if (!ctx) {
      setCanvasSupported(false);
      return;
    }
    setCanvasSupported(true);

    if (chartRef.current) {
      chartRef.current.destroy();
      chartRef.current = null;
    }

    try {
      chartRef.current = new Chart(ctx, {
        type: "line",
        data: {
          labels: computed.xs.map((x) => x.toFixed(2)),
          datasets: computed.datasets.map((d) => ({
            label: d.label,
            data: d.ys,
            borderColor: d.color,
            backgroundColor: d.color,
            borderWidth: 2.2,
            pointRadius: 0,
            tension: 0.2,
          })),
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          animation: false,
          interaction: { mode: "index", intersect: false },
          scales: {
            x: { title: { display: Boolean(data.xLabel), text: data.xLabel } },
            y: { title: { display: Boolean(data.yLabel), text: data.yLabel } },
          },
        },
      });
    } catch {
      setCanvasSupported(false);
    }

    return () => {
      if (chartRef.current) {
        chartRef.current.destroy();
        chartRef.current = null;
      }
    };
  }, [computed, data.xLabel, data.yLabel]);

  const svgFallbackPaths = useMemo(() => {
    const W = 640;
    const H = 260;
    const padX = 42;
    const padY = 24;
    const spanX = Math.max(1e-6, (computed.xs[computed.xs.length - 1] ?? 1) - (computed.xs[0] ?? 0));
    const minY = computed.globalMin;
    const maxY = computed.globalMax === computed.globalMin ? computed.globalMin + 1 : computed.globalMax;
    const spanY = maxY - minY;
    const x0 = computed.xs[0] ?? 0;

    return computed.datasets.map((d) => {
      const pts: string[] = [];
      d.ys.forEach((y, i) => {
        if (!Number.isFinite(y)) return;
        const px = padX + ((computed.xs[i] - x0) / spanX) * (W - padX * 2);
        const py = H - padY - ((y - minY) / spanY) * (H - padY * 2);
        pts.push(`${pts.length === 0 ? "M" : "L"}${px.toFixed(1)},${py.toFixed(1)}`);
      });
      return { label: d.label, color: d.color, path: pts.join(" ") };
    });
  }, [computed]);

  return (
    <TemplateShell
      title={data.title}
      subtitle={data.subtitle}
      badge={`参数探索 · ${data.params.length} 参数`}
      actions={
        <button
          type="button"
          className="ks-btn"
          onClick={() => {
            setValues(buildDefaults(data));
            setActivePreset(null);
          }}
          data-testid="pe-reset"
        >
          ↺ 恢复默认参数
        </button>
      }
    >
      {data.presets && data.presets.length > 0 ? (
        <div className="ks-card" style={{ marginBottom: "16px" }}>
          <div style={{ fontWeight: 600, fontSize: "0.88rem", marginBottom: "8px" }}>预设场景</div>
          <div style={{ display: "flex", flexWrap: "wrap", gap: "8px" }}>
            {data.presets.map((preset) => (
              <button
                key={preset.name}
                type="button"
                className={`ks-btn ${activePreset === preset.name ? "ks-btn-active" : ""}`}
                onClick={() => {
                  setValues((prev) => ({ ...prev, ...preset.values }));
                  setActivePreset(preset.name);
                }}
                title={preset.description}
                data-testid={`pe-preset-${preset.name}`}
              >
                {preset.name}
              </button>
            ))}
          </div>
        </div>
      ) : null}

      <div style={{ display: "grid", gridTemplateColumns: "minmax(250px, 1fr) minmax(0, 2fr)", gap: "16px", alignItems: "start" }}>
        <section className="ks-card" style={{ display: "flex", flexDirection: "column", gap: "14px" }}>
          <div style={{ fontWeight: 600, fontSize: "0.95rem" }}>参数控制面板</div>
          {data.params.map((p) => {
            const val = values[p.name] ?? p.default;
            return (
              <div key={p.name}>
                <div style={{ display: "flex", justifyContent: "space-between", fontSize: "0.88rem", marginBottom: "4px" }}>
                  <label htmlFor={`slider-${p.name}`}>{p.label}</label>
                  <strong data-testid={`pe-val-${p.name}`}>
                    {val}
                    {p.unit ? ` ${p.unit}` : ""}
                  </strong>
                </div>
                <input
                  id={`slider-${p.name}`}
                  type="range"
                  min={p.min}
                  max={p.max}
                  step={p.step}
                  value={val}
                  onChange={(e) => {
                    const num = Number(e.target.value);
                    setValues((prev) => ({ ...prev, [p.name]: num }));
                    setActivePreset(null);
                  }}
                  style={{ width: "100%" }}
                  data-testid={`pe-slider-${p.name}`}
                />
                <div style={{ display: "flex", justifyContent: "space-between" }} className="ks-subtle">
                  <span>{p.min}</span>
                  <span>{p.max}</span>
                </div>
              </div>
            );
          })}
          {data.notes ? (
            <div style={{ padding: "10px", borderRadius: "8px", background: "var(--ks-surface-muted)", fontSize: "0.84rem" }}>
              {data.notes}
            </div>
          ) : null}
        </section>

        <section className="ks-card">
          <div style={{ position: "relative", height: canvasSupported ? "300px" : "auto" }}>
            <canvas
              ref={canvasRef}
              style={{ display: canvasSupported ? "block" : "none", width: "100%", height: "100%" }}
              data-testid="pe-canvas"
            />
            {!canvasSupported ? (
              <svg viewBox="0 0 640 260" style={{ width: "100%", height: "auto" }} data-testid="pe-svg-fallback">
                <rect x={42} y={24} width={556} height={212} fill="none" stroke="var(--ks-border)" />
                {svgFallbackPaths.map((s) => (
                  <path key={s.label} d={s.path} fill="none" stroke={s.color} strokeWidth={2.2} />
                ))}
              </svg>
            ) : null}
          </div>

          <div style={{ display: "flex", flexWrap: "wrap", gap: "10px", marginTop: "14px" }} data-testid="pe-metrics">
            {computed.datasets.map((d) => (
              <div
                key={d.label}
                style={{
                  flex: "1 1 200px",
                  padding: "10px 12px",
                  borderRadius: "8px",
                  background: "var(--ks-surface-muted)",
                  borderLeft: `4px solid ${d.color}`,
                }}
              >
                <div style={{ fontWeight: 600, fontSize: "0.88rem" }}>{d.label}</div>
                {d.error ? (
                  <div style={{ color: "var(--ks-danger)", fontSize: "0.82rem" }}>{d.error}</div>
                ) : (
                  <div className="ks-subtle" style={{ marginTop: "4px" }}>
                    起点: {Number.isFinite(d.startY) ? d.startY.toFixed(3) : "NaN"} · 最小: {d.yMin.toFixed(3)} · 最大: {d.yMax.toFixed(3)}
                  </div>
                )}
              </div>
            ))}
          </div>
        </section>
      </div>
    </TemplateShell>
  );
};
