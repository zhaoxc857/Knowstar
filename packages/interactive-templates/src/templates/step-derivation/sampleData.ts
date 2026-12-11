export interface DerivationStep {
  id?: string;
  title: string;
  expression: string;
  rule: string;
  explanation: string;
  hint?: string;
}

export interface StepDerivationData {
  title: string;
  subtitle?: string;
  lang?: string;
  problem: string;
  conclusion?: string;
  steps: DerivationStep[];
}

export const STEP_DERIVATION_SAMPLE: StepDerivationData = {
  title: "高斯积分的极坐标求法分步推导",
  subtitle: "逐步揭示推导步骤，高亮当前变换依据并提供思考提示",
  problem: "计算广义积分：$$I = \\int_{-\\infty}^{\\infty} e^{-x^2}\\,\\mathrm{d}x$$",
  conclusion: "由此得证：$$\\int_{-\\infty}^{\\infty} e^{-x^2}\\,\\mathrm{d}x = \\sqrt{\\pi}$$",
  steps: [
    {
      id: "s1",
      title: "构造积分平方并转为二重积分",
      expression: "$$I^2 = \\left(\\int_{-\\infty}^{\\infty} e^{-x^2}\\,\\mathrm{d}x\\right)\\left(\\int_{-\\infty}^{\\infty} e^{-y^2}\\,\\mathrm{d}y\\right) = \\iint_{\\mathbb{R}^2} e^{-(x^2+y^2)}\\,\\mathrm{d}x\\,\\mathrm{d}y$$",
      rule: "Fubini 定理与哑变量替换",
      explanation: "由于 $e^{-x^2}$ 在 $\\mathbb{R}$ 上绝对可积，可将两个一维积分的乘积合并为整个二维平面上的二重积分。",
      hint: "一维原函数无法用初等函数表达，尝试升维到二维平面寻找对称性。",
    },
    {
      id: "s2",
      title: "平面直角坐标转极坐标",
      expression: "$$I^2 = \\int_0^{2\\pi} \\int_0^{\\infty} e^{-r^2}\\, r\\,\\mathrm{d}r\\,\\mathrm{d}\\theta$$",
      rule: "极坐标雅可比行列式 $\\mathrm{d}x\\,\\mathrm{d}y = r\\,\\mathrm{d}r\\,\\mathrm{d}\\theta$",
      explanation: "令 $x = r\\cos\\theta, y = r\\sin\\theta$，则 $x^2+y^2 = r^2$，面积微元多出的因子 $r$ 正好凑出可积分的微分形式。",
      hint: "注意变量替换时不能遗漏雅可比行列式 $r$。",
    },
    {
      id: "s3",
      title: "换元计算径向积分",
      expression: "$$I^2 = 2\\pi \\int_0^{\\infty} e^{-r^2}\\,r\\,\\mathrm{d}r = 2\\pi \\left[-\\frac{1}{2}e^{-r^2}\\right]_0^{\\infty} = \\pi$$",
      rule: "第一类换元积分（令 $u = r^2$）",
      explanation: "角度积分直接给出 $2\\pi$；对径向令 $u = r^2$，则 $\\mathrm{d}u = 2r\\,\\mathrm{d}r$，下界为 $1$，上界趋于 $0$。",
      hint: "利用 $\\frac{\\mathrm{d}}{\\mathrm{d}r}(-\\frac{1}{2}e^{-r^2}) = r e^{-r^2}$。",
    },
    {
      id: "s4",
      title: "开方并由正定性取正根",
      expression: "$$I = \\sqrt{\\pi}$$",
      rule: "被积函数严格正定（$e^{-x^2} > 0$）",
      explanation: "因为被积函数恒大于零，积分值 $I > 0$，故舍去负根。",
      hint: "结合函数符号确定唯一正平方根。",
    },
  ],
};
