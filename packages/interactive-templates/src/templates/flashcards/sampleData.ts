export interface FlashcardItem {
  id?: string;
  front: string;
  back: string;
  hint?: string;
  category?: string;
  tags?: string[];
}

export interface FlashcardsData {
  title: string;
  subtitle?: string;
  lang?: string;
  cards: FlashcardItem[];
}

export const FLASHCARDS_SAMPLE: FlashcardsData = {
  title: "微积分与概率论核心概念闪卡",
  subtitle: "支持键盘 Space/Enter 翻面、方向键切换与自评掌握度统计",
  cards: [
    {
      id: "fc-1",
      category: "分析数学",
      front: "欧拉公式（Euler's Formula）的复指数形式是什么？",
      hint: "联系自然指数函数与三角函数 $\\cos\\theta$、$\\sin\\theta$",
      back: "$$e^{i\\theta} = \\cos\\theta + i\\sin\\theta$$\n当 $\\theta = \\pi$ 时可得欧拉恒等式 $e^{i\\pi} + 1 = 0$。",
      tags: ["复变函数", "恒等式"],
    },
    {
      id: "fc-2",
      category: "概率统计",
      front: "写出贝叶斯定理（Bayes' Theorem）的标准公式并说明各项含义。",
      hint: "先验概率 $P(A)$ 如何通过似然 $P(B\\mid A)$ 更新为后验概率？",
      back: "$$P(A\\mid B) = \\frac{P(B\\mid A)\\,P(A)}{P(B)}$$\n其中 $P(A\\mid B)$ 为后验概率，$P(B\\mid A)$ 为似然度，$P(A)$ 为先验概率，$P(B)$ 为证据因子。",
      tags: ["贝叶斯推断", "条件概率"],
    },
    {
      id: "fc-3",
      category: "优化理论",
      front: "一阶梯度下降法（Gradient Descent）的参数更新规则是什么？",
      hint: "沿目标函数 $f(\\theta)$ 负梯度方向移动步长 $\\eta$",
      back: "$$\\theta_{t+1} = \\theta_t - \\eta \\nabla f(\\theta_t)$$\n学习率 $\\eta > 0$ 过大易震荡发散，过小则收敛缓慢。",
      tags: ["最优化", "机器学习"],
    },
    {
      id: "fc-4",
      category: "信号与系统",
      front: "连续时间傅里叶变换（CTFT）的正变换定义式是什么？",
      hint: "将时域信号 $x(t)$ 投影到复指数基 $e^{-j\\omega t}$ 上",
      back: "$$X(\\omega) = \\int_{-\\infty}^{\\infty} x(t)\\,e^{-j\\omega t}\\,\\mathrm{d}t$$\n揭示信号的频域幅频与相频分布特征。",
      tags: ["傅里叶变换", "频域分析"],
    },
  ],
};
