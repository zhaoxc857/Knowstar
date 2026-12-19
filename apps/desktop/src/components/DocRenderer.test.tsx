import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { useErrorText } from "@/lib/errors";
import type { ResolvedChunk } from "@/lib/ipc";
import { DocRenderer, isAllowedDocImageSrc } from "./DocRenderer";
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
    expect(screen.getByTestId("question-answer-panel")).toHaveTextContent("tr(I_2) = 1 + 1 = 2.");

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
      "[Paper](https://arxiv.org/abs/1706.03762)",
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
    await waitFor(() => expect(openedUrls).toEqual(["https://arxiv.org/abs/1706.03762"]));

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
