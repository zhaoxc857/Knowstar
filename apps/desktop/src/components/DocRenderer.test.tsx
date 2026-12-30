import reviewArtifact from "@/lib/review-fixtures/artifact.json";
import { decodeReviewMeta, decodeGuideCards } from "@/lib/reviewIpc";
import cards from "@/lib/review-fixtures/cards.json";
import { renderWithProviders } from "@/test/testUtils";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { useErrorText } from "@/lib/errors";
import { api, type ResolvedChunk } from "@/lib/ipc";
import { DocExcerpt, DocRenderer, isAllowedDocImageSrc } from "./DocRenderer";
import {
  extractDocCitationIds,
  normalizeKnowStarMarkdown,
  remarkKnowStarCitations,
  repairJsonLatexControlChars,
} from "./docPlugins";

const mockMermaidInitialize = vi.fn();
const mockMermaidRender = vi.fn(
  async (_id: string, code: string, _container?: HTMLElement) => ({
    svg: `<svg data-testid="mock-mermaid-svg"><text>${code}</text></svg>`,
  }),
);

vi.mock("mermaid", () => ({
  default: {
    initialize: mockMermaidInitialize,
    render: mockMermaidRender,
  },
}));

const CHUNK_MAP: Record<string, ResolvedChunk> = {
  ck_1: {
    chunkId: "ck_1",
    materialId: "m_1",
    materialTitle: "Linear Algebra",
    sectionId: "sec_1",
    sectionTitle: "Matrices",
    pageStart: 4,
    pageEnd: 4,
    bboxJson: null,
    snippet: "Matrix product AB is not commutative in general.",
  },
};

describe("DocRenderer", () => {
  beforeEach(() => {
    mockMermaidInitialize.mockClear();
    mockMermaidRender.mockClear();
    document.documentElement.classList.remove("dark");
  });

  afterEach(async () => {
    clearMocks();
    document.documentElement.classList.remove("dark");
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("displays PowerPoint bookmark letters in outlines and saved page excerpts without rewriting the selection", () => {
    const source = "幻灯片 41: 5.6.2 CMOS主从加粗斜体 大写 D触发器";
    const first = render(<DocExcerpt text={source} />);
    expect(first.container.querySelector(".katex")).toBeTruthy();
    expect(first.container.textContent).not.toContain("加粗斜体");
    expect(first.container.querySelector("annotation")?.textContent).toBe("\\boldsymbol{D}");
    const saved = render(<DocExcerpt text={"第 6 页 · 幻灯片 7：主从加粗斜体 大写 J 加粗斜体 大写 K 触发器\n选择了加粗斜体 大写 X"} />);
    expect(saved.container.querySelector("annotation")?.textContent).toBe("\\boldsymbol{JK}");
    expect(saved.container).toHaveTextContent("选择了加粗斜体 大写 X");
    const plain = render(<DocExcerpt text={"设置加粗斜体 大写 A 和大写 B"} />);
    expect(plain.container).toHaveTextContent("设置加粗斜体 大写 A 和大写 B");
    const code = render(<DocExcerpt text={"幻灯片 5: `加粗斜体 大写 H` 与加粗斜体 大写 HDL"} />);
    expect(code.container).toHaveTextContent("加粗斜体 大写 H");
    expect(code.container).toHaveTextContent("加粗斜体 大写 HDL");
  });

  it("retains both the prime and the vertical scripts of a primed source signal", () => {
    const value = "本拍 Q′_3、下拍 Q'_{3}^{n+1}，以及 x_i^2。";
    for (const ui of [<DocExcerpt text={value} />, <DocRenderer content={value} autoResolveCitations={false} />]) {
      const { container } = render(ui);
      expect(container.querySelectorAll(".katex-error")).toHaveLength(0);
      expect(container.querySelectorAll("msubsup")).toHaveLength(3);
      expect(container.querySelectorAll("msubsup")[0].textContent).toContain("′");
      expect(container.querySelectorAll("msubsup")[1].textContent).toContain("′");
    }
    const formula = render(<DocExcerpt text={"$Q'_3^{n+1}$、$Q′_{i}^{k+1}$ 和 $Q'_3$。"} />);
    expect(formula.container.querySelector(".katex-error")).toBeNull();
    expect(formula.container.querySelectorAll("msubsup")).toHaveLength(3);
    expect([...formula.container.querySelectorAll("msubsup")].every(m => m.firstElementChild?.textContent?.startsWith("Q"))).toBe(true);
    const repeated = "导数 x''_i^2、β″_i^2 和 y‴_{j}^{k+1}，代码 `x''_1^2`。";
    for (const ui of [<DocExcerpt text={repeated} />, <DocRenderer content={repeated} autoResolveCitations={false} />]) {
      const { container } = render(ui);
      expect(container.querySelector(".katex-error")).toBeNull();
      const bases = Array.from(container.querySelectorAll("msubsup"), m => m.firstElementChild?.textContent);
      expect(bases).toEqual(["x′′", "β′′", "y′′′"]);
      expect(container.querySelector("code")).toHaveTextContent("x''_1^2");
    }
    const clean = "$Q'_3$、$Q'_4$ 和 `Q'_3 Q'_4`，[原文](https://book.test/Q'_3)";
    expect(normalizeKnowStarMarkdown(clean)).toBe(clean);
  });

  it("typesets course subscripts, powers, stacked bars and fractions in prose and snippets", () => {
    const md = String.raw`引脚 Q_A、V_CC 与 I_{OH\max}，量 x_i^2 和 a^{n+1}，\overline{\overline{A}+B}、\frac{I_A}{I_B}、\mu。`;
    const { container } = render(<DocRenderer content={md} autoResolveCitations={false} />);
    expect(container.querySelectorAll(".katex-error")).toHaveLength(0);
    expect(container.querySelectorAll("msub")).toHaveLength(5);
    expect(container.querySelectorAll("msub")[1].lastElementChild?.textContent).toBe("CC");
    expect(container.querySelector("msubsup")).not.toBeNull();
    expect(container.querySelector("msup")).not.toBeNull();
    expect(container.querySelectorAll("mover")).toHaveLength(2);
    expect(container.querySelector("mfrac")).not.toBeNull();
    expect(container.querySelectorAll(".katex")).toHaveLength(8);
    const snippet = render(<DocExcerpt text="N_{OH}、x² 和 xₙ，10<sup>−3</sup> s，H<sub>2</sub>O" />);
    expect(snippet.container.querySelector("msub")).not.toBeNull();
    expect(snippet.container.querySelector("msup")).not.toBeNull();
    expect(snippet.container.querySelector("sup")).toHaveTextContent("−3");
    expect(snippet.container.querySelector("sub")).toHaveTextContent("2");
  });

  it("formats literal OCR line breaks and underlines without attributes or raw HTML execution", () => {
    const text = "AC<br>BD<br/>CE<br />DF，<u>下降沿</u>，Q<sub>12</sub>，<u onclick='x'>原文</u>";
    for (const ui of [<DocExcerpt text={text} />, <DocRenderer content={text} autoResolveCitations={false} />]) {
      const { container } = render(ui);
      expect(container.querySelectorAll("br")).toHaveLength(3);
      expect(container.querySelectorAll("u")).toHaveLength(1);
      expect(container.querySelector("u")).toHaveTextContent("下降沿");
      expect(container.querySelector("sub")).toHaveTextContent("12");
      expect(container.querySelector("[onclick]")).toBeNull();
    }
    const preview = render(<DocExcerpt text="AE<br>DF" />);
    expect(preview.container.querySelector("br")).not.toBeNull();
    const code = render(<DocRenderer content={"`a<br>b`"} autoResolveCitations={false} />);
    expect(code.container.querySelector("code")).toHaveTextContent("a<br>b");
    expect(code.container.querySelector("br")).toBeNull();
  });

  it("keeps digit groups colored without tinting the radix subscript or operators", () => {
    const text = String.raw`$(\color{red}{5}\color{blue}{3})_{10}=53$`;
    for (const ui of [<DocExcerpt text={text} />, <DocRenderer content={text} autoResolveCitations={false} />]) {
      const { container } = render(ui);
      expect(container.querySelector(".katex-error")).toBeNull();
      const colors = [...container.querySelectorAll("mstyle[mathcolor]")];
      expect(colors.map((c) => [c.getAttribute("mathcolor"), c.textContent])).toEqual([["red", "5"], ["blue", "3"]]);
      expect(container.querySelector("msub mn")?.textContent).toBe("10");
    }
  });

  it("shows quotient and remainder columns from LaTeX arrays in both notes and excerpts", () => {
    const text = String.raw`$$
\begin{array}{r|r@{\quad}r}
2&155&\\ \cline{2-2}
2&77&1\\ \cline{2-2}
2&38&1\\ \cline{2-2}
\end{array}
$$`;
    for (const ui of [<DocExcerpt text={text} />, <DocRenderer content={text} autoResolveCitations={false} />]) {
      const { container } = render(ui);
      expect(container.querySelector(".katex-error")).toBeNull();
      const values = [...container.querySelectorAll("mtable mtr")].map((tr) =>
        [...tr.querySelectorAll("mtd")].map((td) => td.textContent),
      );
      expect(values).toEqual([["2", "155", ""], ["2", "77", "1"], ["2", "38", "1"]]);
    }
    const literal = render(<DocRenderer content={"~~~latex\n" + text + "\n~~~"} autoResolveCitations={false} />);
    expect(literal.container.querySelector("pre")?.textContent).toContain(String.raw`\cline{2-2}`);
    expect(literal.container.querySelector("pre")?.textContent).toContain(String.raw`@{\quad}`);
  });

  it("groups min and max labels in bare electrical ratings and keeps the clock direction bar", () => {
    const sample = String.raw`I_OHmax＝−0.5 mA，I_OLmax＝4 mA，I_ILmax，I_IHmin，U/\overline{D}=1，Q₁。`;
    const { container } = render(<DocExcerpt text={sample} />);
    expect(container.querySelectorAll(".katex-error")).toHaveLength(0);
    const scripts = [...container.querySelectorAll("msub")].map((m) => m.lastElementChild?.textContent);
    expect(scripts).toEqual(["OHmax", "OLmax", "ILmax", "IHmin", "1"]);
    expect(container.querySelector("mover")).toHaveTextContent("D");
    expect(container.querySelectorAll(".katex")).toHaveLength(6);
    const reserved = render(<DocExcerpt text="file_I_OHmax.txt X_INTmaximum Q_ABCmax.pdf name/I_OHmax" />);
    expect(reserved.container.querySelector(".katex")).toBeNull();
  });

  it("keeps adjoining overbars, grouped logic products, port labels and unsigned ratios intact", () => {
    const source = String.raw`F=A\overline{B}+\overline{A}B，\overline{\overline{D}}Q^{n}，P_{3}P_{4}，CLK_{A}，FF_{i}，cp_{1}，170m^{2}，1I_{DM}，nI_{ILmax}，\lvert\frac{I_{OHmax}}{I_{IHmax}}\rvert=\frac{400μA}{20μA}=20，13V_{REF}/15，\frac{R}{2}d，\overline{ST(I_{0}+I_{1})}，A\overline{B}\overline{C}`;
    for (const ui of [<DocExcerpt text={source} />, <DocRenderer content={source} autoResolveCitations={false} />]) {
      const { container } = render(ui);
      expect(container.querySelectorAll("mfrac")).toHaveLength(3);
      expect(container.querySelectorAll("mover")).toHaveLength(7);
      expect(container.querySelectorAll("msup")).toHaveLength(2);
      expect(container.querySelectorAll("msub")).toHaveLength(12);
      expect(container.querySelector(".katex-error")).toBeNull();
      const annotations = [...container.querySelectorAll("annotation")].map((n) => n.textContent);
      expect(annotations).toContain(String.raw`\overline{\overline{D}}Q^{n}`);
      expect(annotations).toContain(String.raw`P_{3}P_{4}`);
      container.querySelectorAll(".katex").forEach((node) => node.remove());
      expect(container.textContent).not.toMatch(/\\[a-z]+|[_^]\{/i);
    }
  });

  it("does not interpret composite file names, identifiers or partial groups as formulas", () => {
    const text = String.raw`doc_{id} file/CLK_{A}.png ABC_{i}.svg user_id ADC_CLK_A x_axis mean_value name@Q_{A} \overline{B`;
    const { container } = render(<DocExcerpt text={text} />);
    expect(container.querySelector(".katex")).toBeNull();
    expect(container).toHaveTextContent(text);
  });

  it("keeps engineering notation out of links, filenames, HDL, citations and already formatted formulas", () => {
    const md = [
      "report_v2 A_B.pdf /dir/Q_D.txt https://study.test/Q_A x_axis snake_case A ^ B A^B 4'b1001",
      "[course](https://study.test/x_i) [[cite:ck_1|p.4]] `Q_A`",
      "```verilog", "assign Q_A = a_i ^ b_i;", "```",
      "端口 $Q_{A}$ 预算 $50 美元。",
    ].join("\n");
    const { container } = render(<DocRenderer content={md} citations={CHUNK_MAP} />);
    expect(container.querySelectorAll(".katex")).toHaveLength(1);
    expect(container.querySelector("pre code")).toHaveTextContent("assign Q_A = a_i ^ b_i;");
    expect(screen.getByTestId("citation-link-trigger")).toBeInTheDocument();
    expect(container).toHaveTextContent("report_v2 A_B.pdf /dir/Q_D.txt");
  });

  it("preserves absolute values in math table cells and gives a standalone equation display spacing", () => {
    const md = [
      "| 公式 | 说明 | 引用 |", "| --- | --- | --- |",
      String.raw`| $N_{OH}=\left|\frac{I_{OH}}{I_{IH}}\right|$ | $|x|$ | [[cite:ck_1|p.4]] |`, "",
      String.raw`$$N_{OL}=\left|\frac{16}{3\times1.6}\right|$$`,
    ].join("\n");
    const { container } = render(<DocRenderer content={md} citations={CHUNK_MAP} />);
    expect(container.querySelectorAll("tbody td")).toHaveLength(3);
    expect(container.querySelectorAll("tbody td .katex")).toHaveLength(2);
    expect(container.querySelectorAll(".katex-error")).toHaveLength(0);
    expect(container.querySelectorAll(".katex-display mfrac")).toHaveLength(1);
    expect(screen.getByTestId("citation-link-trigger")).toBeInTheDocument();
    expect(normalizeKnowStarMarkdown(normalizeKnowStarMarkdown(md))).toBe(normalizeKnowStarMarkdown(md));
  });

  it("keeps both raw and escaped source labels inside their table cell", () => {
    const md = [
      "| 原理 | 来源 | 条件 |",
      "| --- | --- | --- |",
      "| 向量 | [[cite:ck_1|p.4]] | 非零 |",
      "| 矩阵 | [[cite:ck_1\\|p.4]] | 方阵 |",
    ].join("\n");
    const { container } = render(<DocRenderer content={md} citations={CHUNK_MAP} />);
    expect(extractDocCitationIds(md)).toEqual(["ck_1"]);
    expect(container.querySelector("tbody")).toHaveTextContent("非零");
    expect(container.querySelector("tbody")).toHaveTextContent("方阵");
    expect(screen.getAllByTestId("citation-link-trigger")).toHaveLength(2);
    expect(normalizeKnowStarMarkdown(normalizeKnowStarMarkdown(md))).toBe(normalizeKnowStarMarkdown(md));
  });

  it("keeps source navigation inside an initially hidden self-check answer", () => {
    const md = [
      ":::question",
      "type: short_answer",
      "stem: |",
      "  特征向量可以是零向量吗？",
      "answer: |",
      "  必须非零。",
      "explanation: |",
      "  检查定义 [[cite:ck_1|p.4]]",
      ":::",
    ].join("\n");
    const navigate = vi.fn();
    render(<DocRenderer content={md} citations={CHUNK_MAP} onNavigateCitation={navigate} />);
    expect(screen.queryByText("必须非零。")).toBeNull();
    fireEvent.click(screen.getByRole("button"));
    const source = screen.getByTestId("citation-link-trigger");
    expect(source).not.toHaveAttribute("data-citation-missing");
    fireEvent.click(source);
    expect(navigate).toHaveBeenCalledWith(CHUNK_MAP.ck_1);
  });

  it("lets learners compare a local attempt without revealing or transferring answers between checks", () => {
    const md = [
      ":::question",
      "type: short_answer",
      "difficulty: basic",
      "stem: |",
      "  写出一个反例。",
      "answer: |",
      "  取单位矩阵。",
      "explanation: |",
      "  两个特征值相等。",
      "",
      "  $$",
      "  P=I",
      "  $$",
      ":::",
    ].join("\n");
    const { rerender } = render(<DocRenderer content={md} />);
    const card = screen.getByTestId("question-preview-card");
    expect(card).toHaveTextContent("简答题");
    expect(card).toHaveTextContent("作答仅本次可见，不保存或评分");
    expect(card).not.toHaveTextContent(/basic|short_answer/);
    const box = screen.getByRole("textbox", { name: "我的作答" });
    fireEvent.change(box, { target: { value: "I" } });
    const reveal = screen.getByRole("button", { name: "显示答案与解析" });
    expect(reveal).toHaveAttribute("aria-expanded", "false");
    expect(card).not.toHaveTextContent("取单位矩阵");
    fireEvent.click(reveal);
    expect(reveal).toHaveAttribute("aria-expanded", "true");
    expect(box).toHaveValue("I");
    const panel = screen.getByTestId("question-answer-panel");
    expect(reveal).toHaveAttribute("aria-controls", panel.id);
    expect(panel.querySelector(".katex-display")).not.toBeNull();
    rerender(<DocRenderer content={md.replace("一个反例", "另一个反例")} />);
    expect(screen.queryByTestId("question-answer-panel")).toBeNull();
    expect(screen.getByRole("textbox")).toHaveValue("");
  });

  it("renders GFM tables/tasklists/strikethrough and KaTeX inline/block math", () => {
    const md = [
      "| Term | Formula |",
      "| --- | --- |",
      "| Eigen | $Ax = \\lambda x$ |",
      "",
      "- [x] ~~Old lemma~~ Verified theorem",
      "",
      "$$\\det(A - \\lambda I) = 0$$",
    ].join("\n");

    const { container } = render(<DocRenderer content={md} autoResolveCitations={false} />);
    expect(screen.getByRole("table")).toBeInTheDocument();
    expect(container.querySelector("del")).toHaveTextContent("Old lemma");
    expect(container.querySelector('input[type="checkbox"]')).toBeChecked();
    expect(container.querySelectorAll(".katex").length).toBeGreaterThanOrEqual(2);
  });

  it("renders all 5 GitHub callouts with localized and custom titles plus nested citations", async () => {
    const md = [
      "> [!NOTE]",
      "> Basic note with [[cite:ck_1|p.4]]",
      "",
      "> [!TIP] Pro Tip",
      "> Helpful tip",
      "",
      "> [!IMPORTANT]",
      "> Key theorem",
      "",
      "> [!WARNING]",
      "> Watch out",
      "",
      "> [!CAUTION]",
      "> Dangerous assumption",
    ].join("\n");

    render(<DocRenderer content={md} citations={CHUNK_MAP} />);

    expect(screen.getByTestId("doc-callout-note")).toHaveTextContent("注记");
    expect(screen.getByTestId("doc-callout-tip")).toHaveTextContent("Pro Tip");
    expect(screen.getByTestId("doc-callout-important")).toHaveTextContent("重要");
    expect(screen.getByTestId("doc-callout-warning")).toHaveTextContent("警告");
    expect(screen.getByTestId("doc-callout-caution")).toHaveTextContent("注意");
    expect(screen.getByTestId("citation-link-trigger")).toHaveTextContent("[p.4]");

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(screen.getByTestId("doc-callout-note")).toHaveTextContent("Note");
    expect(screen.getByTestId("doc-callout-caution")).toHaveTextContent("Caution");
  });

  it("renders Mermaid diagrams, syncs .dark theme via MutationObserver, and falls back on error", async () => {
    const md = "```mermaid\ngraph TD;\n  A-->B;\n```";
    render(<DocRenderer content={md} autoResolveCitations={false} />);

    await screen.findByTestId("mermaid-diagram");
    expect(mockMermaidInitialize).toHaveBeenCalledWith(
      expect.objectContaining({
        theme: "default",
        securityLevel: "strict",
        startOnLoad: false,
        htmlLabels: true,
        flowchart: { htmlLabels: true, useMaxWidth: true },
      }),
    );
    expect(mockMermaidRender).toHaveBeenCalledWith(
      expect.any(String),
      "graph TD;\n  A-->B;",
      expect.any(HTMLElement),
    );
    const sandboxEl = mockMermaidRender.mock.calls[0]?.[2] as HTMLElement;
    expect(sandboxEl.getAttribute("data-ks-mermaid-sandbox")).toBe("true");
    expect(sandboxEl.style.position).toBe("fixed");
    expect(sandboxEl.innerHTML).toBe("");

    // Toggle dark class on documentElement -> MutationObserver triggers dark re-render
    // without unmounting or collapsing the mounted diagram back to mermaid-loading
    let resolveDarkRender: ((value: { svg: string }) => void) | null = null;
    mockMermaidRender.mockImplementationOnce(
      () =>
        new Promise<{ svg: string }>((resolve) => {
          resolveDarkRender = resolve;
        }),
    );
    try {
      await act(async () => {
        document.documentElement.classList.add("dark");
      });
      expect(screen.getByTestId("mermaid-diagram")).toBeInTheDocument();
      expect(screen.queryByTestId("mermaid-loading")).toBeNull();
    } finally {
      await act(async () => {
        resolveDarkRender?.({
          svg: '<svg data-testid="mock-mermaid-svg-dark"><text>dark</text></svg>',
        });
      });
    }
    await waitFor(() =>
      expect(mockMermaidInitialize).toHaveBeenCalledWith(
        expect.objectContaining({ theme: "dark" }),
      ),
    );

    // Syntax failure renders graceful error fallback with readable source
    mockMermaidRender.mockRejectedValueOnce(new Error("Parse error on line 1"));
    render(<DocRenderer content={"```mermaid\nbad syntax\n```"} autoResolveCitations={false} />);
    const fallback = await screen.findByTestId("mermaid-error-fallback");
    expect(fallback).toHaveTextContent("Mermaid 图表渲染失败");
    expect(fallback).toHaveTextContent("bad syntax");
  });

  it("preserves literal [[cite:...]] inside code, inline code, and math while resolving outside", async () => {
    const resolveCalls: string[][] = [];
    mockIPC((cmd, args) => {
      if (cmd === "chunks_resolve") {
        const { chunkIds } = args as { chunkIds: string[] };
        resolveCalls.push(chunkIds);
        return chunkIds.includes("ck_1") ? [CHUNK_MAP.ck_1] : [];
      }
      return undefined;
    });

    const md = [
      "Valid cite [[cite:ck_1|p.4]] and missing [[cite:ck_gone|p.99]].",
      "",
      "Inline code `[[cite:fake_inline|p.1]]` and math $x + [[cite:fake_math|p.2]]$.",
      "",
      "```md",
      "[[cite:fake_block|p.3]]",
      "```",
    ].join("\n");

    render(<DocRenderer content={md} />);

    await waitFor(() => expect(resolveCalls.length).toBeGreaterThan(0));
    // Only ck_1 and ck_gone should be sent; fake_* inside code/math must be ignored
    expect(resolveCalls[0]).toEqual(["ck_1", "ck_gone"]);

    const triggers = await screen.findAllByTestId("citation-link-trigger");
    expect(triggers).toHaveLength(2);
    expect(triggers[0]).toHaveTextContent("[p.4]");
    await waitFor(() => expect(triggers[1]).toHaveAttribute("aria-disabled", "true"));
    expect(triggers[0]).not.toHaveAttribute("aria-disabled", "true");
    expect(triggers[0]).not.toHaveAttribute("data-citation-missing");
    fireEvent.mouseEnter(triggers[0]);
    expect(screen.getByTestId("citation-link-tooltip")).toHaveTextContent("Linear Algebra");
    fireEvent.mouseLeave(triggers[0]);

    expect(screen.getByText("[[cite:fake_inline|p.1]]")).toBeInTheDocument();
    expect(screen.getByText("[[cite:fake_block|p.3]]")).toBeInTheDocument();
  });

  it("renders ks-question JSON, :::question YAML/container, and malformed blocks safely", () => {
    const md = [
      "```ks-question",
      JSON.stringify({
        stem: "What is the trace of a 2x2 identity matrix?",
        options: ["A. 0", "B. 1", "C. 2"],
        answer: "C",
        explanation: "tr(I_2) = 1 + 1 = 2.",
        type: "single_choice",
      }),
      "```",
      "",
      ":::question",
      "stem: Is AB always equal to BA?",
      "options:",
      "- Yes",
      "- No",
      "answer: No",
      ":::",
      "",
      "```ks-question",
      "{ malformed json without closing brace",
      "```",
    ].join("\n");

    render(<DocRenderer content={md} autoResolveCitations={false} />);

    const cards = screen.getAllByTestId("question-preview-card");
    expect(cards).toHaveLength(2);
    expect(cards[0]).toHaveTextContent("What is the trace of a 2x2 identity matrix?");
    expect(cards[1]).toHaveTextContent("Is AB always equal to BA?");

    // Toggle answer on first card
    const toggleBtns = screen.getAllByRole("button", { name: "显示答案与解析" });
    fireEvent.click(toggleBtns[0]);
    const panel = screen.getByTestId("question-answer-panel");
    expect(panel.querySelector("msub")?.textContent).toBe("I2");
    expect(panel.querySelector("annotation")?.textContent).toBe("I_2");
    expect(panel).toHaveTextContent(/tr\(I.+\) = 1 \+ 1 = 2\./);

    // Malformed card renders graceful fallback
    const fallback = screen.getByTestId("question-preview-fallback");
    expect(fallback).toHaveTextContent("题目数据格式异常");
    expect(fallback).toHaveTextContent("{ malformed json without closing brace");
  });

  it("does not let unclosed :::question swallow following prose or subsequent valid :::question blocks", () => {
    const md = [
      ":::question",
      "stem: Unclosed question",
      "",
      "Normal paragraph that MUST NOT be swallowed.",
      "",
      "## Section Heading",
      "",
      ":::question",
      "stem: Valid second question",
      "options:",
      "- Option A",
      "- Option B",
      "answer: A",
      ":::",
    ].join("\n");

    const { container } = render(<DocRenderer content={md} autoResolveCitations={false} />);
    expect(container).toHaveTextContent("Normal paragraph that MUST NOT be swallowed.");
    expect(screen.getByRole("heading", { name: "Section Heading" })).toBeInTheDocument();
    const cards = screen.getAllByTestId("question-preview-card");
    expect(cards).toHaveLength(1);
    expect(cards[0]).toHaveTextContent("Valid second question");
    expect(screen.queryByTestId("question-preview-fallback")).not.toBeInTheDocument();
  });

  it("resets resolving state when autoResolveCitations flips to false mid-flight", async () => {
    const deferred: { resolve: ((v: ResolvedChunk[]) => void) | null } = { resolve: null };
    mockIPC((cmd) => {
      if (cmd === "chunks_resolve") {
        return new Promise<ResolvedChunk[]>((resolve) => {
          deferred.resolve = resolve;
        });
      }
      return undefined;
    });

    const { rerender } = render(
      <DocRenderer content="Missing [[cite:ck_unknown|p.9]]" autoResolveCitations />,
    );

    const trigger = await screen.findByTestId("citation-link-trigger");
    fireEvent.mouseEnter(trigger);
    await waitFor(() =>
      expect(screen.getByTestId("citation-link-tooltip")).toHaveTextContent("正在解析引用来源"),
    );

    rerender(<DocRenderer content="Missing [[cite:ck_unknown|p.9]]" autoResolveCitations={false} />);

    await waitFor(() =>
      expect(screen.getByTestId("citation-link-tooltip")).toHaveTextContent(
        "引用来源不可用或对应资料已被删除",
      ),
    );
    expect(trigger).toHaveAttribute("aria-disabled", "true");
    await act(async () => {
      deferred.resolve?.([]);
    });
  });

  it("ignores HTML blocks and 4-space indented code, handles currency $, empty pipe [[cite:ck_2|]], and bold callout titles", () => {
    const md = [
      "<div>[[cite:fake_html_block|p.1]]</div>",
      "",
      "    [[cite:fake_indented_code|p.1]]",
      "",
      "Price is $50; see [[cite:ck_1|p.4]].",
      "",
      "It costs $100 and see [[cite:ck_2|]] too.",
      "",
      "> [!TIP] **Pro** Tip",
      "> Body line here",
    ].join("\n");

    expect(extractDocCitationIds(md)).toEqual(["ck_1", "ck_2"]);

    render(
      <DocRenderer
        content={md}
        autoResolveCitations={false}
        citations={{
          ...CHUNK_MAP,
          ck_2: {
            ...CHUNK_MAP.ck_1,
            chunkId: "ck_2",
            pageStart: 12,
            pageEnd: 12,
          },
        }}
      />,
    );

    const triggers = screen.getAllByTestId("citation-link-trigger");
    expect(triggers).toHaveLength(2);
    expect(triggers[0]).toHaveTextContent("[p.4]");
    expect(triggers[1]).toHaveTextContent("[第 12 页]");

    const tip = screen.getByTestId("doc-callout-tip");
    expect(tip).toHaveTextContent("Pro Tip");
    expect(tip).toHaveTextContent("Body line here");
  });

  it("serializes concurrent mixed-theme Mermaid initialize and render calls", async () => {
    const events: string[] = [];
    let currentTheme = "";
    mockMermaidInitialize.mockImplementation((opts: { theme: string }) => {
      currentTheme = opts.theme;
      events.push(`init:${opts.theme}`);
    });
    mockMermaidRender.mockImplementation(async (_id: string, code: string) => {
      const themeAtStart = currentTheme;
      await new Promise((r) => setTimeout(r, 15));
      events.push(`render:${themeAtStart}->${currentTheme}:${code}`);
      return { svg: `<svg data-theme="${currentTheme}">${code}</svg>` };
    });

    render(
      <>
        <DocRenderer content={"```mermaid\ngraph LR; A-->B;\n```"} theme="light" autoResolveCitations={false} />
        <DocRenderer content={"```mermaid\ngraph TD; C-->D;\n```"} theme="dark" autoResolveCitations={false} />
      </>,
    );

    await waitFor(() => expect(screen.getAllByTestId("mermaid-diagram")).toHaveLength(2));
    expect(events).toEqual([
      "init:default",
      "render:default->default:graph LR; A-->B;",
      "init:dark",
      "render:dark->dark:graph TD; C-->D;",
    ]);
  });

  it("handles :::question directives with # comments, inline YAML arrays, multiline block scalars, nested fences, blockquote wrapping, 4-backtick fences, and citation edge cases", () => {
    const md = [
      ":::question",
      "stem: What is 2 + 2?",
      "",
      "# YAML comment after blank line",
      'options: ["Alpha", "Beta", "Gamma"]',
      'answer: "Beta" # trailing comment',
      ":::",
      "",
      ":::question",
      "stem: |",
      "  Consider the following code:",
      "  ```python",
      '  print(":::")',
      "  ```",
      "  What happens?",
      'options: ["Prints :::", "SyntaxError"]',
      'answer: "Prints :::"',
      ":::",
      "",
      "> :::question",
      "> stem: >",
      ">   Folded line one",
      ">   folded line two",
      '> options: ["Yes", "No"]',
      '> answer: "Yes"',
      "> :::",
      "",
      "````markdown",
      ":::question",
      "stem: Literal inside 4-backtick fence",
      ":::",
      "[[cite:fake_4tick|p.1]]",
      "````",
      "",
      "Inline `[[cite:fake_inline|p.2]]` and empty [[cite:]] stay literal; real [[cite:ck_1|p.5]] resolves.",
    ].join("\n");

    expect(extractDocCitationIds(md)).toEqual(["ck_1"]);

    render(<DocRenderer content={md} autoResolveCitations={false} citations={CHUNK_MAP} />);

    expect(screen.queryByTestId("question-preview-fallback")).not.toBeInTheDocument();
    const cards = screen.getAllByTestId("question-preview-card");
    expect(cards).toHaveLength(3);

    expect(cards[0]).toHaveTextContent("What is 2 + 2?");
    expect(cards[0]).toHaveTextContent("Alpha");
    expect(cards[0]).toHaveTextContent("Beta");
    expect(cards[0]).toHaveTextContent("Gamma");

    expect(cards[1]).toHaveTextContent("Consider the following code:");
    expect(cards[1]).toHaveTextContent('print(":::")');
    expect(cards[1]).toHaveTextContent("Prints :::");
    expect(cards[1]).toHaveTextContent("SyntaxError");

    expect(cards[2]).toHaveTextContent("Folded line one folded line two");
    expect(cards[2]).toHaveTextContent("Yes");
    expect(cards[2]).toHaveTextContent("No");

    const triggers = screen.getAllByTestId("citation-link-trigger");
    expect(triggers).toHaveLength(1);
    expect(triggers[0]).toHaveTextContent("[p.5]");
    expect(screen.getByText(/empty \[\[cite:\]\] stay literal/)).toBeInTheDocument();
  });

  it("normalizes \\(...\\) and \\[...\\] LaTeX delimiters, rescues \\left[[cite:...]\\right] wrappers, and labels bare Mermaid fences", async () => {
    const md = [
      "Inline \\(N=2^M\\) and rescued $\\left[[cite:ck_1|p.4]\\right]$.",
      "",
      "\\[",
      "X(k) = \\sum_{n=0}^{N-1} x(n) W_N^{nk}",
      "\\]",
      "",
      "```",
      "flowchart TD",
      "A --> B",
      "```",
    ].join("\n");

    expect(extractDocCitationIds(md)).toEqual(["ck_1"]);
    const { container } = render(
      <DocRenderer content={md} autoResolveCitations={false} citations={CHUNK_MAP} />,
    );

    expect(container.querySelectorAll(".katex").length).toBeGreaterThanOrEqual(2);
    expect(container.querySelector(".katex-display")).not.toBeNull();
    expect(screen.getByTestId("citation-link-trigger")).toHaveTextContent("[p.4]");
    expect(await screen.findByTestId("mermaid-diagram")).toBeInTheDocument();
  });

  it("repairs JSON LaTeX control chars while keeping \\not, \\nothing, and \\r\\n safe", () => {
    const raw =
      "Line 1\r\n" +
      "Fraction $\x0crac{1}{2}$, beta $\x08eta$, product $a\times b$, right $\righ\tt$ -> $\right$, " +
      "rho $\rho$, text $\text{ok}$, and literal \\not \\nothing \\\\nothing.";
    const repaired = repairJsonLatexControlChars(raw);
    expect(repaired).toContain("Line 1\r\n");
    expect(repaired).toContain("$\\frac{1}{2}$");
    expect(repaired).toContain("$\\beta$");
    expect(repaired).toContain("$a\\times b$");
    expect(repaired).toContain("$\\rho$");
    expect(repaired).toContain("$\\text{ok}$");
    expect(repaired).toContain("\\not \\nothing \\\\nothing");

    // normalizeKnowStarMarkdown runs repair BEFORE delimiter fast-path check
    const normNoDelims = normalizeKnowStarMarkdown("Simple $\x0crac{3}{4}$ and \\not x");
    expect(normNoDelims).toBe("Simple $\\frac{3}{4}$ and \\not x");
  });

  it("normalizes list-indented \\[...\\] and rescues standalone $[[cite:...]]$ without touching mixed math", () => {
    const md = [
      "- \\[",
      "  a^2 + b^2 = c^2",
      "  \\]",
      "",
      "1. \\[",
      "   E = mc^2",
      "   \\]",
      "",
      "> - \\[",
      ">   y = mx + b",
      ">   \\]",
      "",
      "- \\[ z = 1 \\]",
      "",
      "Standalone $[[cite:ck_1|p.4]]$ and bare $[[cite:ck_1]]$ rescued;",
      "keep $x + [[cite:fake_math|p.2]]$, $[[cite:a|1]] + [[cite:b|2]]$, and $[[cite:]]$.",
    ].join("\n");

    const norm = normalizeKnowStarMarkdown(md);
    expect(norm).toContain("- $$\n  a^2 + b^2 = c^2\n  $$");
    expect(norm).toContain("1. $$\n   E = mc^2\n   $$");
    expect(norm).toContain("> - $$\n>   y = mx + b\n>   $$");
    expect(norm).toContain("- $$z = 1$$");
    expect(norm).toContain("Standalone [[cite:ck_1|p.4]] and bare [[cite:ck_1]] rescued;");
    expect(norm).toContain("$x + [[cite:fake_math|p.2]]$");
    expect(norm).toContain("$[[cite:a|1]] + [[cite:b|2]]$");
    expect(norm).toContain("$[[cite:]]$");

    expect(extractDocCitationIds(md)).toEqual(["ck_1"]);
    const { container } = render(
      <DocRenderer content={md} autoResolveCitations={false} citations={CHUNK_MAP} />,
    );
    expect(container.querySelectorAll(".katex-display").length).toBeGreaterThanOrEqual(3);
    expect(container.querySelectorAll(".katex").length).toBeGreaterThanOrEqual(4);
    expect(screen.getAllByTestId("citation-link-trigger")).toHaveLength(2);
  });

  it("extracts citation IDs via remarkKnowStarCitations onExtractIds callback during single-pass render", async () => {
    const seenIds: string[][] = [];
    const plugin = remarkKnowStarCitations({
      onExtractIds: (ids) => seenIds.push(ids),
    });
    plugin({
      type: "root",
      children: [
        {
          type: "paragraph",
          children: [{ type: "text", value: "Ref [[cite:ck_1|p.4]] and [[cite:ck_1|p.4]] and [[cite:ck_2|p.8]]" }],
        },
      ],
    });
    expect(seenIds).toEqual([["ck_1", "ck_2"]]);

    let resolveCalls = 0;
    mockIPC((cmd) => {
      if (cmd === "chunks_resolve") {
        resolveCalls += 1;
        return [CHUNK_MAP.ck_1];
      }
      return undefined;
    });

    render(<DocRenderer content="Single pass [[cite:ck_1|p.4]]" />);
    const trigger = await screen.findByTestId("citation-link-trigger");
    await waitFor(() => expect(trigger).not.toHaveAttribute("aria-disabled", "true"));
    expect(resolveCalls).toBe(1);
    fireEvent.mouseEnter(trigger);
    expect(screen.getByTestId("citation-link-tooltip")).toHaveTextContent("Linear Algebra");
  });

  it("preserves closing-line math operators, lazy-continuation list indent, and fence boundaries in \\[...\\]", () => {
    expect(normalizeKnowStarMarkdown("- \\[\n  a = b\n  + c \\]")).toBe(
      "- $$\n  a = b\n  + c\n  $$",
    );
    expect(normalizeKnowStarMarkdown("- \\[\n  a = b\n  - c \\]")).toBe(
      "- $$\n  a = b\n  - c\n  $$",
    );
    expect(normalizeKnowStarMarkdown("1. \\[\n   a = b\n   + 1.5 \\]")).toBe(
      "1. $$\n   a = b\n   + 1.5\n   $$",
    );
    expect(normalizeKnowStarMarkdown("> - \\[\n>   a = b\n> - c \\]")).toBe(
      "> - $$\n>   a = b\n>   - c\n>   $$",
    );

    // Unclosed \[ must stop lookahead at fenced code block boundaries, and \[ inside fences stays literal
    const unclosedBeforeFence = "- \\[\n  x = 1\n\n```tex\n\\]\n```";
    expect(normalizeKnowStarMarkdown(unclosedBeforeFence)).toBe(unclosedBeforeFence);

    const unclosedBeforeTilde = "\\[\n  x = 1\n\n~~~tex\n\\]\n~~~";
    expect(normalizeKnowStarMarkdown(unclosedBeforeTilde)).toBe(unclosedBeforeTilde);

    const mathInsideFence = "```tex\n\\[\nx = 1\n\\]\n```";
    expect(normalizeKnowStarMarkdown(mathInsideFence)).toBe(mathInsideFence);

    // Lazy-continuation middle line in list-indented \[...\] renders into a single .katex-display inside <li>
    const lazyListMath = "- \\[\na^2 + b^2 = c^2\n\\]";
    expect(normalizeKnowStarMarkdown(lazyListMath)).toBe("- $$\n  a^2 + b^2 = c^2\n  $$");
    expect(normalizeKnowStarMarkdown("1. \\[\nE = mc^2\n\\]")).toBe(
      "1. $$\n   E = mc^2\n   $$",
    );
    expect(normalizeKnowStarMarkdown("> - \\[\n> y = mx + b\n> \\]")).toBe(
      "> - $$\n>   y = mx + b\n>   $$",
    );
    // Already-indented middle lines must not have indentation doubled
    expect(normalizeKnowStarMarkdown("- \\[\n  a^2 + b^2 = c^2\n  \\]")).toBe(
      "- $$\n  a^2 + b^2 = c^2\n  $$",
    );

    const { container } = render(
      <DocRenderer content={lazyListMath} autoResolveCitations={false} />,
    );
    const displays = container.querySelectorAll("li .katex-display");
    expect(displays).toHaveLength(1);
    expect(container.querySelectorAll(".katex-display")).toHaveLength(1);
    expect(container.querySelector("p")).toBeNull();
  });

  it("protects fenced and tab-indented code blocks from repairJsonLatexControlChars", () => {
    const tabBlock = "Text:\n\n\tlet x = 1\n\tand y = 2\n\tto_do()\n\ttext_val = 3";
    expect(repairJsonLatexControlChars(tabBlock)).toBe(tabBlock);
    expect(normalizeKnowStarMarkdown(tabBlock)).toBe(tabBlock);

    // Even without a preceding blank line, line-leading tabs are never rewritten
    const leadingTabNoBlank = "Text:\n\tand y = 2\n\tto_do()\n\ttext_val = 3";
    expect(repairJsonLatexControlChars(leadingTabNoBlank)).toBe(leadingTabNoBlank);

    // Fenced code blocks (``` and ~~~) protect \t, \x0c, \x08, \r while surrounding math still repairs
    const mixed = [
      "Prose $\x0crac{1}{2}$, $\x08eta$, $a\times b$, $\text{ok}$, $x\to y$, $\rho$, $\right$ and \\not \\nothing \\\\nothing.",
      "",
      "```python",
      "\tlet x = 1",
      "\tand y = 2",
      "\tbad = \"\x0crac\"",
      "```",
      "",
      "~~~sh",
      "\tand z = 3",
      "~~~",
    ].join("\n");

    const repaired = repairJsonLatexControlChars(mixed);
    expect(repaired).toContain(
      "Prose $\\frac{1}{2}$, $\\beta$, $a\\times b$, $\\text{ok}$, $x\\to y$, $\\rho$, $\\right$ and \\not \\nothing \\\\nothing.",
    );
    expect(repaired).toContain("```python\n\tlet x = 1\n\tand y = 2\n\tbad = \"\x0crac\"\n```");
    expect(repaired).toContain("~~~sh\n\tand z = 3\n~~~");
  });

  it("stabilizes useErrorText callback reference across re-renders and updates on language switch", async () => {
    const { result, rerender } = renderHook(() => useErrorText());
    const firstRef = result.current;
    rerender();
    expect(result.current).toBe(firstRef);
    expect(result.current({ code: "unknown", message: "boom" })).toBe("未知错误：boom");

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(result.current({ code: "unknown", message: "boom" })).toBe("Unknown error: boom");
  });

  it("opens http(s) links via opener, preserves #anchors, neutralizes javascript: links, and blocks external tracking images", async () => {
    const openedUrls: string[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "plugin:opener|open_url") {
        openedUrls.push(String((args as { url: string }).url));
        return undefined;
      }
      return undefined;
    });

    expect(isAllowedDocImageSrc("data:image/png;base64,iVBORw0KGgo=")).toBe(true);
    expect(isAllowedDocImageSrc("blob:http://localhost/abc")).toBe(true);
    expect(isAllowedDocImageSrc("ks-media://localhost/local/wp1")).toBe(true);
    expect(isAllowedDocImageSrc("asset://localhost/fig.png")).toBe(true);
    expect(isAllowedDocImageSrc("http://asset.localhost/fig.png")).toBe(true);
    expect(isAllowedDocImageSrc("https://asset.localhost/fig.png")).toBe(true);
    expect(isAllowedDocImageSrc("https://tracker.evil.example/pixel.png")).toBe(false);
    expect(isAllowedDocImageSrc("//tracker.evil.example/pixel.png")).toBe(false);

    const md = [
      "[Course](https://example.org/course)",
      "[Jump](#sec-target)",
      "[XSS](javascript:alert(1))",
      "![External Fig](https://tracker.evil.example/pixel.png)",
      "![Inline Data](data:image/png;base64,iVBORw0KGgo=)",
    ].join("\n\n");

    const { container } = render(
      <div>
        <div id="sec-target">Target Heading</div>
        <DocRenderer content={md} autoResolveCitations={false} />
      </div>,
    );

    const extLink = screen.getByTestId("doc-external-link");
    const clickEv = new MouseEvent("click", { bubbles: true, cancelable: true });
    extLink.dispatchEvent(clickEv);
    expect(clickEv.defaultPrevented).toBe(true);
    await waitFor(() => expect(openedUrls).toEqual(["https://example.org/course"]));

    const unsafe = screen.getByTestId("doc-unsafe-link");
    expect(unsafe.tagName.toLowerCase()).toBe("span");
    expect(unsafe).not.toHaveAttribute("href");

    // External image degraded to safe link; only the data:image/ renders an <img>
    const imgs = container.querySelectorAll("img");
    expect(imgs).toHaveLength(1);
    expect(imgs[0].getAttribute("src")).toContain("data:image/png");

    const blockedImg = screen.getByTestId("doc-blocked-external-image");
    fireEvent.click(blockedImg);
    await waitFor(() =>
      expect(openedUrls).toContain("https://tracker.evil.example/pixel.png"),
    );
  });

  it("debounces streaming chunksResolve by 120ms with sorted deduplicated chunkIds, caps :::question recursion, and cleans orphan Mermaid DOM nodes", async () => {
    const resolveCalls: string[][] = [];
    mockIPC((cmd, args) => {
      if (cmd === "chunks_resolve") {
        resolveCalls.push((args as { chunkIds: string[] }).chunkIds);
        return [CHUNK_MAP.ck_1];
      }
      return undefined;
    });

    const { rerender } = render(<DocRenderer content="Stream [[cite:ck_2|p.2]]" />);
    rerender(<DocRenderer content="Stream [[cite:ck_2|p.2]] more text" />);
    rerender(
      <DocRenderer content="Stream [[cite:ck_2|p.2]] more [[cite:ck_1|p.4]] and [[cite:ck_2|p.2]]" />,
    );

    await waitFor(() => expect(resolveCalls).toHaveLength(1));
    expect(resolveCalls[0]).toEqual(["ck_1", "ck_2"]);

    // Deeply nested :::question inside :::question stops recursing at depth >= 2
    const deepNestedQuestion = [
      ":::question",
      JSON.stringify({
        stem: "Level 1\n\n:::question\n{\"stem\":\"Level 2\\n\\n:::question\\n{\\\"stem\\\":\\\"Level 3\\\"}\\n:::\"}\n:::",
        options: ["A"],
      }),
      ":::",
    ].join("\n");
    render(<DocRenderer content={deepNestedQuestion} autoResolveCitations={false} />);
    const cards = screen.getAllByTestId("question-preview-card");
    expect(cards.length).toBeLessThanOrEqual(2);

    // Mermaid error cleans up orphan temporary DOM nodes appended before rejection
    mockMermaidRender.mockImplementationOnce(async (id: string) => {
      const orphanWrapper = document.createElement("div");
      orphanWrapper.id = `d${id}`;
      const orphanSvg = document.createElement("svg");
      orphanSvg.id = id;
      document.body.appendChild(orphanWrapper);
      document.body.appendChild(orphanSvg);
      throw new Error("Broken mermaid syntax");
    });

    render(<DocRenderer content={"```mermaid\nINVALID\n```"} autoResolveCitations={false} />);
    await screen.findByTestId("mermaid-error-fallback");
    expect(document.querySelector('[id^="ks_mermaid_"]')).toBeNull();
    expect(document.querySelector('[id^="dks_mermaid_"]')).toBeNull();
  });

  it("auto-closes dangling $$ before headings and escapes obvious currency $ without breaking real KaTeX math", () => {
    const brokenMd = [
      "$$",
      "a^2 + b^2 = c^2",
      "## 第二章 价格与公式",
      "",
      "预算从 $100美元 或 $50 美元 降到 $0.14/百万 token（$0.14 /百万 token，约 $20 USD），且核心定理 $E = mc^2$ 仍正常渲染。",
    ].join("\n");

    const normalized = normalizeKnowStarMarkdown(brokenMd);
    expect(normalized).toContain("a^2 + b^2 = c^2\n$$\n## 第二章 价格与公式");
    expect(normalized).toContain("\\$100美元");
    expect(normalized).toContain("\\$50 美元");
    expect(normalized).toContain("\\$0.14/百万");
    expect(normalized).toContain("\\$0.14 /百万");
    expect(normalized).toContain("\\$20 USD");
    expect(normalized).toContain("$E = mc^2$");

    const { container } = render(<DocRenderer content={brokenMd} autoResolveCitations={false} />);
    const heading = container.querySelector("h2");
    expect(heading).not.toBeNull();
    expect(heading?.textContent).toContain("第二章 价格与公式");
    expect(container.querySelectorAll(".katex-display")).toHaveLength(1);
    expect(container.querySelectorAll(".katex").length).toBeGreaterThanOrEqual(2);
  });

  it("renders live Chebyshev non-standalone $$ display math with trailing prose, inline math, citation, callout, table, and h3 without katex-error (R8-01)", () => {
    const chebyshevMd = [
      "$$",
      "P\\{|X-\\mu|<\\varepsilon\\}\\ge 1-\\frac{\\sigma^2}{\\varepsilon^2} $$ 证明思路是利用切比雪夫不等式的变形 $P\\{|X-\\mu|\\ge\\varepsilon\\}\\le\\frac{\\sigma^2}{\\varepsilon^2}$，结合对立事件概率关系 $P(A)=1-P(\\bar{A})$ 直接导出 [[cite:ck_1|p.42]]。",
      "",
      "> [!IMPORTANT] 核心结论",
      "> 内容",
      "",
      "| 分布 | 方差 |",
      "| --- | --- |",
      "| 均匀 | 1 |",
      "",
      "### 下一节",
    ].join("\n");

    expect(extractDocCitationIds(chebyshevMd)).toEqual(["ck_1"]);
    const { container } = render(
      <DocRenderer content={chebyshevMd} autoResolveCitations={false} citations={CHUNK_MAP} />,
    );

    expect(container.querySelectorAll(".katex-error")).toHaveLength(0);
    expect(container.querySelectorAll(".katex-display")).toHaveLength(1);
    expect(container.querySelectorAll(".katex").length).toBeGreaterThanOrEqual(3);
    expect(screen.getByTestId("citation-link-trigger")).toHaveTextContent("[p.42]");
    const callout = screen.getByTestId("doc-callout-important");
    expect(callout).toHaveTextContent("核心结论");
    expect(callout).toHaveTextContent("内容");
    expect(screen.getByRole("table")).toHaveTextContent("均匀");
    expect(screen.getByRole("heading", { level: 3, name: "下一节" })).toBeInTheDocument();
  });

  it("prevents parity inversion across $$ a = b\\n$$, repairs asymmetric inline math, bounds unclosed $$, and preserves code blocks (R8-01..03)", () => {
    const doc = [
      "$$ a = b",
      "$$",
      "",
      "$$",
      "P\\{|X-\\mu|<\\varepsilon\\}\\ge 1-\\frac{\\sigma^2}{\\varepsilon^2} $$ 紧接正文 [[cite:ck_1|p.4]]。",
      "",
      "$$ c = d",
      "+ e $$",
      "",
      "$$",
      "x_1 + x_2 = 1",
      "$$ [[cite:ck_1|p.5]]",
      "",
      "$$ E = mc^2 $$ [[cite:ck_1|p.6]]",
      "",
      "$$",
      "a^2 + b^2 = c^2",
      "",
      "下一段正文不受未闭合公式吞噬。",
      "",
      "非对称行内 $x = 1$$ 之后 $y = 2$ 以及 $$u = 3$ 之后 $v = 4$。",
      "",
      "```tex",
      "$$",
      "P $$ text",
      "```",
    ].join("\n");

    const norm = normalizeKnowStarMarkdown(doc);
    expect(norm).toContain("```tex\n$$\nP $$ text\n```");
    expect(norm).toContain("非对称行内 $x = 1$ 之后 $y = 2$ 以及 $u = 3$ 之后 $v = 4$。");
    expect(norm).toContain("$$\na^2 + b^2 = c^2\n$$\n\n下一段正文不受未闭合公式吞噬。");

    const { container } = render(
      <DocRenderer content={doc} autoResolveCitations={false} citations={CHUNK_MAP} />,
    );

    expect(container.querySelectorAll(".katex-error")).toHaveLength(0);
    expect(container.querySelectorAll(".katex-display")).toHaveLength(6);
    expect(container).toHaveTextContent("下一段正文不受未闭合公式吞噬。");
    expect(screen.getAllByTestId("citation-link-trigger")).toHaveLength(3);
    expect(container.querySelector("pre code")).toHaveTextContent("P $$ text");
  });
});

it("keeps distant review pages out of layout while preserving headings, question order, page math and print", async () => {
  const observe = vi.fn();
  let receive: IntersectionObserverCallback | undefined;
  class Observer {
    constructor(callback: IntersectionObserverCallback) { receive = callback; }
    observe = observe;
    disconnect = vi.fn();
    unobserve = vi.fn();
  }
  vi.stubGlobal("IntersectionObserver", Observer);
  const review = { artifactId: "large", meta: decodeReviewMeta(reviewArtifact), navigatePage: vi.fn() };
  const guide = vi.spyOn(api, "reviewGuideState").mockResolvedValue([]);
  const pageLookup = vi.spyOn(api, "reviewSourceList").mockResolvedValue([]);
  const item = ':::question\n{"type":"mcq","cardKey":"a","stem":"$Q_0^2$","options":["A","B"]}\n:::';
  try {
    const text = Array.from({ length: 120 }, (_, n) => [
      n === 88 ? "## 例题 $x_i^2$" : "",
      "请核对该页的连接和时序条件。".repeat(50) + " $V_0^n$",
      ':::review-source\n{"keys":["alpha-8"]}\n:::',
      n === 88 ? item : "",
    ].filter(Boolean).join("\n\n")).join("\n\n");
    const { container } = renderWithProviders(<DocRenderer content={text} review={review} interactiveTasks />);
    const pages = container.querySelectorAll<HTMLElement>("[data-study-page]");
    expect(pages).toHaveLength(120);
    expect(container.querySelector(".ks-prose > h2 msubsup")).not.toBeNull();
    expect(container.querySelector(".ks-prose > [data-study-question] msubsup")).not.toBeNull();
    expect(pages[119].querySelector("msubsup")).toBeNull();
    expect(observe).toHaveBeenCalledWith(pages[119]);
    const rect = pages[119].getBoundingClientRect();
    receive!([{
      target: pages[119], isIntersecting: true, intersectionRatio: 1, time: 0,
      boundingClientRect: rect, intersectionRect: rect, rootBounds: null,
    }], {} as IntersectionObserver);
    expect(pages[119].querySelector("msubsup")).not.toBeNull();
    expect(pages[118].querySelector("msubsup")).toBeNull();
    window.dispatchEvent(new Event("beforeprint"));
    expect(container.querySelectorAll("[data-study-page] msubsup")).toHaveLength(120);
    expect(container.querySelectorAll("[data-ks-formula]:empty")).toHaveLength(0);
    expect(container.querySelectorAll("[data-testid='review-original']")).toHaveLength(120);
    await waitFor(() => expect(guide).toHaveBeenCalledOnce());
  } finally {
    pageLookup.mockRestore();
    guide.mockRestore();
    vi.unstubAllGlobals();
  }
});

it("binds only unique top-level question containers and ignores model answers, foreign IDs and unmapped cards", async () => {
  const review = {
    artifactId: "guide",
    meta: decodeReviewMeta(reviewArtifact),
    navigatePage: vi.fn(),
  };
  const raw = {
    type: "short_answer",
    difficulty: "basic",
    options: [],
    cardKey: "key-3",
    stem: "Problem",
  };
  const block = (extra: Record<string, string>) =>
    ":::question\n" + JSON.stringify({ ...raw, ...extra }) + "\n:::";
  const keys = ["key-3", "wrong", "duplicate", "quoted", "example", "hidden"];
  const read = vi
    .spyOn(api, "reviewGuideState")
    .mockResolvedValue(
      decodeGuideCards(
        keys.map((cardKey) => ({ ...cards.cards[0], cardKey, questionId: "allowed-" + cardKey })),
      ),
    );
  const send = vi
    .spyOn(api, "reviewAttemptEvent")
    .mockRejectedValue({ code: "review_request_conflict" });
  try {
    const content = [
      block({}),
      block({
        cardKey: "wrong",
        questionId: "untrusted",
        answer: "Hidden answer",
        explanation: "Hidden text",
      }),
      block({ cardKey: "unmapped", stem: "Old preview" }),
      block({ cardKey: "malformed", stem: "", answer: "Hidden raw answer" }),
      block({ cardKey: "duplicate" }),
      block({ cardKey: "duplicate" }),
      "> " + block({ cardKey: "quoted" }).replaceAll("\n", "\n> "),
      "~~~ks-question\n" + JSON.stringify({ ...raw, cardKey: "example" }) + "\n~~~",
    ].join("\n\n");
    renderWithProviders(<DocRenderer content={content} review={review} />);
    fireEvent.click(await screen.findByTestId("guide-read-1"));
    expect(screen.getAllByTestId(/^guide-read-/)).toHaveLength(1);
    expect(send).toHaveBeenCalledWith(
      expect.objectContaining({
        artifactId: "guide",
        cardKey: "key-3",
        questionId: "allowed-key-3",
      }),
    );
    expect(screen.queryByText(i18n.t("doc.question.showAnswer"))).toBeNull();
    expect(screen.getByText("Old preview")).toBeVisible();
    expect(
      screen.queryByText(/Hidden answer|Hidden text|Hidden raw answer|allowed-hidden/),
    ).toBeNull();
    await screen.findByRole("alert");
  } finally {
    read.mockRestore();
    send.mockRestore();
  }
});

it("keeps review instructions inert in unsupported hosts and code, nested answers, or malformed containers", () => {
  const raw = ':::review-source\n{"keys":["alpha-8"]}\n:::';
  const review = {
    artifactId: "doc",
    meta: decodeReviewMeta(reviewArtifact),
    navigatePage: vi.fn(),
  };
  const { rerender } = render(<DocRenderer content={raw} />);
  expect(screen.queryByTestId("review-source")).toBeNull();
  for (const text of [
    "```ks-review-source\n" + raw + "\n```",
    "    " + raw.replaceAll("\n", "\n    "),
    "> " + raw.replaceAll("\n", "\n> "),
    ":::question\n" + JSON.stringify({ stem: "q", answer: raw }) + "\n:::",
    ":::question\n\n" + raw + "\n\n:::",
    ":::answer\n\n" + raw + "\n\n:::",
    ...[
      "[]",
      '{"keys":[]}',
      '{"keys":[42]}',
      '{"keys":["alpha-8","unknown"]}',
      '{"keys":["alpha-8"],"url":"file://x"}',
    ].map((body) => ":::review-source\n" + body + "\n:::"),
  ]) {
    rerender(<DocRenderer content={text} review={review} />);
    expect(screen.queryByTestId("review-source")).toBeNull();
  }
  rerender(<DocRenderer content={raw} depth={1} review={review} />);
  expect(screen.queryByTestId("review-source")).toBeNull();
});
