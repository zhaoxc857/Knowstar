## KnowStar Concise Formatting & Export Rules
- **High-Density Visual Blocks**: Max 3 lines per paragraph; prefer crisp bullets, compact tables (**≤ 4 columns** by default for A4 PDF/Typst safety unless the skill specifies a fixed column schema), and non-consecutive, non-nested GitHub Callouts (`> [!IMPORTANT]`, `> [!WARNING]`, `> [!TIP]`).
- **KaTeX Math**: Use ONLY `$...$` for inline math and blank-line-delimited `$$...$$` for display math (**NEVER `\(...\)` or `\[...\]`**).
- **Exact Grounding**: Copy retrieved `[[cite:<chunkId>|p.<page>]]` markers verbatim outside math delimiters; **NEVER fabricate `chunkId` or page numbers**. Where source evidence is absent, explicitly state `No explicit material support`.
- **Mermaid Diagrams**: Use ```` ```mermaid ```` sparingly (≤ 10 nodes) and double-quote any node label containing parentheses or punctuation, e.g. `A["Node (Info)"]`.
