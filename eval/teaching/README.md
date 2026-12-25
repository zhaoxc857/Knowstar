# 教学评测用教材与答案

[gold.jsonl](gold.jsonl) 收录 12 道中文题。微积分和物理各有 3 道讲解题、3 道判分题。题目与讲义按下列公开教材的知识点和例解重新编写，数字和情境有改动。学生作答均为构造样本，不含真实学生数据。

[reference_answers.jsonl](reference_answers.jsonl) 提供 6 份讲解参考稿，按 `id` 与讲解题对应。判分题的答案和评分依据直接写在 `gold.jsonl`。两份文件都不含模型运行结果。

## 怎么用

在仓库根目录，用 Python 3.10 或更新版本离线检查数据。

```sh
python -B -c "from scripts.teaching_eval.evaluate import load_gold; print(len(load_gold('eval/teaching/gold.jsonl')))"
```

如需评测已有的两轮真实回答，按照[评测器说明](../../scripts/teaching_eval/README.md)准备 `predictions.jsonl`，再运行下列命令。轮次按实际计划调整。

```sh
python scripts/teaching_eval/evaluate.py --gold eval/teaching/gold.jsonl --outputs predictions.jsonl --runs 2 --json report.json
```

- 讲解时只传入 `question` 与 `chunks`。每题检查两个要点和一个反例。请把来源标在它支持的句末，例如 `原指数作为系数[[cite:mp1|p.1]]。`。每题另含一段相关但不能证明这些要点的材料，用于检查引文是否贴切。
- 判分时另提供 `student_answer`、`answer_key` 和 `rubric`。本组每题两个独立采分点，各占 0.5 分。预期分数与实际分数的绝对误差上限为 0.05，还要核对正误判断。
- 采集时保留 `id` 用于关联结果。请将目标分数、正误标签、匹配短语、要点与来源的对应关系、参考讲解留给离线评测。
- `page` 和标记中的 `p.` 使用本评测自编讲义的页序，范围为 1–24。讲解与判分可共享同一段材料。原版书页或章节见下表。

## 出处与复核

### 微积分

Silvanus P. Thompson，[Calculus Made Easy](https://www.gutenberg.org/files/33283/33283-h/33283-h.htm)，1914 年第二版。[Project Gutenberg 书目](https://www.gutenberg.org/ebooks/33283)标注该书在美国属于公有领域。下表链接使用这版正文中的印刷页码。

| 题号与讲义页 | 教材核对位置与结论 | 本题判分依据 | 讲解干扰段 |
| --- | --- | --- | --- |
| `calc-e1`、`calc-g1`，1–4 | [第 IV 章](https://www.gutenberg.org/files/33283/33283-h/33283-h.htm#CHAPTER_IV) 的[练习 I 第 1 题](https://www.gutenberg.org/files/33283/33283-h/33283-h.htm#Page_24)与[答案第 252 页](https://www.gutenberg.org/files/33283/33283-h/33283-h.htm#Page_252)给出 `(x^13)′=13x^12`。 | `(x^5)′=5x^4`，代入 2 得 80。两项都对，得 1 分。 | `mp2` 讨论幂的乘方。 |
| `calc-e2`、`calc-g2`，5–8 | 第 VI 章[第 37–38 页乘积例解](https://www.gutenberg.org/files/33283/33283-h/33283-h.htm#Page_37)分别保留另一因子并相加，得到 `(uv)′=u′v+uv′`。 | `x²(x+1)=x³+x²`，在 1 处斜率为 5。学生误将两个导数相乘，算得 2，两项均错，得 0 分。 | `mu2` 讲和的导数。 |
| `calc-e3`、`calc-g3`，9–12 | 第 IX 章[第 66–67 页首例](https://www.gutenberg.org/files/33283/33283-h/33283-h.htm#Page_66)将 `u=x²+a²` 代入外层幂函数后，还乘以 `du/dx=2x`。 | 学生写对 `dy/du=2u`，求 `dy/dx` 时漏乘 4，得 0.5 分。 | `mc4` 讲乘积法则。 |

### 物理

OpenStax，[College Physics](https://pressbooks.bccampus.ca/collegephysics/)，OpenStax CNX，© 2016-08-22 OpenStax。采用 BCcampus 收录、标明 [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) 的版本。物理部分据所列章节用中文归纳并重设情境、数值和评分细则，未使用教材插图、封面或标识。

| 题号与讲义页 | 教材核对位置与结论 | 本题判分依据 | 讲解干扰段 |
| --- | --- | --- | --- |
| `phys-e1`、`phys-g1`，13–16 | [第 2.3 节](https://pressbooks.bccampus.ca/collegephysics/chapter/time-velocity-and-speed/)末的理解检查第 1 题解答以列车往返说明平均速度为零时平均速率可以非零。 | 往返位移为零，路程为 120 m，平均速率为 4 m/s。学生只答对平均速度，得 0.5 分。 | `pv1` 讲瞬时速率。 |
| `phys-e2`、`phys-g2`，17–20 | [第 2.4 节](https://pressbooks.bccampus.ca/collegephysics/chapter/acceleration/)区分负加速度与减速。[第 2.5 节](https://pressbooks.bccampus.ca/collegephysics/chapter/motion-equations-for-constant-acceleration-in-one-dimension/)习题 6 的解答说明保持原加速度会使跑者在 4.5 s 后反向。 | 题设明确加速度持续不变。`8−2t=0` 得 4 s，第 6 秒末速度为 −4 m/s。两项都对，得 1 分。 | `pa3` 给出位移公式。 |
| `phys-e3`、`phys-g3`，21–24 | [第 4.4 节](https://pressbooks.bccampus.ca/collegephysics/chapter/newtons-third-law-of-motion-symmetry-in-forces/)例 1、例 2 和习题 1 解答说明受力对象及相互作用力的对应关系。平衡条件见[第 4.2 节](https://pressbooks.bccampus.ca/collegephysics/chapter/newtons-first-law-of-motion-inertia/)。 | 反作用力应为 18 N、向西。学生答 9 N、向东，大小与方向都错，得 0 分。 | `pf4` 讲同一物体上的平衡力。 |

## 使用边界

这组题适合检查短讲解、给定材料中的引文选择和两项式判分。它没有测试长文档检索、跨章节综合推理或真实学生作答的分布。每个学科只有三道判分题，单次命中率容易波动。

短语匹配可能漏掉等价公式或同义表达，也可能将对错误说法的反驳识别为错误。引用命中仅表示句中出现了约定要点且段落与标注相符。复核时请对照原回答、参考讲解和教材，重点检查方向、单位、否定词及引用是否支持整句话。
