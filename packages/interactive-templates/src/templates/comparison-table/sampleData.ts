export interface ComparisonItem {
  id: string;
  name: string;
  subtitle?: string;
  badge?: string;
}

export interface ComparisonDimension {
  id?: string;
  name: string;
  category?: string;
  note?: string;
  values: Record<string, string>;
}

export interface ComparisonTableData {
  title: string;
  subtitle?: string;
  lang?: string;
  items: ComparisonItem[];
  dimensions: ComparisonDimension[];
}

export const COMPARISON_TABLE_SAMPLE: ComparisonTableData = {
  title: "常见机器学习模型范式对比表",
  subtitle: "支持关键词搜索、分类筛选与差异项高亮，快速定位核心异同",
  items: [
    { id: "linear", name: "线性/逻辑回归", subtitle: "广义线性模型", badge: "基线" },
    { id: "gbdt", name: "梯度提升树 (GBDT)", subtitle: "XGBoost / LightGBM", badge: "表格王者" },
    { id: "transformer", name: "Transformer", subtitle: "自注意力深度网络", badge: "序列/多模态" },
  ],
  dimensions: [
    {
      id: "d1",
      name: "可解释性",
      category: "工程特性",
      values: {
        linear: "极高（权重直接对应特征边际贡献）",
        gbdt: "中等（可结合 SHAP / 特征重要度）",
        transformer: "较低（需借助注意力可视化与归因方法）",
      },
      note: "金融风控、医疗辅助场景常优先关注可解释性",
    },
    {
      id: "d2",
      name: "表格数据表现",
      category: "适用场景",
      values: {
        linear: "一般（依赖人工特征交叉）",
        gbdt: "极佳（天然捕获非线性与高阶交互）",
        transformer: "中等（小样本表格易过拟合）",
      },
    },
    {
      id: "d3",
      name: "训练硬件偏好",
      category: "算力与部署",
      values: {
        linear: "CPU 即可高效训练",
        gbdt: "多核 CPU 或单卡 GPU",
        transformer: "强依赖大规模 GPU / 张量加速",
      },
    },
    {
      id: "d4",
      name: "支持特征标准化",
      category: "工程特性",
      values: {
        linear: "建议做均值方差归一化",
        gbdt: "对单调缩放不敏感",
        transformer: "内部包含 LayerNorm / RMSNorm",
      },
    },
    {
      id: "d5",
      name: "是否属于监督学习范式",
      category: "理论属性",
      values: {
        linear: "支持有监督训练",
        gbdt: "支持有监督训练",
        transformer: "支持有监督训练",
      },
      note: "三者在微调或分类任务中均支持标准监督损失函数优化",
    },
  ],
};
