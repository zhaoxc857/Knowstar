export interface TimelineStage {
  id: string;
  label: string;
  color?: string;
}

export interface TimelineEvent {
  id?: string;
  date: string;
  title: string;
  stage?: string;
  summary: string;
  details?: string;
  impact?: string;
  tags?: string[];
}

export interface TimelineData {
  title: string;
  subtitle?: string;
  lang?: string;
  stages?: TimelineStage[];
  events: TimelineEvent[];
}

export const TIMELINE_SAMPLE: TimelineData = {
  title: "深度学习与大语言模型演进时间线",
  subtitle: "支持横向/纵向切换、阶段筛选与事件详情展开",
  stages: [
    { id: "foundation", label: "奠基期 (2012-2016)" },
    { id: "transformer", label: "架构革新 (2017-2019)" },
    { id: "scaling", label: "规模涌现 (2020-至今)" },
  ],
  events: [
    {
      id: "ev-1",
      date: "2012",
      title: "AlexNet 引爆深度卷积浪潮",
      stage: "foundation",
      summary: "在 ImageNet 竞赛中大幅降低图像分类错误率，验证了 GPU 并行训练深层网络的可行性。",
      details: "采用 ReLU 激活函数、Dropout 正则化与双 GPU 训练，推动计算机视觉进入深度学习时代。",
      impact: "开启现代深度学习十年高速发展期。",
      tags: ["CNN", "ImageNet"],
    },
    {
      id: "ev-2",
      date: "2017",
      title: "Transformer 架构提出",
      stage: "transformer",
      summary: "《Attention Is All You Need》完全以自注意力替代循环结构，实现高度并行序列建模。",
      details: "多头自注意力 + 位置编码 + 残差层归一化，成为后续预训练语言模型的统一底座。",
      impact: "统一 NLP、多模态乃至科学计算领域的主干网络范式。",
      tags: ["Attention", "并行训练"],
    },
    {
      id: "ev-3",
      date: "2018",
      title: "BERT 与双向预训练范式",
      stage: "transformer",
      summary: "通过掩码语言建模（MLM）实现“预训练 + 微调”通用自然语言理解。",
      details: "在 GLUE 等 11 项 NLP 基准测试中刷新纪录。",
      impact: "确立大规模无监督预训练的核心地位。",
      tags: ["预训练", "Encoder"],
    },
    {
      id: "ev-4",
      date: "2020-2023",
      title: "Scaling Law 与指令微调对齐",
      stage: "scaling",
      summary: "参数量与数据规模驱动上下文学习能力涌现，RLHF 使模型遵循人类意图。",
      details: "以 GPT-3、InstructGPT 与开源生态为代表，大语言模型逐步具备推理、编程与工具调用能力。",
      impact: "人工智能从专用小模型迈向通用智能助手阶段。",
      tags: ["Scaling Law", "RLHF"],
    },
  ],
};
