import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import katex from "katex";
import i18n from "@/i18n";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { DocRenderer } from "./DocRenderer";
import { StudyDocument } from "./StudyDocument";

const exercise = `:::question
type: short_answer
stem: |
  写出检验步骤。
answer: |
  ## 解析里的标题
  先检查向量非零。
:::`;
const content = `# 线性代数

## 变换 $x+1$

> ## 引用块标题

\`\`\`md
## 模拟标题
\`\`\`

${exercise}

### 复核

${exercise}`;

describe("StudyDocument", () => {
  beforeEach(async () => { await i18n.changeLanguage("zh-CN"); });

  it("navigates real sections with keyboard focus and keeps worked answers out of the outline", () => {
    render(<StudyDocument documentId="one" content={content} />);
    const nav = screen.getByRole("navigation", { name: "文档导航" });
    fireEvent.click(within(nav).getByText("目录"));
    expect(nav).not.toHaveTextContent(/模拟标题|引用块标题|先检查向量/);
    const section = within(nav).getByText(/变换/).closest("button")!;
    expect(section.querySelectorAll(".katex")).toHaveLength(1);
    expect(section.querySelector(".katex-html")?.textContent?.match(/x/g)).toHaveLength(1);
    const target = screen.getByRole("heading", { name: "复核" });
    fireEvent.click(within(nav).getByRole("button", { name: "复核" }));
    expect(target).toHaveFocus();
    expect(nav.querySelector("details")).not.toHaveAttribute("open");
    fireEvent.click(within(nav).getByText("目录"));
    fireEvent.keyDown(within(nav).getByText("复核"), { key: "Escape" });
    expect(within(nav).getByText("目录").closest("summary")).toHaveFocus();
    expect(nav.querySelector("details")).not.toHaveAttribute("open");
    fireEvent.click(within(nav).getByRole("button", { name: "回到文首" }));
    expect(screen.getByRole("heading", { name: "线性代数" })).toHaveFocus();
  });

  it("preserves math structure in outline buttons without copying links or code", () => {
    render(<StudyDocument documentId="formula" content={"# 标题\n\n## 阈值 $I_{OH}^{max}$ 和 $Q_0^n$\n\n### 复习"} />);
    const nav = screen.getByRole("navigation");
    fireEvent.click(within(nav).getByText("目录"));
    const jump = within(nav).getByText(/阈值/).closest("button")!;
    expect(jump.querySelectorAll("msubsup")).toHaveLength(2);
    expect(jump.querySelectorAll(".katex-html")).toHaveLength(2);
    expect(jump.querySelector(".katex-error, a, img")).toBeNull();
    fireEvent.click(jump);
    expect(screen.getByRole("heading", { level: 2 })).toHaveFocus();
  });

  it("prioritizes nearby formulas, finishes queued math on print and cancels stale work", () => {
    let observerCallback: IntersectionObserverCallback | undefined;
    const disconnect = vi.fn();
    class Observer {
      constructor(callback: IntersectionObserverCallback) { observerCallback = callback; }
      observe = vi.fn();
      unobserve = vi.fn();
      disconnect = disconnect;
    }
    const typeset = vi.spyOn(katex, "render");
    vi.stubGlobal("IntersectionObserver", Observer);
    try {
      const body = Array.from({ length: 190 }, (_, i) =>
        "第" + i + "段 " + "重复行文用于验证长讲义中数学公式的显示。".repeat(32) + " $x_0^2$").join("\n\n");
      const source = "# 长文档\n\n" + body + "\n\n## 末节 $I_{OH}^{max}$\n\n$$\n\\frac{1}{2^n}\n$$\n\n`D_2`";
      const { container, rerender } = render(<StudyDocument documentId="big" content={source} />);
      expect(container.querySelector("h2 msubsup")).not.toBeNull();
      expect(container.querySelector(".ks-prose p msubsup")).not.toBeNull();
      const pending = container.querySelector<HTMLElement>("[data-ks-formula][data-display]:empty");
      if (!pending) throw new Error("Expected the distant equation to be queued");
      const rect = pending.getBoundingClientRect();
      observerCallback!([{
        target: pending, isIntersecting: true, intersectionRatio: 1, time: 0,
        boundingClientRect: rect, intersectionRect: rect, rootBounds: null,
      }], {} as IntersectionObserver);
      expect(pending.querySelector(".katex-display mfrac")).not.toBeNull();
      expect(container.querySelectorAll("[data-ks-formula]:empty").length).toBeGreaterThan(0);
      window.dispatchEvent(new Event("beforeprint"));
      expect(container.querySelectorAll("[data-ks-formula]:empty")).toHaveLength(0);
      expect(container.querySelectorAll(".ks-prose .katex")).toHaveLength(192);
      expect(container.querySelector("code")).toHaveTextContent("D_2");
      expect(container.querySelector(".katex-error")).toBeNull();
      // Repeated expressions should be parsed once but have independent nodes.
      expect(typeset.mock.calls.filter(([tex]) => tex === "x_0^2")).toHaveLength(1);
      expect(new Set(container.querySelectorAll(".ks-prose p msubsup")).size).toBe(190);
      rerender(<StudyDocument documentId="big" content={"# 替换 $z_j^2$"} />);
      expect(disconnect).toHaveBeenCalled();
      expect(container.querySelectorAll(".ks-prose .katex")).toHaveLength(1);
      expect(container.querySelector("annotation")).toHaveTextContent("z_j^2");
    } finally {
      typeset.mockRestore();
      vi.unstubAllGlobals();
    }
  });

  it("offers a hint or feedback in a draft without including the hidden answer or changing the attempt", () => {
    const body = exercise.replace("answer: |", "options:\n  - A. 检验等式\n  - B. 直接计算\nanswer: |");
    const { rerender } = render(<StudyDocument documentId="a1" content={body}
      selectionContext={{ artifactId: "a1", materialId: "m1", courseId: "c1", label: "复习" }} />);
    const store = useTutorDrawerStore;
    expect(screen.queryByRole("button", { name: "检查作答" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "给我提示" }));
    expect(store.getState()).toMatchObject({ isOpen: true, draftPrompt: expect.stringMatching(/^\/hint /),
      context: { scopeType: "material", scopeId: "m1", materialId: "m1", artifactId: "a1",
        selectionText: "写出检验步骤。\nA. 检验等式\nB. 直接计算" } });
    const entry = screen.getByRole("textbox");
    fireEvent.change(entry, { target: { value: " 先试 A\n再核对定义 " } });
    fireEvent.click(screen.getByRole("button", { name: "检查作答" }));
    expect(store.getState().draftPrompt).toBe("/check 先试 A\n再核对定义");
    expect(store.getState().context.selectionText).not.toContain("先检查向量");
    expect(screen.queryByTestId("question-answer-panel")).toBeNull();
    expect(entry).toHaveValue(" 先试 A\n再核对定义 ");
    rerender(<DocRenderer content={body} />);
    expect(screen.queryByRole("button", { name: "给我提示" })).toBeNull();
  });

  it("cycles through self-checks without revealing answers or carrying responses across documents", () => {
    const { rerender } = render(<StudyDocument documentId="one" content={content} />);
    const jump = () => fireEvent.click(screen.getByRole("button", { name: /前往自测/ }));
    jump();
    const [first, second] = screen.getAllByTestId("question-preview-card");
    expect(first).toHaveFocus();
    expect(screen.queryByText("先检查向量非零。")).toBeNull();
    fireEvent.change(within(first).getByRole("textbox"), { target: { value: "我的想法" } });
    fireEvent.click(within(first).getByRole("button", { name: "显示答案与解析" }));
    expect(screen.getByRole("navigation")).not.toHaveTextContent("解析里的标题");
    jump();
    expect(second).toHaveFocus();
    expect(within(first).getByRole("textbox")).toHaveValue("我的想法");
    rerender(<StudyDocument documentId="two" content={content} />);
    expect(screen.getAllByRole("textbox")[0]).toHaveValue("");
    expect(screen.queryByText("先检查向量非零。")).toBeNull();
    jump();
    expect(screen.getAllByTestId("question-preview-card")[0]).toHaveFocus();
  });

  it("keeps a local checklist per document, including a way back to the first unfinished item", () => {
    const plan = "# 复习路径\n\n- [ ] **一天** 先闭卷作答\n- [x] 检查条件\n- [ ] 对照原文";
    const { rerender } = render(<StudyDocument documentId="tasks" content={plan} />);
    const task = () => screen.getByRole("checkbox", { name: /一天.*闭卷/ });
    expect(task()).toBeEnabled();
    expect(screen.getByRole("checkbox", { name: "检查条件" })).toBeChecked();
    fireEvent.click(task());
    const progress = screen.getByRole("button", { name: /清单.*2.*3/ });
    fireEvent.click(progress);
    expect(screen.getByRole("checkbox", { name: "对照原文" })).toHaveFocus();
    rerender(<StudyDocument documentId="other" content={plan} />);
    expect(task()).not.toBeChecked();
    rerender(<StudyDocument documentId="tasks" content={plan} />);
    expect(task()).toBeChecked();
    fireEvent.click(task());
    expect(screen.getByRole("button", { name: /清单.*1.*3/ })).toBeInTheDocument();
    expect(JSON.stringify(localStorage)).not.toContain("闭卷作答");
    rerender(<DocRenderer content={plan} />);
    expect(screen.getAllByRole("checkbox").every(cb => cb.hasAttribute("disabled"))).toBe(true);
  });

  it("excludes code examples and the contents of revealed solutions from checklist progress", () => {
    const text = exercise.replace("先检查向量非零。", "- [ ] hidden") + "\n\n```txt\n- [ ] code\n```\n\n- [ ] task";
    render(<StudyDocument documentId="checks" content={text} />);
    fireEvent.click(screen.getByRole("button", { name: "显示答案与解析" }));
    expect(screen.getByRole("button", { name: /清单.*0.*1/ })).toBeInTheDocument();
    expect(screen.getByRole("checkbox", { name: "task" })).toBeEnabled();
  });

  it("omits navigation on a short note and updates it after content changes", () => {
    const { rerender } = render(<StudyDocument documentId="n" content={"# Note\n\nShort."} />);
    expect(screen.queryByRole("navigation")).toBeNull();
    rerender(<StudyDocument documentId="n" content={exercise} />);
    expect(screen.getByRole("button", { name: /前往自测/ })).toBeInTheDocument();
    rerender(<StudyDocument documentId="n" content={"# Note\n## Topic\n\nExample."} />);
    expect(screen.queryByRole("button", { name: /前往自测/ })).toBeNull();
    expect(screen.getByText("目录")).toBeInTheDocument();
  });
});
