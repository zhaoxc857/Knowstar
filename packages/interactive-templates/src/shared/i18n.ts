export type TemplateLang = "zh-CN" | "en-US";

const CJK_RE = /[\u3400-\u9fff\uf900-\ufaff]/;
const ENGLISH_WORD_RE = /[A-Za-z]{3,}/;

export function normalizeLangTag(tag: unknown): TemplateLang | null {
  if (typeof tag !== "string") return null;
  const trimmed = tag.trim().toLowerCase();
  if (!trimmed) return null;
  if (trimmed.startsWith("en")) return "en-US";
  if (trimmed.startsWith("zh")) return "zh-CN";
  return null;
}

export function resolveTemplateLang(
  raw?: { lang?: unknown } | null,
  sampleTexts: Array<string | undefined> = [],
): TemplateLang {
  const explicitDataLang = normalizeLangTag(raw?.lang);
  if (explicitDataLang) {
    return explicitDataLang;
  }

  if (typeof document !== "undefined") {
    const htmlLang = normalizeLangTag(document.documentElement?.lang);
    if (htmlLang === "en-US") {
      return "en-US";
    }
  }

  const joined = sampleTexts
    .filter((t): t is string => typeof t === "string" && t.trim().length > 0)
    .join(" ");
  if (joined) {
    if (CJK_RE.test(joined)) {
      return "zh-CN";
    }
    const withoutLatexCommands = joined.replace(/\\[A-Za-z]+/g, " ");
    if (ENGLISH_WORD_RE.test(withoutLatexCommands)) {
      return "en-US";
    }
  }

  if (typeof document !== "undefined") {
    const htmlLang = normalizeLangTag(document.documentElement?.lang);
    if (htmlLang) {
      return htmlLang;
    }
  }

  return "zh-CN";
}

export interface TemplateUiDictionary {
  shell: {
    switchToLight: string;
    switchToDark: string;
    lightBtn: string;
    darkBtn: string;
  };
  flashcards: {
    defaultTitle: string;
    badge: (total: number) => string;
    shuffle: string;
    reset: string;
    all: (total: number) => string;
    masteredStat: (n: number) => string;
    goodStat: (n: number) => string;
    againStat: (n: number) => string;
    unratedStat: (n: number) => string;
    masteryProgress: string;
    masteredLabel: string;
    goodLabel: string;
    againLabel: string;
    backBadge: string;
    frontBadge: string;
    backAria: string;
    frontAria: string;
    hideHint: string;
    showHint: string;
    prev: string;
    flipToFront: string;
    flipToBack: string;
    next: string;
    rateAgain: string;
    rateGood: string;
    rateMastered: string;
    emptyFilter: string;
    showAllCards: string;
    shortcuts: string;
  };
  quiz: {
    defaultTitle: string;
    badge: (total: number) => string;
    gradeAll: string;
    reset: string;
    scoreSummary: (graded: number, total: number, correct: number) => string;
    wrongCount: (wrong: number) => string;
    showAllQuestions: string;
    wrongOnlyBtn: (wrong: number) => string;
    questionIndex: (n: number) => string;
    types: {
      single: string;
      multi: string;
      tf: string;
      fill: string;
    };
    defaultTfOptions: [string, string];
    correctBadge: string;
    wrongBadge: string;
    fillPlaceholder: string;
    submitOne: string;
    hideExplanation: string;
    showExplanation: string;
    referenceAnswer: string;
    explanationLabel: string;
    wrongSummaryTitle: (wrong: number) => string;
    questionPrefix: (n: number) => string;
    yourAnswer: string;
    correctAnswer: string;
    unanswered: string;
  };
  conceptMap: {
    defaultTitle: string;
    badge: (nodes: number) => string;
    resetLayout: string;
    searchPlaceholder: string;
    examplesHeading: string;
    connectionsHeading: string;
    edgeBadge: string;
    emptySelection: string;
  };
  timeline: {
    defaultTitle: string;
    badge: (events: number) => string;
    verticalLayout: string;
    horizontalLayout: string;
    allStages: (total: number) => string;
    expandAll: string;
    collapseAll: string;
    searchPlaceholder: string;
    collapseDetails: string;
    expandDetails: string;
    impactLabel: string;
    emptyFilter: string;
  };
  stepDerivation: {
    defaultTitle: string;
    badge: (revealed: number, total: number) => string;
    reset: string;
    revealAll: string;
    problemBadge: string;
    activeRuleHeader: (stepNum: number) => string;
    prevStep: string;
    nextStep: string;
    stepBadge: (stepNum: number) => string;
    rulePrefix: string;
    hideHint: string;
    showHint: string;
    conclusionBadge: string;
  };
  paramExplorer: {
    defaultTitle: string;
    badge: (params: number) => string;
    resetDefaults: string;
    presetsHeading: string;
    controlsHeading: string;
    parseError: string;
    metricsSummary: (start: string, min: string, max: string) => string;
  };
  comparisonTable: {
    defaultTitle: string;
    badge: (items: number, dims: number) => string;
    highlightDiff: string;
    showAllDims: string;
    diffOnly: string;
    searchPlaceholder: string;
    allCategories: string;
    visibleColumns: string;
    dimensionHeader: string;
    diffBadge: string;
    sameBadge: string;
    emptyFilter: string;
  };
  mindmap: {
    defaultTitle: string;
    badge: (visible: number) => string;
    expandAll: string;
    collapseL2: string;
    resetView: string;
    searchPlaceholder: string;
    zoomLabel: (pct: number) => string;
    selectedNodeBadge: string;
    branchCount: (count: number) => string;
    expandChildren: string;
    collapseChildren: string;
  };
}

const ZH_CN_UI: TemplateUiDictionary = {
  shell: {
    switchToLight: "切换浅色主题",
    switchToDark: "切换深色主题",
    lightBtn: "☀️ 浅色",
    darkBtn: "🌙 深色",
  },
  flashcards: {
    defaultTitle: "交互式闪卡",
    badge: (total) => `闪卡 · ${total} 张`,
    shuffle: "🔀 随机乱序",
    reset: "↺ 重置进度",
    all: (total) => `全部 (${total})`,
    masteredStat: (n) => `已掌握: ${n}`,
    goodStat: (n) => `一般: ${n}`,
    againStat: (n) => `需复习: ${n}`,
    unratedStat: (n) => `未评: ${n}`,
    masteryProgress: "掌握进度",
    masteredLabel: "已掌握",
    goodLabel: "一般",
    againLabel: "需复习",
    backBadge: "背面 · 答案",
    frontBadge: "正面 · 问题",
    backAria: "闪卡背面，点击翻回正面",
    frontAria: "闪卡正面，点击查看答案",
    hideHint: "隐藏提示",
    showHint: "💡 查看提示",
    prev: "← 上一张",
    flipToFront: "翻回正面 (Space)",
    flipToBack: "翻面看答案 (Space)",
    next: "下一张 →",
    rateAgain: "1 · 需复习",
    rateGood: "2 · 一般",
    rateMastered: "3 · 已掌握",
    emptyFilter: "当前筛选条件下暂无闪卡",
    showAllCards: "查看全部闪卡",
    shortcuts: "快捷键：Space / Enter 翻面 · ← / → 切换卡片 · 1 / 2 / 3 自评并跳转下一张",
  },
  quiz: {
    defaultTitle: "交互式测验",
    badge: (total) => `测验 · ${total} 题`,
    gradeAll: "✓ 全部判分",
    reset: "↺ 重新作答",
    scoreSummary: (graded, total, correct) => `已判分 ${graded} / ${total} · 正确 ${correct}`,
    wrongCount: (wrong) => `错题 ${wrong} 道`,
    showAllQuestions: "显示全部题目",
    wrongOnlyBtn: (wrong) => `只看错题 (${wrong})`,
    questionIndex: (n) => `第 ${n} 题`,
    types: {
      single: "单选题",
      multi: "多选题",
      tf: "判断题",
      fill: "填空题",
    },
    defaultTfOptions: ["正确 (True)", "错误 (False)"],
    correctBadge: "✓ 回答正确",
    wrongBadge: "✕ 回答有误",
    fillPlaceholder: "请输入答案...",
    submitOne: "提交本题",
    hideExplanation: "收起解析",
    showExplanation: "查看解析",
    referenceAnswer: "参考答案：",
    explanationLabel: "解析：",
    wrongSummaryTitle: (wrong) => `错题汇总（${wrong} 道）`,
    questionPrefix: (n) => `第 ${n} 题：`,
    yourAnswer: "你的回答：",
    correctAnswer: "正确答案：",
    unanswered: "未作答",
  },
  conceptMap: {
    defaultTitle: "概念关系图",
    badge: (nodes) => `概念图谱 · ${nodes} 节点`,
    resetLayout: "↺ 重置布局",
    searchPlaceholder: "搜索概念节点...",
    examplesHeading: "典型例证",
    connectionsHeading: "关联关系",
    edgeBadge: "关系连线",
    emptySelection: "点击任意概念节点或关系连线查看详细说明与例证。",
  },
  timeline: {
    defaultTitle: "交互式时间轴",
    badge: (events) => `时间线 · ${events} 事件`,
    verticalLayout: "↕ 纵向布局",
    horizontalLayout: "↔ 横向布局",
    allStages: (total) => `全部阶段 (${total})`,
    expandAll: "全部展开",
    collapseAll: "全部收起",
    searchPlaceholder: "搜索时间节点、标题或关键词...",
    collapseDetails: "收起详情",
    expandDetails: "展开详情",
    impactLabel: "历史意义：",
    emptyFilter: "没有匹配的事件，请尝试调整筛选阶段或搜索关键词。",
  },
  stepDerivation: {
    defaultTitle: "分步推导",
    badge: (revealed, total) => `分步推导 · ${revealed} / ${total} 步`,
    reset: "↺ 重置",
    revealAll: "全部展开",
    problemBadge: "已知条件 / 命题",
    activeRuleHeader: (stepNum) => `当前高亮变换依据（第 ${stepNum} 步）`,
    prevStep: "← 上一步",
    nextStep: "下一步 →",
    stepBadge: (stepNum) => `步骤 ${stepNum}`,
    rulePrefix: "依据：",
    hideHint: "隐藏思路提示",
    showHint: "💡 思路提示",
    conclusionBadge: "推导结论",
  },
  paramExplorer: {
    defaultTitle: "参数探索器",
    badge: (params) => `参数探索 · ${params} 参数`,
    resetDefaults: "↺ 恢复默认参数",
    presetsHeading: "预设场景",
    controlsHeading: "参数控制面板",
    parseError: "表达式解析失败",
    metricsSummary: (start, min, max) => `起点: ${start} · 最小: ${min} · 最大: ${max}`,
  },
  comparisonTable: {
    defaultTitle: "对比矩阵表",
    badge: (items, dims) => `对比矩阵 · ${items} 对象 × ${dims} 维度`,
    highlightDiff: "✨ 差异高亮",
    showAllDims: "显示全部维度",
    diffOnly: "仅看存在差异",
    searchPlaceholder: "搜索维度名称、类别或对比内容...",
    allCategories: "全部类别",
    visibleColumns: "显示列：",
    dimensionHeader: "对比维度",
    diffBadge: "差异",
    sameBadge: "一致",
    emptyFilter: "没有匹配的对比维度。",
  },
  mindmap: {
    defaultTitle: "交互式思维导图",
    badge: (visible) => `思维导图 · ${visible} 可见节点`,
    expandAll: "全部展开",
    collapseL2: "折叠二级",
    resetView: "复位视图",
    searchPlaceholder: "搜索导图节点...",
    zoomLabel: (pct) => `缩放 ${pct}%`,
    selectedNodeBadge: "当前节点",
    branchCount: (count) => `${count} 个分支`,
    expandChildren: "展开子节点",
    collapseChildren: "折叠子节点",
  },
};

const EN_US_UI: TemplateUiDictionary = {
  shell: {
    switchToLight: "Switch to light theme",
    switchToDark: "Switch to dark theme",
    lightBtn: "☀️ Light",
    darkBtn: "🌙 Dark",
  },
  flashcards: {
    defaultTitle: "Interactive Flashcards",
    badge: (total) => `Flashcards · ${total}`,
    shuffle: "🔀 Shuffle",
    reset: "↺ Reset",
    all: (total) => `All (${total})`,
    masteredStat: (n) => `Mastered: ${n}`,
    goodStat: (n) => `Good: ${n}`,
    againStat: (n) => `Again: ${n}`,
    unratedStat: (n) => `Unrated: ${n}`,
    masteryProgress: "Mastery",
    masteredLabel: "Mastered",
    goodLabel: "Good",
    againLabel: "Again",
    backBadge: "Back · Answer",
    frontBadge: "Front · Prompt",
    backAria: "Flashcard back, click to flip to front",
    frontAria: "Flashcard front, click to reveal answer",
    hideHint: "Hide Hint",
    showHint: "💡 Show Hint",
    prev: "← Prev",
    flipToFront: "Flip to Front (Space)",
    flipToBack: "Flip to Answer (Space)",
    next: "Next →",
    rateAgain: "1 · Again",
    rateGood: "2 · Good",
    rateMastered: "3 · Mastered",
    emptyFilter: "No flashcards match the selected filter",
    showAllCards: "Show All Flashcards",
    shortcuts: "Shortcuts: Space / Enter to flip · ← / → to navigate · 1 / 2 / 3 to rate",
  },
  quiz: {
    defaultTitle: "Interactive Quiz",
    badge: (total) => `Quiz · ${total} Qs`,
    gradeAll: "✓ Grade All",
    reset: "↺ Retry",
    scoreSummary: (graded, total, correct) => `Graded ${graded} / ${total} · Correct ${correct}`,
    wrongCount: (wrong) => `${wrong} Incorrect`,
    showAllQuestions: "Show All Questions",
    wrongOnlyBtn: (wrong) => `Incorrect Only (${wrong})`,
    questionIndex: (n) => `Question ${n}`,
    types: {
      single: "Single Choice",
      multi: "Multiple Choice",
      tf: "True / False",
      fill: "Fill in the Blank",
    },
    defaultTfOptions: ["True", "False"],
    correctBadge: "✓ Correct",
    wrongBadge: "✕ Incorrect",
    fillPlaceholder: "Type your answer...",
    submitOne: "Submit",
    hideExplanation: "Hide Explanation",
    showExplanation: "Show Explanation",
    referenceAnswer: "Expected Answer: ",
    explanationLabel: "Explanation: ",
    wrongSummaryTitle: (wrong) => `Review Incorrect (${wrong})`,
    questionPrefix: (n) => `Q${n}: `,
    yourAnswer: "Your answer: ",
    correctAnswer: "Correct answer: ",
    unanswered: "Unanswered",
  },
  conceptMap: {
    defaultTitle: "Concept Map",
    badge: (nodes) => `Concept Map · ${nodes} Nodes`,
    resetLayout: "↺ Reset Layout",
    searchPlaceholder: "Search concept nodes...",
    examplesHeading: "Examples",
    connectionsHeading: "Connections",
    edgeBadge: "Relationship",
    emptySelection: "Click any concept node or edge to view details and examples.",
  },
  timeline: {
    defaultTitle: "Interactive Timeline",
    badge: (events) => `Timeline · ${events} Events`,
    verticalLayout: "↕ Vertical",
    horizontalLayout: "↔ Horizontal",
    allStages: (total) => `All Stages (${total})`,
    expandAll: "Expand All",
    collapseAll: "Collapse All",
    searchPlaceholder: "Search dates, titles, or keywords...",
    collapseDetails: "Hide Details",
    expandDetails: "Show Details",
    impactLabel: "Impact: ",
    emptyFilter: "No matching events found. Try changing the stage filter or search query.",
  },
  stepDerivation: {
    defaultTitle: "Step-by-Step Derivation",
    badge: (revealed, total) => `Derivation · Step ${revealed} / ${total}`,
    reset: "↺ Reset",
    revealAll: "Reveal All",
    problemBadge: "Problem / Given",
    activeRuleHeader: (stepNum) => `Active Transformation Rule (Step ${stepNum})`,
    prevStep: "← Prev Step",
    nextStep: "Next Step →",
    stepBadge: (stepNum) => `Step ${stepNum}`,
    rulePrefix: "Rule: ",
    hideHint: "Hide Hint",
    showHint: "💡 Hint",
    conclusionBadge: "Conclusion",
  },
  paramExplorer: {
    defaultTitle: "Parameter Explorer",
    badge: (params) => `Explorer · ${params} Params`,
    resetDefaults: "↺ Reset Defaults",
    presetsHeading: "Presets",
    controlsHeading: "Parameters",
    parseError: "Failed to parse expression",
    metricsSummary: (start, min, max) => `Start: ${start} · Min: ${min} · Max: ${max}`,
  },
  comparisonTable: {
    defaultTitle: "Comparison Matrix",
    badge: (items, dims) => `Comparison · ${items} Items × ${dims} Dimensions`,
    highlightDiff: "✨ Highlight Diffs",
    showAllDims: "Show All Dimensions",
    diffOnly: "Differences Only",
    searchPlaceholder: "Search dimensions, categories, or values...",
    allCategories: "All Categories",
    visibleColumns: "Columns:",
    dimensionHeader: "Dimension",
    diffBadge: "Diff",
    sameBadge: "Same",
    emptyFilter: "No matching dimensions found.",
  },
  mindmap: {
    defaultTitle: "Interactive Mindmap",
    badge: (visible) => `Mindmap · ${visible} Visible Nodes`,
    expandAll: "Expand All",
    collapseL2: "Collapse Level 2",
    resetView: "Reset View",
    searchPlaceholder: "Search mindmap nodes...",
    zoomLabel: (pct) => `Zoom ${pct}%`,
    selectedNodeBadge: "Selected Node",
    branchCount: (count) => `${count} ${count === 1 ? "branch" : "branches"}`,
    expandChildren: "Expand Children",
    collapseChildren: "Collapse Children",
  },
};

export function getTemplateUi(lang: TemplateLang): TemplateUiDictionary {
  return lang === "en-US" ? EN_US_UI : ZH_CN_UI;
}
