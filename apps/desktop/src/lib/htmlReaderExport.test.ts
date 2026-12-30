import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";

const READER_JS_PATH = resolve(
  process.cwd(),
  "src-tauri/assets/html/reader.js",
);

function mountInteractiveShell(articleHtml: string) {
  document.documentElement.lang = "zh-CN";
  document.body.innerHTML = `
    <div id="ks-progress-track"><div id="ks-progress-bar"></div></div>
    <header class="ks-topbar">
      <button type="button" id="ks-sidebar-toggle"></button>
      <span id="ks-stats-pill" class="is-hidden"></span>
      <span id="ks-checklist-pill" class="is-hidden"></span>
      <input id="ks-search-input" type="search" />
      <span id="ks-search-count"></span>
      <button type="button" id="ks-search-prev" disabled></button>
      <button type="button" id="ks-search-next" disabled></button>
      <button type="button" id="ks-theme-cycle-btn"></button>
      <button type="button" id="ks-settings-btn" aria-expanded="false"></button>
      <div id="ks-settings-popover">
        <button type="button" data-set-theme="light"></button>
        <button type="button" data-set-theme="sepia"></button>
        <button type="button" data-set-theme="dark"></button>
        <span id="ks-fontsize-val">16px</span>
        <button type="button" id="ks-font-dec"></button>
        <button type="button" id="ks-font-reset"></button>
        <button type="button" id="ks-font-inc"></button>
        <button type="button" data-set-font="sans"></button>
        <button type="button" data-set-font="serif"></button>
        <button type="button" data-set-width="compact"></button>
        <button type="button" data-set-width="standard"></button>
        <button type="button" data-set-width="wide"></button>
      </div>
      <button type="button" id="ks-focus-btn" aria-pressed="false"></button>
      <button type="button" id="ks-print-btn"></button>
    </header>
    <aside id="ks-sidebar">
      <button type="button" id="ks-expand-all"></button>
      <button type="button" id="ks-collapse-all"></button>
      <ul id="ks-toc-list"></ul>
    </aside>
    <div id="ks-sidebar-backdrop"></div>
    <main><article id="ks-article">${articleHtml}</article></main>
    <div id="ks-cite-popover"></div>
    <div id="ks-lightbox">
      <span id="ks-lightbox-title"></span>
      <span id="ks-lightbox-zoom"></span>
      <button type="button" id="ks-lb-zoom-out"></button>
      <button type="button" id="ks-lb-zoom-in"></button>
      <button type="button" id="ks-lb-reset"></button>
      <button type="button" id="ks-lb-close"></button>
      <div id="ks-lightbox-canvas"><div id="ks-lightbox-stage"></div></div>
    </div>
    <button type="button" id="ks-jump-back-fab"></button>
    <button type="button" id="ks-top-fab"></button>
    <div id="ks-toast"></div>
  `;
}

describe("exported HTML reader.js interactivity", () => {
  afterEach(() => {
    document.body.innerHTML = "";
    delete (window as unknown as Record<string, unknown>).katex;
    delete (window as unknown as Record<string, unknown>).mermaid;
    vi.restoreAllMocks();
  });

  it("adapts partial rules and grouped colors only on the rendered copy of a formula", () => {
    const render = vi.fn();
    (window as unknown as Record<string, unknown>).katex = { render };
    const tex = String.raw`\begin{array}{r|r@{\quad}r}2&53&\\ \cline{2-2}2&26&\color{blue}{1}\end{array}`;
    mountInteractiveShell('<div class="math-block">$$' + tex + '$$</div>');
    new Function(readFileSync(READER_JS_PATH, "utf8"))();
    expect(document.querySelector(".math-block")?.getAttribute("data-latex")).toBe(tex);
    expect(render.mock.calls[0][0]).toBe(String.raw`\begin{array}{r|rr}2&53&\\  2&26&\textcolor{blue}{1}\end{array}`);
  });

  it("renders KaTeX math, Mermaid cards, TOC, citations, quiz toggle, table filter/sort, checklists, and search", async () => {
    const katexRender = vi.fn((tex: string, el: HTMLElement) => {
      el.innerHTML = `<span class="katex">${tex}</span>`;
    });
    const mermaidRender = vi.fn(async () => ({
      svg: '<svg class="rendered-mmd"><text>Graph</text></svg>',
    }));
    const mermaidInit = vi.fn();

    (window as unknown as Record<string, unknown>).katex = { render: katexRender };
    (window as unknown as Record<string, unknown>).mermaid = {
      initialize: mermaidInit,
      render: mermaidRender,
    };

    const rows = Array.from({ length: 6 }, (_, i) =>
      `<tr><td>公式 ${i + 1}</td><td>${i === 2 ? "贝叶斯公式" : "普通公式"}</td></tr>`,
    ).join("");

    mountInteractiveShell(`
      <h1>概率论讲义</h1>
      <h2>正态分布 <span class="math-inline">$N(\\mu,\\sigma^2)$</span></h2>
      <p>参见核心推导 [p.83][1]。</p>
      <div class="math-block">$$E = mc^2$$</div>
      <pre><code class="language-mermaid">flowchart TD\n  A --> B</code></pre>
      <pre><code class="language-python">print(42)</code></pre>
      <blockquote class="callout callout-tip" data-fold="closed">
        <div class="callout-title">提示 — 折叠测试</div>
        <p>默认折叠的内容</p>
      </blockquote>
      <blockquote>
        <p><strong>[练习题 · 单选]</strong> 标准正态分布期望为？</p>
        <ul><li>A. 0</li><li>B. 1</li></ul>
        <p><strong>参考答案</strong>: A</p>
        <p><strong>解析</strong>: 标准正态分布均值为 0。</p>
        <ol><li>使用对称性</li></ol>
        <p>独立验算完毕。</p>
      </blockquote>
      <ul>
        <li><input type="checkbox" class="ks-task-cb" /> 完成清单 1</li>
        <li><input type="checkbox" class="ks-task-cb" checked /> 完成清单 2</li>
      </ul>
      <div class="table-wrap">
        <table>
          <thead><tr><th>编号</th><th>名称</th></tr></thead>
          <tbody>${rows}</tbody>
        </table>
      </div>
      <h2>参考来源</h2>
      <div class="table-wrap">
        <table>
          <thead><tr><th>序号</th><th>资料</th><th>章节</th><th>页码</th><th>摘录</th></tr></thead>
          <tbody><tr><td>[1]</td><td>概率论教材</td><td>第3章 <span class="math-inline">$X_i$</span></td><td>p.83</td><td>正态分布密度函数性质 <span class="math-inline">$Q_3^{n+1}$</span> <a href="#other">原文</a></td></tr></tbody>
        </table>
      </div>
    `);

    const scriptSrc = readFileSync(READER_JS_PATH, "utf8");
    // Execute IIFE in jsdom window context
    new Function(scriptSrc)();

    // 1. KaTeX rendered both inline & block math
    expect(katexRender).toHaveBeenCalledTimes(4);
    expect(document.querySelector(".math-block")?.getAttribute("data-latex")).toBe("E = mc^2");

    // 2. Mermaid card created and rendered asynchronously
    await vi.waitFor(() => {
      expect(mermaidRender).toHaveBeenCalledTimes(1);
    });
    expect(document.querySelector(".ks-mermaid-card .rendered-mmd")).toBeTruthy();

    // 3. TOC sidebar populated with headings
    expect(document.querySelectorAll("#ks-toc-list .ks-toc-link").length).toBe(3);

    // 4. Citation pill enhanced and opens popover on click
    const citePill = document.querySelector(".ks-cite-pill") as HTMLButtonElement | null;
    expect(citePill).toBeTruthy();
    citePill!.click();
    const popover = document.getElementById("ks-cite-popover")!;
    expect(popover.classList.contains("is-open")).toBe(true);
    expect(popover.textContent).toContain("概率论教材");
    expect(popover.querySelector(".ks-cite-pop-sec .katex")).toHaveTextContent("X_i");
    expect(popover.querySelector(".ks-cite-pop-excerpt .katex")).toHaveTextContent("Q_3^{n+1}");
    expect(popover.querySelector(".ks-cite-pop-excerpt a")).toBeNull();
    expect(popover.querySelector(".ks-cite-pop-excerpt")).toHaveTextContent("原文");
    expect(popover.textContent).not.toContain("$");

    // 5. Callout respected data-fold="closed" and toggles on click
    const callout = document.querySelector("blockquote.callout")!;
    expect(callout.classList.contains("is-collapsed")).toBe(true);
    (callout.querySelector(".callout-title") as HTMLElement).click();
    expect(callout.classList.contains("is-collapsed")).toBe(false);

    // 6. Quiz card hides answer until toggled
    const quizCard = document.querySelector(".ks-quiz-card")!;
    const solution = quizCard.querySelector(".ks-quiz-solution")!;
    expect(solution.classList.contains("is-revealed")).toBe(false);
    expect(solution.textContent).toContain("使用对称性");
    expect(solution.textContent).toContain("独立验算完毕");
    expect(quizCard.querySelectorAll(".ks-quiz-options")).toHaveLength(1);
    const toggle = quizCard.querySelector<HTMLButtonElement>(".ks-quiz-toggle-btn")!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    toggle.click();
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(solution.classList.contains("is-revealed")).toBe(true);

    // 7. Table filter toolbar filters large table (>= 5 rows)
    const filterInput = document.querySelector(".ks-table-filter") as HTMLInputElement | null;
    expect(filterInput).toBeTruthy();
    filterInput!.value = "贝叶斯";
    filterInput!.dispatchEvent(new Event("input"));
    const hiddenRows = document.querySelectorAll("tbody tr.ks-row-hidden");
    expect(hiddenRows.length).toBe(5);

    // 8. Interactive checklist updates live badge
    const checklistPill = document.getElementById("ks-checklist-pill")!;
    expect(checklistPill.textContent).toBe("清单 1/2");
    const firstCb = document.querySelectorAll("input.ks-task-cb")[0] as HTMLInputElement;
    firstCb.checked = true;
    firstCb.dispatchEvent(new Event("change"));
    expect(checklistPill.textContent).toBe("清单 2/2");

    // 9. Theme switch triggers Mermaid re-render
    (document.querySelector('[data-set-theme="dark"]') as HTMLButtonElement).click();
    expect(document.documentElement.getAttribute("data-theme")).toBe("dark");
    await vi.waitFor(() => {
      expect(mermaidRender).toHaveBeenCalledTimes(2);
    });

    // 10. Code block wrapped with language header & copy button
    expect(document.querySelector(".ks-code-wrap .ks-code-lang")?.textContent).toBe("python");
  });
});
