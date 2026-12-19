import React, { useEffect, useMemo, useRef, useState } from "react";
import {
  CategoryScale,
  Chart,
  Legend,
  LinearScale,
  LineController,
  LineElement,
  PointElement,
  Tooltip,
} from "chart.js";
import { getTemplateUi, resolveTemplateLang } from "../../shared/i18n";
import { readKsData } from "../../shared/ksData";
import { MathText } from "../../shared/MathText";
import { compileExpression, evaluateAst, type ExprNode } from "../../shared/safeExpr";
import { TemplateShell } from "../../shared/TemplateShell";
import { useKnowStarTheme } from "../../shared/theme";
import { PARAM_EXPLORER_SAMPLE, type ParamExplorerData } from "./sampleData";

Chart.register(
  LineController,
  LineElement,
  PointElement,
  CategoryScale,
  LinearScale,
  Legend,
  Tooltip,
);

const PALETTE = ["#2563eb", "#dc2626", "#16a34a", "#d97706", "#7c3aed"];
const MAX_SAMPLE_POINTS = 240;

function normalizeParamData(raw: ParamExplorerData): ParamExplorerData {
  if (
    !raw ||
    !Array.isArray(raw.params) ||
    raw.params.length === 0 ||
    !Array.isArray(raw.series) ||
    raw.series.length === 0
  ) {
    return PARAM_EXPLORER_SAMPLE;
  }
  const xRange =
    raw.xRange &&
    typeof raw.xRange.min === "number" &&
    typeof raw.xRange.max === "number" &&
    Number.isFinite(raw.xRange.min) &&
    Number.isFinite(raw.xRange.max) &&
    raw.xRange.max > raw.xRange.min
      ? {
          min: raw.xRange.min,
          max: raw.xRange.max,
          step:
            typeof raw.xRange.step === "number" &&
            Number.isFinite(raw.xRange.step) &&
            raw.xRange.step > 0
              ? raw.xRange.step
              : undefined,
        }
      : { min: 0, max: 10 };
  return {
    title: typeof raw.title === "string" && raw.title.trim() ? raw.title : "",
    subtitle: typeof raw.subtitle === "string" && raw.subtitle.trim() ? raw.subtitle : undefined,
    lang: typeof raw.lang === "string" && raw.lang.trim() ? raw.lang : undefined,
    xLabel: typeof raw.xLabel === "string" && raw.xLabel.trim() ? raw.xLabel : "x",
    yLabel: typeof raw.yLabel === "string" && raw.yLabel.trim() ? raw.yLabel : "y",
    notes: typeof raw.notes === "string" && raw.notes.trim() ? raw.notes : undefined,
    xRange,
    params: raw.params,
    series: raw.series,
    presets: Array.isArray(raw.presets) ? raw.presets : [],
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

  const lang = useMemo(
    () =>
      resolveTemplateLang(data, [
        data.title,
        data.subtitle,
        data.notes,
        ...data.params.map((p) => p.label),
        ...data.series.map((s) => s.label),
        ...(data.presets ?? []).map((pr) => pr.name),
      ]),
    [data],
  );
  const ui = getTemplateUi(lang).paramExplorer;
  const displayTitle = data.title || ui.defaultTitle;
  const [theme] = useKnowStarTheme();

  const [values, setValues] = useState<Record<string, number>>(() => buildDefaults(data));
  const [activePreset, setActivePreset] = useState<string | null>(null);
  const [canvasSupported, setCanvasSupported] = useState(true);
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const chartRef = useRef<Chart<"line", Array<number | null>, string> | null>(null);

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
          error: err instanceof Error ? err.message : ui.parseError,
        };
      }
    });
  }, [data.series, ui.parseError]);

  const xs = useMemo(() => {
    const { min, max } = data.xRange;
    const span = max - min;
    if (!(span > 0)) return [min];
    const requestedStep =
      typeof data.xRange.step === "number" && Number.isFinite(data.xRange.step) && data.xRange.step > 0
        ? data.xRange.step
        : span / 80;
    const minAllowedStep = span / (MAX_SAMPLE_POINTS - 1);
    const effectiveStep = Math.max(requestedStep, minAllowedStep);
    const points: number[] = [];
    for (let i = 0; i < MAX_SAMPLE_POINTS; i++) {
      const x = min + i * effectiveStep;
      if (x >= max - effectiveStep * 1e-6) {
        points.push(Number(max.toFixed(6)));
        break;
      }
      points.push(Number(x.toFixed(6)));
    }
    const endVal = Number(max.toFixed(6));
    if (points.length === 0 || points[points.length - 1] < endVal) {
      if (points.length >= MAX_SAMPLE_POINTS) {
        points[points.length - 1] = endVal;
      } else {
        points.push(endVal);
      }
    }
    return points;
  }, [data.xRange]);

  const computed = useMemo(() => {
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
  }, [xs, compiledSeries, values]);

  // Effect 1: Initialize Chart.js instance once per canvas mount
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

    try {
      chartRef.current = new Chart<"line", Array<number | null>, string>(ctx, {
        type: "line",
        data: {
          labels: [],
          datasets: [],
        },
        options: {
          responsive: true,
          maintainAspectRatio: false,
          animation: false,
          interaction: { mode: "index", intersect: false },
          plugins: {
            legend: {
              labels: {},
            },
          },
          scales: {
            x: {
              title: { display: false, text: "" },
              ticks: {},
              grid: {},
            },
            y: {
              title: { display: false, text: "" },
              ticks: {},
              grid: {},
            },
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
  }, []);

  // Effect 2: Update datasets in-place and sync light/dark theme colors without recreating Chart
  useEffect(() => {
    const chart = chartRef.current;
    if (!chart) return;

    const palette =
      theme === "dark"
        ? {
            tick: "#cbd5e1",
            title: "#f1f5f9",
            grid: "rgba(148, 163, 184, 0.2)",
            legend: "#e2e8f0",
          }
        : {
            tick: "#475569",
            title: "#0f172a",
            grid: "rgba(148, 163, 184, 0.28)",
            legend: "#1e293b",
          };

    chart.data.labels = xs.map((x) => x.toFixed(2));
    if (chart.data.datasets.length === computed.datasets.length) {
      computed.datasets.forEach((d, idx) => {
        const ds = chart.data.datasets[idx];
        ds.label = d.label;
        ds.data = d.ys.map((v) => (Number.isFinite(v) ? v : null));
        ds.borderColor = d.color;
        ds.backgroundColor = d.color;
        ds.borderWidth = 2.2;
        ds.pointRadius = 0;
        ds.tension = 0.2;
        ds.spanGaps = false;
      });
    } else {
      chart.data.datasets = computed.datasets.map((d) => ({
        label: d.label,
        data: d.ys.map((v) => (Number.isFinite(v) ? v : null)),
        borderColor: d.color,
        backgroundColor: d.color,
        borderWidth: 2.2,
        pointRadius: 0,
        tension: 0.2,
        spanGaps: false,
      }));
    }

    if (chart.options.plugins?.legend?.labels) {
      chart.options.plugins.legend.labels.color = palette.legend;
    }
    const xScale = chart.options.scales?.x;
    if (xScale) {
      if (xScale.title) {
        xScale.title.display = Boolean(data.xLabel);
        xScale.title.text = data.xLabel ?? "";
        xScale.title.color = palette.title;
      }
      if (xScale.ticks) {
        xScale.ticks.color = palette.tick;
      }
      if (xScale.grid) {
        xScale.grid.color = palette.grid;
      }
    }
    const yScale = chart.options.scales?.y;
    if (yScale) {
      if (yScale.title) {
        yScale.title.display = Boolean(data.yLabel);
        yScale.title.text = data.yLabel ?? "";
        yScale.title.color = palette.title;
      }
      if (yScale.ticks) {
        yScale.ticks.color = palette.tick;
      }
      if (yScale.grid) {
        yScale.grid.color = palette.grid;
      }
    }

    chart.update("none");
  }, [xs, computed.datasets, data.xLabel, data.yLabel, theme, canvasSupported]);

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
      let penDown = false;
      d.ys.forEach((y, i) => {
        if (!Number.isFinite(y)) {
          penDown = false;
          return;
        }
        const px = padX + ((computed.xs[i] - x0) / spanX) * (W - padX * 2);
        const py = H - padY - ((y - minY) / spanY) * (H - padY * 2);
        pts.push(`${penDown ? "L" : "M"}${px.toFixed(1)},${py.toFixed(1)}`);
        penDown = true;
      });
      return { label: d.label, color: d.color, path: pts.join(" ") };
    });
  }, [computed]);

  return (
    <TemplateShell
      title={displayTitle}
      subtitle={data.subtitle}
      badge={ui.badge(data.params.length)}
      lang={lang}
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
          {ui.resetDefaults}
        </button>
      }
    >
      {data.presets && data.presets.length > 0 ? (
        <div className="ks-card" style={{ marginBottom: "16px" }}>
          <div style={{ fontWeight: 600, fontSize: "0.88rem", marginBottom: "8px" }}>{ui.presetsHeading}</div>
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
          <div style={{ fontWeight: 600, fontSize: "0.95rem" }}>{ui.controlsHeading}</div>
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
              <MathText text={data.notes} />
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
                    {ui.metricsSummary(
                      Number.isFinite(d.startY) ? d.startY.toFixed(3) : "NaN",
                      d.yMin.toFixed(3),
                      d.yMax.toFixed(3),
                    )}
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
