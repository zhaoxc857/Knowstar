# 教学质量离线评测

在仓库根目录运行。评测器只用 Python 3.10+ 标准库，读取本地 JSONL，不调用模型或访问网络。

```sh
python -m unittest discover -s tests/teaching_eval -v
python scripts/teaching_eval/evaluate.py --gold eval/teaching/gold.jsonl --outputs predictions.jsonl --runs 2 --json report.json
```

终端按模型和课程显示摘要。JSON 在 `models[模型名]` 下提供 `summary`、`courses` 和 `runs`，在 `details` 中保留每次原始响应、缺项、命中要点、引用判定及评分偏差。报告含原始模型文本和人工评语，请按学习数据管理。比较报告前核对 `gold_sha256`、`rules_version` 和轮次。

## 主力模型评测

以 ChatGPT 订阅和 DeepSeek 的真实输出分别评估。按下文 JSONL 格式整理同一批题目的回答，模型名中注明提供方与实际模型，保留轮次。仅使用评测题和指定的教材片段，不混入个人学习记录。评分脚本不读取账号凭据，也不会自动调用订阅或 API。路径与用量检查见[教学模型说明](../../docs/learning-evaluation.md#当前主力模型)。

## 可选的历史实验复现

已有输出可以直接评分。采集新输出时，先运行本地 Ollama 服务并从 `ollama list` 选择一个已安装的模型。以下示例在仓库根目录运行，写入一个全新的输出文件，避免覆盖旧结果。

```sh
python -B -c "from scripts.teaching_eval.evaluate import load_gold; print(len(load_gold('eval/teaching/gold.jsonl')))"
cargo run --locked -p knowstar --example teaching_eval -- eval/teaching/gold.jsonl predictions.jsonl qwen3.5:4b 2
python -B scripts/teaching_eval/evaluate.py --gold eval/teaching/gold.jsonl --outputs predictions.jsonl --runs 2 --json report.json
```

采集器只连接本机 `127.0.0.1:11434`，使用独立的内存数据库和内置模板。讲解复用助教系统提示，直接给定教材片段。判分复用主观题模板和校验器，记录首次判分。此流程不检验检索命中、完整聊天历史、自动修复后的评分或长期学习效果。

每轮使用不同的固定随机种子，温度为 0.2，关闭思考输出，最多生成 768 个 token。模型名、摘要和轮次写入每行。超时、截断或无效评分均记为失败，程序会继续剩余题目并在最后返回非零退出码，仍可对文件评分。请保存本次金标准和代码版本，避免用不同题库的总分推断模型优劣。

## 离线回放引用

保留采集到的原始文件，使用同一份教材样本将引用校正到新的输出文件。回放只使用给定片段编号和页码，沿用助教的正文校正逻辑，不访问模型或个人学习数据库。它无法测试在线检索范围、材料删除或聊天记录持久化，这些路径使用 Rust 集成测试。

```sh
cargo run --locked --offline -p knowstar --example teaching_eval -- --replay eval/teaching/gold.jsonl predictions.jsonl aligned.jsonl
python scripts/teaching_eval/evaluate.py --gold eval/teaching/gold.jsonl --outputs predictions.jsonl --runs 2 --json raw.report.json --citation-review raw.review.jsonl
python scripts/teaching_eval/evaluate.py --gold eval/teaching/gold.jsonl --outputs aligned.jsonl --runs 2 --json aligned.report.json --citation-review aligned.review.jsonl
```

对照两份报告的 `rules_version` 和 `gold_sha256`。页码纠正后，原先的错页引用会继续接受要点检查，因此待复核条数可能上升。未知片段在回放中会降级成普通文字，可能减少引用标记总数。报告模型本身的表现时使用原始文件。

## 数据

所有文件均为 UTF-8，每行一个 JSON 对象。金标准中的 `id` 全局唯一。以下两行是配套的小样例，保存为 `gold.jsonl` 即可试跑。

```jsonl
{"id":"e1","course":"calculus","task":"explain","question":"可导和连续的关系？","chunks":[{"id":"c1","page":1,"text":"可导则连续。绝对值函数在零点连续但不可导。"}],"concepts":[{"id":"rule","any":["可导则连续","可导必连续"],"chunks":["c1"]}],"counterexamples":[{"id":"example","any":["绝对值函数在零点连续但不可导"],"chunks":["c1"]}],"forbidden":["连续则可导"]}
{"id":"g1","course":"physics","task":"grade","question":"合力是多少？","student_answer":"6","answer_key":"6 N","rubric":"数值占 0.8，单位占 0.2。","score":0.8,"is_correct":true,"tolerance":0.05}
```

将下面两行保存为 `predictions.jsonl`，使用 `--gold gold.jsonl --outputs predictions.jsonl --runs 1`。此处用人工构造的输出演示格式。真实评测时只向模型提供任务所需的题目、教材和作答等输入，保留金标准中的目标分、判定及检核短语用于离线比对。

```jsonl
{"case_id":"e1","model":"provider/model","run":1,"text":"可导必连续 [[cite:c1|p.1]]。反例是绝对值函数在零点连续但不可导 [[cite:c1|p.1]]。"}
{"case_id":"g1","model":"provider/model","run":1,"score":0.8,"is_correct":true,"feedback":"数值正确，请补上单位 N。"}
```

- 每个模型每轮应覆盖全部题目。可重复指定 `--outputs` 合并多个文件。模型标识建议包含服务商、模型与配置版本，`run` 是从 1 开始的整数，省略时为 1。相同模型、轮次、题目的重复行会报错。
- 默认按所有输出中出现的最大轮次和模型名补齐缺项。用 `--runs N` 指定计划轮数，重复传 `--model 名称` 可纳入完全无响应的模型，避免整轮或整组丢失后被遗漏。
- 调用失败时保留上述三个标识，另写非空 `error` 字段。缺失行、调用失败、空回答或不合法评分均计入分母，`coverage` 仅计有效响应。分数要求是 0 到 1 的数字，判定要求是布尔值，兼容 `isCorrect`。

## 读懂分数

| 指标 | 计算规则 |
| --- | --- |
| `explanation` | 每题匹配到的概念与反例数除以该题要求总数，再对讲解题取平均。命中任一 `forbidden` 短语时该题记零。 |
| `concept_recall`、`counterexample_recall` | 分别汇总命中要点占比。每个要点的 `any` 至少匹配一项才算命中。反例和禁用断言可省略。 |
| `citation_alignment` | 有支持的不同要点数除以要求要点总数与错误引用数之和。漏引损失对应要点，伪引用另扣，重复正确引用无额外收益。 |
| `citation_location_accuracy` | 能定位到给定片段、格式正确且所附页码无误的标记占比。仅含正确片段编号也可定位。没有标记时为 `null`。可用 `--min citation_location_accuracy=1` 检查错页、未知片段和格式错误，另配合覆盖率与引用召回率检查漏引。 |
| `citation_precision`、`citation_recall` | 分别衡量有效引用占全部引用的比例、有支持要点占所需要点的比例。 |
| `grading` | 判定与金标准一致且分数绝对误差不超过该题 `tolerance` 的占比。容差省略时为零。另报 `decision_accuracy`、`within_tolerance` 和平均绝对误差 `score_mae`。 |
| `repeat_agreement` | 同模型同题所有预期轮次两两比较，判定一致且分差在容差内的配对占比。另报判定一致率和平均分差。始终答错也可能很稳定，应同时看 `grading`。 |

漏答与无效评分按不一致、绝对误差 1 计算，涉及它们的配对同样处理。没有适用题目或配对时报告为 `null`。

`citation_issues` 按原因统计未通过检查的引用，每条只归入一个原因。先核对格式、段落和页码（`malformed`、`unknown_chunk`、`wrong_page`），再检查是否命中禁用断言（`contradicted`）或无法用要点短语确认支持关系（`unsupported`）。遇到 `unsupported` 时，请对照原文复核公式和同义表述。

引用紧跟对应语句，可写 `[[cite:段落ID|p.页码]]` 或 `[[cite:段落ID]]`，也兼容单方括号。段落必须存在于本题教材中，提供的页码必须准确。引用前最近一句的要点还须将该段落列在自己的 `chunks` 中。金标准作者应逐段核实支持关系。

**讲解和引用支持属于启发式检查。** 匹配会做 Unicode NFKC 归一化，忽略大小写、空白、粗体和数学定界符，统一常见 LaTeX 乘号、负号及单位排版。它不会推导等价公式。改写、否定句、公式大小写或引述错误观点都可能导致误判。建议抽查原回答与教材，并用独立 `--reviews reviews.jsonl` 录入人工分。

```jsonl
{"case_id":"e1","model":"provider/model","run":1,"score":0.8,"note":"举例正确，仍需说明左右导数为何不同。"}
```

人工分只接受已返回有效回答的讲解题，单独报告已复核样本均分 `human_explanation` 和复核覆盖率 `review_coverage`，不会覆盖自动结果。请将复核文件与对应批次一起保存。

### 逐条复核引用

```sh
python scripts/teaching_eval/evaluate.py --gold eval/teaching/gold.jsonl --outputs predictions.jsonl --json report.json --citation-review flags.jsonl
```

`flags.jsonl` 中每条可疑引用占一行，与各模型的 `bad_references` 合计对应。没有可疑引用时生成空文件。未给出引用的要点仍计入漏引，在报告的 `unsupported_points` 中查看。导出不会改变得分，回归门槛未通过时也会生成清单。两个输出文件需使用不同路径，并避开金标准、预测和人工复核文件。

1. 用 `model`、`course`、`case_id`、`run` 定位作答。`citation_index` 从 1 开始计入全部引用，`offset` 是标记在回答中的字符起点，从 0 开始。
2. 对照题干 `question`，阅读原始相邻断言 `claim`、引用标记 `token` 和触发原因 `reason`。连续引用共享前一条断言，公式和原始标点保留。
3. 查看 `cited_chunk` 的实际段落编号、教材页码和正文。无法按编号定位时该字段为 `null`。`matched_points` 给出本句命中的要点、短语和金标准段落编号，`candidate_chunks` 列出相应的教材段落，`forbidden_hits` 保留本句命中的禁用断言。清单只展示核对依据，需人工判断段落是否真正支持原话。

### 匹配规则版本

当前 `rules_version` 为 2，未记录此字段的早期报告按版本 1 处理。版本 2 统一常见导数撇号，并检查数字、导数、幂和下标的局部边界。例如 `u′v′` 不再命中 `u′v`，`60` 与 `6.5` 不再命中 `6`，`2 m/s²` 不再命中 `2 m/s`。中文短语仍可连续匹配。评分公式未变，请用同一版本重新评测各批次的原始输出再比较。

## 回归门槛

```sh
python scripts/teaching_eval/evaluate.py --gold gold.jsonl --outputs predictions.jsonl --json report.json --min coverage=1 --min citation_alignment=0.9 --max score_mae=0.1
```

示例阈值可按基线调整，默认无门槛。重复指定 `--min` 或 `--max` 会对每个模型的总体指标分别检查，支持的名称可用 `--help` 查看。通过返回 0。任一门槛未达标或对应指标不可计算时仍保存报告，返回 1。文件、标识、金标准或参数不合法时返回 2。
