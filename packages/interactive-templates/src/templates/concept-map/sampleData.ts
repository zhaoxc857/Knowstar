export interface ConceptNode {
  id: string;
  label: string;
  category?: string;
  summary: string;
  details?: string;
  examples?: string[];
  x?: number;
  y?: number;
}

export interface ConceptEdge {
  id?: string;
  source: string;
  target: string;
  label: string;
  description?: string;
}

export interface ConceptMapData {
  title: string;
  subtitle?: string;
  lang?: string;
  nodes: ConceptNode[];
  edges: ConceptEdge[];
}

export const CONCEPT_MAP_SAMPLE: ConceptMapData = {
  title: "注意力机制与 Transformer 概念图谱",
  subtitle: "可拖拽 SVG 节点，点击节点或连线查看原理详情与具体例证",
  nodes: [
    {
      id: "attention",
      label: "自注意力机制\n(Self-Attention)",
      category: "核心算子",
      summary: "通过 Query-Key 相似度为 Value 分配动态权重。",
      details: "允许序列中任意两个位置直接建立依赖关系，摆脱循环神经网络的顺序计算瓶颈。",
      examples: ["机器翻译中代词与先行词的长程指代消解", "代码补全中变量声明与引用关联"],
      x: 380,
      y: 120,
    },
    {
      id: "qkv",
      label: "Q / K / V 投影",
      category: "线性变换",
      summary: "输入向量经三组独立权重矩阵映射为查询、键、值。",
      details: "计算缩放点积注意力 softmax(QK^T / sqrt(d_k)) V，其中 sqrt(d_k) 防止梯度消失。",
      examples: ["d_model=512, h=8 时每个头的 d_k=64"],
      x: 150,
      y: 180,
    },
    {
      id: "mha",
      label: "多头注意力\n(Multi-Head)",
      category: "结构扩展",
      summary: "并行在多个表示子空间计算注意力并拼接输出。",
      details: "不同注意力头分别关注语法搭配、语义指代或局部邻域特征。",
      examples: ["第 1 头关注主谓一致，第 3 头关注定语修饰"],
      x: 610,
      y: 180,
    },
    {
      id: "pe",
      label: "位置编码\n(Positional Encoding)",
      category: "序列感知",
      summary: "为置换不变的注意力层注入词序与相对距离信息。",
      details: "从正余弦绝对位置编码演进到旋转位置编码 RoPE 与 ALiBi。",
      examples: ["LLaMA / Qwen 系列采用的 RoPE 旋转位置编码"],
      x: 200,
      y: 350,
    },
    {
      id: "ffn",
      label: "前馈网络与残差\n(FFN + Residual)",
      category: "非线性变换",
      summary: "逐位置执行升维-激活-降维映射，并配合 LayerNorm 稳定训练。",
      details: "现代大模型常采用 SwiGLU 门控激活与 Pre-Norm 残差结构。",
      examples: ["Transformer 块中注意力输出后的两层 MLP"],
      x: 560,
      y: 350,
    },
  ],
  edges: [
    { id: "e1", source: "qkv", target: "attention", label: "构成计算基础", description: "Q/K 计算注意力分数，再对 V 加权求和" },
    { id: "e2", source: "attention", target: "mha", label: "并行扩展", description: "将单头注意力拆分为 h 个并行子空间" },
    { id: "e3", source: "pe", target: "attention", label: "注入位置信息", description: "使点积结果感知词元先后与相对距离" },
    { id: "e4", source: "mha", target: "ffn", label: "残差输出接入", description: "多头注意力聚合上下文后交由 FFN 深加工" },
  ],
};
