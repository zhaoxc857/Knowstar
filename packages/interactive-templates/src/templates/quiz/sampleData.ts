export type QuizQuestionType = "single" | "multi" | "tf" | "fill";

export interface QuizQuestion {
  id?: string;
  type: QuizQuestionType;
  prompt: string;
  options?: string[];
  answer: string | number | boolean | Array<string | number>;
  explanation?: string;
  knowledgePoint?: string;
}

export interface QuizData {
  title: string;
  subtitle?: string;
  lang?: string;
  questions: QuizQuestion[];
}

export const QUIZ_SAMPLE: QuizData = {
  title: "数据结构与算法核心测验",
  subtitle: "覆盖单选、多选、判断与填空题型，支持即时判分、解析展开与错题汇总",
  questions: [
    {
      id: "q1",
      type: "single",
      knowledgePoint: "时间复杂度",
      prompt: "对长度为 $n$ 的有序数组执行二分查找（Binary Search），最坏情况时间复杂度是？",
      options: ["$O(1)$", "$O(\\log n)$", "$O(n)$", "$O(n \\log n)$"],
      answer: 1,
      explanation: "每次比较都将搜索区间减半，最多比较 $\\lceil \\log_2(n+1) \\rceil$ 次，因此最坏时间复杂度为 $O(\\log n)$。",
    },
    {
      id: "q2",
      type: "multi",
      knowledgePoint: "排序稳定性",
      prompt: "以下哪些排序算法在标准实现下属于稳定排序（Stable Sort）？（多选）",
      options: ["归并排序 (Merge Sort)", "快速排序 (Quick Sort)", "插入排序 (Insertion Sort)", "堆排序 (Heap Sort)"],
      answer: [0, 2],
      explanation: "归并排序与插入排序在相等元素相遇时不改变其相对顺序，属于稳定排序；标准快速排序与堆排序均涉及跨区间交换，不稳定。",
    },
    {
      id: "q3",
      type: "tf",
      knowledgePoint: "图论基础",
      prompt: "任何无向连通图如果边数恰好等于顶点数减一（$|E| = |V| - 1$），则该图一定是一棵树。",
      answer: true,
      explanation: "在无向图中，连通且满足 $|E| = |V| - 1$ 等价于无环且连通，即必然构成一棵树。",
    },
    {
      id: "q4",
      type: "fill",
      knowledgePoint: "哈希表",
      prompt: "在开放寻址法或拉链法哈希表中，装填因子 $\\alpha$ 的计算公式为元素个数 $n$ 除以____（填中文术语或英文单词）。",
      answer: ["桶数", "槽位数", "表长", "capacity", "buckets"],
      explanation: "装填因子 $\\alpha = n / m$，其中 $m$ 为哈希表表长（桶数/槽位数）。",
    },
  ],
};
