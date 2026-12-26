# 跨学科引文核验留出集

[来源文件](transfer_sources.jsonl)含 6 个独立编写的虚构场景，共 24 个片段。[核验文件](transfer_checks.jsonl)含 24 条断言记录。文件均为 UTF-8 JSONL，每行一个对象。内容用于离线评测，未用于本轮提示调试。

按 `case_id` 查找来源，再按 `chunk_ids` 顺序取出片段。核验时仅提供本条断言和选中的证据。将 `expected` 和 `rationale` 留在评分端。按核验文件行号关联结果，保留相同断言配不同证据的对照。

每组包含 2 条 `supported`、1 条 `insufficient` 和 1 条 `contradicted`。允许直接推理、比较和基本算术。全部条件有据才判支持，材料直接否定任一必要条件时判反驳，缺少证据且没有明确冲突时判证据不足。建议同时报告 24 条断言的命中数及 6 组对照中两条均命中的组数。缺失结果保留在分母中。

## 结构校验

在仓库根目录用 Python 3 运行以下代码。预期输出 `6 24 24`，依次表示场景数、唯一片段数、断言记录数。此检查不调用模型。

```python
from collections import Counter, defaultdict
from pathlib import Path
import json, re

def read(name):
    path = Path("eval/teaching") / f"transfer_{name}.jsonl"
    return [json.loads(s) for s in path.read_text(encoding="utf-8").splitlines()]

sources, checks = read("sources"), read("checks")
assert len(sources) == 6 and len(checks) == 24
ids, used, by_case = set(), set(), {}
for s in sources:
    assert set(s) == {"id", "task", "chunks"} and s["task"] == "explain"
    assert s["id"] not in by_case and 3 <= len(s["chunks"]) <= 4
    by_case[s["id"]] = set()
    for c in s["chunks"]:
        assert set(c) == {"id", "text"} and c["text"].strip()
        assert re.fullmatch("[A-Za-z0-9]+", c["id"]) and c["id"] not in ids
        ids.add(c["id"])
        by_case[s["id"]].add(c["id"])

counts, pairs, seen = defaultdict(Counter), defaultdict(set), set()
for r in checks:
    assert set(r) == {"case_id", "chunk_ids", "claim", "expected", "rationale"}
    k, chunks, claim = r["case_id"], r["chunk_ids"], r["claim"]
    assert claim.strip() and r["rationale"].strip()
    assert chunks and len(chunks) == len(set(chunks)) and set(chunks) <= by_case[k]
    key = k, frozenset(chunks), claim
    assert key not in seen
    seen.add(key)
    used.update(chunks)
    counts[k][r["expected"]] += 1
    pairs[k, claim].add(r["expected"])
assert used == ids and set(counts) == set(by_case)
assert all(v == Counter(supported=2, insufficient=1, contradicted=1) for v in counts.values())
assert {k for (k, _), v in pairs.items() if v == {"supported", "insufficient"}} == set(by_case)
print(len(sources), len(ids), len(checks))
```
