import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import {
  ComparisonTableApp,
  ConceptMapApp,
  FlashcardsApp,
  MindmapApp,
  ParamExplorerApp,
  QuizApp,
  StepDerivationApp,
  TimelineApp,
} from "../index";

function mountKsData(payload: unknown) {
  const script = document.createElement("script");
  script.type = "application/json";
  script.id = "ks-data";
  script.textContent = JSON.stringify(payload);
  document.body.appendChild(script);
}

describe("Interactive templates UI & theme contract", () => {
  it("supports knowstar-host postMessage theme switching", async () => {
    render(<FlashcardsApp />);
    window.postMessage({ source: "knowstar-host", type: "set-theme", theme: "dark" }, "*");
    await waitFor(() => {
      expect(document.documentElement.dataset.theme).toBe("dark");
    });

    window.postMessage({ source: "knowstar-host", type: "set-theme", theme: "light" }, "*");
    await waitFor(() => {
      expect(document.documentElement.dataset.theme).toBe("light");
    });
  });

  it("flashcards: flips with button & keyboard, renders KaTeX, tracks ratings", () => {
    const { container } = render(<FlashcardsApp />);
    expect(screen.getByTestId("fc-front-text")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("fc-hint-toggle"));
    expect(screen.getByTestId("fc-hint-body")).toBeInTheDocument();
    expect(container.querySelectorAll(".katex").length).toBeGreaterThan(0);

    fireEvent.keyDown(window, { code: "Space", key: " " });
    expect(screen.getByTestId("fc-back-text")).toBeInTheDocument();
    expect(container.querySelectorAll(".katex").length).toBeGreaterThan(0);

    fireEvent.click(screen.getByTestId("fc-rate-mastered"));
    expect(screen.getByTestId("fc-stat-mastered")).toHaveTextContent("已掌握: 1");
    expect(screen.getByTestId("fc-progress")).toHaveTextContent("2 / 4");
  });

  it("flashcards: Space/Enter on fc-card-face flips once, and Space on button does not flip", () => {
    render(<FlashcardsApp />);
    const face = screen.getByTestId("fc-card-face");
    expect(screen.getByTestId("fc-front-text")).toBeInTheDocument();

    fireEvent.keyDown(face, { code: "Space", key: " " });
    expect(screen.getByTestId("fc-back-text")).toBeInTheDocument();

    fireEvent.keyDown(face, { key: "Enter" });
    expect(screen.getByTestId("fc-front-text")).toBeInTheDocument();

    const hintBtn = screen.getByTestId("fc-hint-toggle");
    fireEvent.keyDown(hintBtn, { code: "Space", key: " " });
    expect(screen.getByTestId("fc-front-text")).toBeInTheDocument();
    expect(screen.queryByTestId("fc-back-text")).not.toBeInTheDocument();

    const shuffleBtn = screen.getByTestId("fc-shuffle");
    fireEvent.keyDown(shuffleBtn, { code: "Space", key: " " });
    expect(screen.getByTestId("fc-front-text")).toBeInTheDocument();
  });

  it("flashcards: reads #ks-data payload when present", () => {
    mountKsData({
      title: "自定义线性代数闪卡",
      cards: [{ front: "矩阵迹的定义 $\\mathrm{tr}(A)$", back: "主对角元素之和" }],
    });
    render(<FlashcardsApp />);
    expect(screen.getByText("自定义线性代数闪卡")).toBeInTheDocument();
    expect(screen.getByTestId("fc-progress")).toHaveTextContent("1 / 1");
  });

  it("quiz: supports instant grading and wrong-answer summary", () => {
    render(<QuizApp />);
    const fillInput = screen.getByTestId("quiz-fill-3");
    fireEvent.change(fillInput, { target: { value: "桶数" } });
    fireEvent.click(screen.getByTestId("quiz-grade-all"));

    expect(screen.getByTestId("quiz-result-3")).toHaveTextContent("回答正确");
    expect(screen.getByTestId("quiz-wrong-summary")).toBeInTheDocument();
    expect(screen.getByTestId("quiz-explain-body-0")).toBeInTheDocument();
  });

  it("concept-map: renders SVG nodes and updates inspector on node click", () => {
    render(<ConceptMapApp />);
    expect(screen.getByTestId("cmap-svg")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("cmap-node-pe"));
    expect(screen.getByTestId("cmap-inspector")).toHaveTextContent("RoPE");
  });

  it("timeline: switches layout, filters stages, and expands details", () => {
    render(<TimelineApp />);
    expect(screen.getByTestId("tl-container")).toHaveAttribute("data-layout", "vertical");

    fireEvent.click(screen.getByTestId("tl-layout-horizontal"));
    expect(screen.getByTestId("tl-container")).toHaveAttribute("data-layout", "horizontal");

    fireEvent.click(screen.getByTestId("tl-stage-scaling"));
    expect(screen.queryByTestId("tl-event-0")).not.toBeInTheDocument();
    expect(screen.getByTestId("tl-event-3")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("tl-toggle-3"));
    expect(screen.getByTestId("tl-details-3")).toBeInTheDocument();
  });

  it("step-derivation: reveals steps progressively with active rule, hints, and KaTeX", () => {
    const { container } = render(<StepDerivationApp />);
    expect(container.querySelectorAll(".katex").length).toBeGreaterThan(0);
    expect(screen.getByTestId("sd-step-0")).toBeInTheDocument();
    expect(screen.queryByTestId("sd-step-1")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("sd-hint-toggle-0"));
    expect(screen.getByTestId("sd-hint-body-0")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("sd-next"));
    expect(screen.getByTestId("sd-step-1")).toBeInTheDocument();
    expect(screen.getByTestId("sd-active-rule")).toHaveTextContent("雅可比");

    fireEvent.click(screen.getByTestId("sd-reveal-all"));
    expect(screen.getByTestId("sd-conclusion")).toBeInTheDocument();
  });

  it("param-explorer: updates values via sliders and presets without eval", () => {
    render(<ParamExplorerApp />);
    const slider = screen.getByTestId("pe-slider-A") as HTMLInputElement;
    fireEvent.change(slider, { target: { value: "4.5" } });
    expect(screen.getByTestId("pe-val-A")).toHaveTextContent("4.5");

    fireEvent.click(screen.getByTestId("pe-preset-无阻尼等幅振荡"));
    expect(screen.getByTestId("pe-val-zeta")).toHaveTextContent("0");
    expect(screen.getByTestId("pe-metrics")).toHaveTextContent("阻尼响应");
  });

  it("comparison-table: searches and filters to differences only", () => {
    render(<ComparisonTableApp />);
    expect(screen.getAllByTestId(/^ct-row-/).length).toBe(5);

    fireEvent.click(screen.getByTestId("ct-diff-only"));
    expect(screen.getAllByTestId(/^ct-row-/).length).toBe(4);

    fireEvent.change(screen.getByTestId("ct-search"), { target: { value: "GPU" } });
    expect(screen.getAllByTestId(/^ct-row-/).length).toBe(1);
  });

  it("mindmap: renders D3 SVG tree, collapses branches, and zooms", () => {
    render(<MindmapApp />);
    expect(screen.getByTestId("mm-node-proc-sched")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("mm-toggle-proc"));
    expect(screen.queryByTestId("mm-node-proc-sched")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("mm-zoom-in"));
    expect(screen.getByTestId("mm-zoom-label")).toHaveTextContent("115%");

    fireEvent.wheel(screen.getByTestId("mm-svg"), { deltaY: -100 });
    expect(screen.getByTestId("mm-zoom-label")).toHaveTextContent("125%");
  });
});
