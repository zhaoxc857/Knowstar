export interface ParamDefinition {
  name: string;
  label: string;
  min: number;
  max: number;
  step: number;
  default: number;
  unit?: string;
}

export interface SeriesDefinition {
  id?: string;
  label: string;
  expression: string;
  color?: string;
}

export interface ParamPreset {
  name: string;
  description?: string;
  values: Record<string, number>;
}

export interface ParamExplorerData {
  title: string;
  subtitle?: string;
  lang?: string;
  xLabel?: string;
  yLabel?: string;
  notes?: string;
  xRange: {
    min: number;
    max: number;
    step?: number;
  };
  params: ParamDefinition[];
  series: SeriesDefinition[];
  presets?: ParamPreset[];
}

export const PARAM_EXPLORER_SAMPLE: ParamExplorerData = {
  title: "阻尼简谐振动与包络线参数探索",
  subtitle: "拖动滑块或切换预设场景，实时观察振幅、阻尼比与角频率对响应曲线的影响",
  xLabel: "时间 t (s)",
  yLabel: "位移 y(t)",
  notes: "模型表达式：y(t) = A * exp(-zeta * omega * t) * cos(omega * t)",
  xRange: { min: 0, max: 12, step: 0.15 },
  params: [
    { name: "A", label: "初始振幅 A", min: 0.5, max: 5, step: 0.1, default: 2.0, unit: "m" },
    { name: "zeta", label: "阻尼系数 ζ", min: 0, max: 0.8, step: 0.02, default: 0.14 },
    { name: "omega", label: "角频率 ω", min: 0.5, max: 6, step: 0.1, default: 2.4, unit: "rad/s" },
  ],
  series: [
    {
      id: "disp",
      label: "阻尼响应 y(t)",
      expression: "A * exp(-zeta * omega * t) * cos(omega * t)",
      color: "#2563eb",
    },
    {
      id: "env",
      label: "上包络线 +A·e^(-ζωt)",
      expression: "A * exp(-zeta * omega * t)",
      color: "#dc2626",
    },
  ],
  presets: [
    {
      name: "无阻尼等幅振荡",
      description: "ζ = 0，机械能完全守恒",
      values: { A: 2.0, zeta: 0, omega: 2.4 },
    },
    {
      name: "欠阻尼快速衰减",
      description: "ζ = 0.28，典型控制系统期望响应",
      values: { A: 3.0, zeta: 0.28, omega: 3.2 },
    },
    {
      name: "高阻尼缓慢回落",
      description: "ζ = 0.65，大幅抑制超调与震荡",
      values: { A: 2.5, zeta: 0.65, omega: 1.5 },
    },
  ],
};
