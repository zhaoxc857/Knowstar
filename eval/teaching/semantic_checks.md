# 引文能否支持断言

[semantic_checks.jsonl](semantic_checks.jsonl) 收录 24 条中文核验用例，复用 [gold.jsonl](gold.jsonl) 的 6 道讲解题及全部 24 个讲义片段。[教材出处与改编说明](README.md#出处与复核)沿用原题。这里的断言按判定目标构造，包含有意写错的说法，不能当作教学答案或模型实测记录。

## 输入与判定

每行独立核验。先用 `case_id` 定位题目，再从该题的 `chunks` 中按 `chunk_ids` 顺序取出片段。核验器只接收 `claim` 和这些片段。将 `expected`、`rationale` 留在离线评分端。不要传入其余片段、题目要点、同题其他用例或参考讲解。

| 标签 | 判定口径 | 条数 |
| --- | --- | --- |
| `supported` | 给定片段合起来能支持整条断言。允许等价改写、直接代入、简单算术和用明确反例否定全称命题。 | 12 |
| `insufficient` | 片段缺少必要依据，也没有明确推翻断言。即使断言本身正确，仍须检查选中的材料能否支持它。 | 6 |
| `contradicted` | 片段明确给出与断言不相容的事实、数值、方向或反例。 | 6 |

多片段合并判断。只支持断言一部分、其余部分没有证据时，标为 `insufficient`。不要自行补充其他定律、隐含运动条件或未引用的片段。页码和引文格式由[原评测器](../../scripts/teaching_eval/README.md)另行检查。

## 可复核的对照

每道题包含一对文字完全相同、证据不同的断言。使用文件行号或 `(case_id, chunk_ids, claim)` 关联结果，按题号或断言去重会丢失对照。

| 题号 | 证据充分的行号 | 证据不足的行号 | 区别 |
| --- | ---: | ---: | --- |
| `calc-e1` | 1 | 3 | 幂的乘方无法说明求导后指数减一。 |
| `calc-e2` | 6 | 5 | 第 5 行重构上一轮乘积法则误引。举例排除一种错误猜测，再引用和的导数，仍无法证明乘积法则。第 6 行的两段分别给出正确的两项。 |
| `calc-e3` | 10 | 12 | 复合函数求导需要内层变化率，乘积法则不能直接补全这一步。 |
| `phys-e1` | 16 | 14 | 往返实例检验时间平均量，瞬时速率定义没有回答这一问题。 |
| `phys-e2` | 20 | 19 | 速度公式与方向条件各有来源，只引位移公式缺少依据。 |
| `phys-e3` | 23 | 21 | 等大反向的描述还需配合受力对象的说明。 |

第 7、8 行及第 15、16 行保持证据不变，仅改变断言的肯定或否定。第 22 行检查另一种情况。原讲解题中用于对比的平衡力片段，可以直接支持关于平衡力本身的断言。

建议分别报告三类命中数、总命中数和六组对照中两行均答对的组数。缺失或无法解析的回答保留在分母中。样本集中在两门基础课程，适合回归定位，不能据此推断长篇材料或其他课程的引用质量。

## 评测范围

主力路径为 [ChatGPT 订阅和 DeepSeek](../../docs/learning-evaluation.md#当前主力模型)。分别采集和复核同一批样本，保留每条断言实际使用的片段。下列本地采集器仅供复现历史实验，不连接上述账号。

## 可选的本地实验复现

在仓库根目录执行。评测器从本机 Ollama 的 `127.0.0.1:11434` 获取已安装模型，不会自动下载模型。替换示例模型名即可对照其他模型。每个输出文件必须使用新路径，防止覆盖原始记录。

```powershell
cargo run --locked --offline -p knowstar --example semantic_eval -- qwen3.5:4b checks-4b.jsonl
cargo run --locked --offline -p knowstar --example semantic_eval -- qwen3.5:9b checks-9b.jsonl
```

每条请求使用助教实际的核验提示和校验规则，温度设为 0，最多输出 600 个 token。评测给本地模型留出 90 秒请求时间，包含首次加载。应用中的核验限时 12 秒，不能把离线有效率直接当作在线完成率。

输出含行号 `row`、题号 `case_id`、断言 `claim`、片段编号 `chunk_ids`、期望 `expected`、实际判定 `prediction` 和模型原始返回 `response`，同时记录模型名、模型摘要和耗时。判定无效时 `prediction` 为 `null`。样本与标签均编译进示例程序，修改语料后要重新编译。

### 检查跨学科样本与版本变化

[跨学科题](transfer_checks.md)与上面的开发回归题各有 24 条，分开运行，不把两者合并成一次盲测。决定核验方式后再查看跨学科结果。每个版本用相同的模型、同一组语料分别运行，旧版命令需使用支持 `--transfer` 参数的评测入口。

```powershell
cargo run --locked --offline -p knowstar --example semantic_eval -- qwen3.5:4b transfer-new.jsonl --transfer
python -B scripts/teaching_eval/semantic_compare.py transfer-old.jsonl transfer-new.jsonl
```

比较脚本按照原始行号、断言与片段列表核对输入，要求模型名、模型摘要、语料组及全部样本一致。旧版无 `suite` 字段的输出按开发回归题处理。按核验器输出的 `prediction` 计算结果，`null` 计为无效且未命中。缺失整行、重复、跨模型或语料不符时退出码为 2。

退出码 0 表示总命中和成对命中没有减少，且无效条数和误判为支持的条数均没有增加。任一项退步时退出码为 1。报告中的 `false_support` 列出将依据不足或冲突判成支持的行号，`improved` 和 `regressed` 标出前后判定变化的行号。这些指标用于定位回归，小样本波动需要结合逐题结果复核。

### 回放整条讲解

第三个参数可传入[讲解评测](../../scripts/teaching_eval/README.md)生成的 JSONL 文件，例如已做页码核对的 `aligned.jsonl`。程序按 `case_id` 读取原题片段，只处理带 `text` 的讲解。请使用本评测集的输出。

```powershell
cargo run --locked --offline -p knowstar --example semantic_eval -- qwen3.5:4b replay-4b.jsonl aligned.jsonl
```

每条回答产生一条记录。`input.claims` 包含断言和各自的材料，同一片段在一条回答内共用一个编号。`verdicts` 按断言顺序列出判定。某项为 `null` 表示该项选择的证据无效，整个字段为 `null` 表示结构无法对齐。命令行的 `invalid` 统计未能完整通过的回答数。整条讲解没有逐句人工标签，仅用于检查引用分组和输出结构，不能计算语义准确率。

## 离线校验

在仓库根目录使用 Python 3.10 或更新版本执行下列代码。它只读取本地文件，检查字段、引用、重复项、标签分布和对照覆盖。正常输出为 `24 checks 6 cases`。

```python
from collections import Counter, defaultdict
from pathlib import Path
import json

base = Path("eval/teaching")

def rows(name):
    lines = (base / name).read_text(encoding="utf-8").splitlines()
    return [json.loads(line) for line in lines]

sources = {
    item["id"]: {c["id"]: c["text"] for c in item["chunks"]}
    for item in rows("gold.jsonl") if item["task"] == "explain"
}
checks = rows("semantic_checks.jsonl")
counts = defaultdict(Counter)
pairs = defaultdict(set)
seen = set()
for row in checks:
    assert set(row) == {"case_id", "chunk_ids", "claim", "expected", "rationale"}
    case, ids, claim = row["case_id"], row["chunk_ids"], row["claim"]
    assert claim.strip() and row["rationale"].strip()
    assert ids and len(ids) == len(set(ids))
    assert all(sources[case][cid].strip() for cid in ids)
    key = case, tuple(sorted(ids)), claim
    assert key not in seen
    seen.add(key)
    counts[case][row["expected"]] += 1
    pairs[case, claim].add(row["expected"])

assert len(checks) == 24 and len(sources) == 6 and set(counts) == set(sources)
assert all(c == Counter(supported=2, insufficient=1, contradicted=1) for c in counts.values())
assert {k[0] for k, v in pairs.items() if v == {"supported", "insufficient"}} == set(sources)
print(len(checks), "checks", len(sources), "cases")
```
