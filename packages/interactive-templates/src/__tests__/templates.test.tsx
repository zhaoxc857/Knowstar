import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import {
  ComparisonTableApp,
  ConceptMapApp,
  FlashcardsApp,
  InteractiveRuntimeRoot,
  MathText,
  MindmapApp,
  ParamExplorerApp,
  QUIZ_SAMPLE,
  QuizApp,
  StepDerivationApp,
  TEMPLATE_SLUGS,
  TimelineApp,
  resolveTemplateSlugFromDocument,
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

  it("never pollutes minimal valid payloads with Chinese SAMPLE optional fields and switches UI to English", () => {
    mountKsData({
      title: "Power Rule Derivation",
      problem: "Differentiate $f(x) = x^2$",
      steps: [
        {
          title: "Apply difference quotient",
          expression: "$$\\lim_{h \\to 0} \\frac{(x+h)^2 - x^2}{h}$$",
          rule: "Definition of derivative",
          explanation: "Expand the numerator and cancel $x^2$.",
        },
      ],
    });
    const { unmount: unmountSd } = render(<StepDerivationApp />);
    expect(screen.queryByTestId("sd-conclusion")).not.toBeInTheDocument();
    expect(document.body.textContent).not.toContain("高斯积分");
    expect(document.body.textContent).not.toContain("逐步揭示推导步骤");
    expect(screen.getByTestId("sd-reveal-all")).toHaveTextContent("Reveal All");
    expect(screen.getByTestId("ks-theme-toggle")).toHaveTextContent(/Dark|Light/);
    unmountSd();
    document.getElementById("ks-data")?.remove();

    mountKsData({
      title: "Harmonic Curve",
      xRange: { min: 0, max: 5 },
      params: [{ name: "k", label: "Frequency k", min: 1, max: 5, step: 0.5, default: 2 }],
      series: [{ label: "Wave", expression: "sin(k * x)" }],
    });
    const { unmount: unmountPe } = render(<ParamExplorerApp />);
    expect(document.body.textContent).not.toContain("阻尼");
    expect(document.body.textContent).not.toContain("无阻尼等幅振荡");
    expect(screen.getByTestId("pe-reset")).toHaveTextContent("Reset Defaults");
    unmountPe();
    document.getElementById("ks-data")?.remove();

    mountKsData({
      title: "Compiler Milestones",
      events: [{ date: "1957", title: "FORTRAN I", summary: "First optimizing compiler." }],
    });
    const { unmount: unmountTl } = render(<TimelineApp />);
    expect(document.body.textContent).not.toContain("深度学习");
    expect(document.body.textContent).not.toContain("奠基期");
    expect(screen.getByTestId("tl-stage-all")).toHaveTextContent("All Stages (1)");
    unmountTl();
  });

  it("switches UI to English when <html lang='en'> is set", () => {
    document.documentElement.lang = "en";
    mountKsData({
      title: "Cards",
      cards: [{ front: "$a^2+b^2=c^2$", back: "Pythagoras" }],
    });
    render(<FlashcardsApp />);
    expect(screen.getByTestId("fc-shuffle")).toHaveTextContent("Shuffle");
    expect(screen.getByTestId("fc-stat-mastered")).toHaveTextContent("Mastered: 0");
  });

  it("quiz: handles string multi indices, unified tf strings, empty answer safety, disabled submit, and no bare **", () => {
    expect(JSON.stringify(QUIZ_SAMPLE)).not.toContain("**");

    mountKsData({
      lang: "en-US",
      title: "Edge Case Quiz",
      questions: [
        {
          id: "m1",
          type: "multi",
          prompt: "Select primes",
          options: ["2", "4", "5"],
          answer: ["0", "2"],
        },
        {
          id: "tf1",
          type: "tf",
          prompt: "Zero is an integer",
          answer: "false",
        },
        {
          id: "empty1",
          type: "single",
          prompt: "Malformed empty answer must not match option 0",
          options: ["Opt A", "Opt B"],
          answer: "",
        },
      ],
    });
    render(<QuizApp />);

    // Per-question submit disabled before answering
    const check0 = screen.getByTestId("quiz-check-0") as HTMLButtonElement;
    expect(check0).toBeDisabled();

    const q0Boxes = screen.getByTestId("quiz-question-0").querySelectorAll('input[type="checkbox"]');
    fireEvent.click(q0Boxes[0]);
    fireEvent.click(q0Boxes[2]);
    expect(check0).not.toBeDisabled();
    fireEvent.click(check0);
    expect(screen.getByTestId("quiz-result-0")).toHaveTextContent("Correct");

    // TF string "false" matches False radio button (index 1)
    const q1Radios = screen.getByTestId("quiz-question-1").querySelectorAll('input[type="radio"]');
    fireEvent.click(q1Radios[1]);
    fireEvent.click(screen.getByTestId("quiz-check-1"));
    expect(screen.getByTestId("quiz-result-1")).toHaveTextContent("Correct");

    // Empty string answer "" must NOT coerce to Number("") === 0 (Opt A)
    const q2Radios = screen.getByTestId("quiz-question-2").querySelectorAll('input[type="radio"]');
    fireEvent.click(q2Radios[0]);
    fireEvent.click(screen.getByTestId("quiz-check-2"));
    expect(screen.getByTestId("quiz-result-2")).toHaveTextContent("Incorrect");
  });

  it("param-explorer: covers full xRange when step exceeds point cap and breaks SVG path on NaN singularities", () => {
    const ctxSpy = vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    try {
      mountKsData({
        lang: "en-US",
        title: "Singularity & Dense Range",
        xRange: { min: -10, max: 10, step: 0.001 },
        params: [{ name: "a", label: "Scale a", min: 1, max: 5, step: 1, default: 1 }],
        series: [{ label: "Reciprocal", expression: "a / (x - x)" }],
      });
      const { unmount } = render(<ParamExplorerApp />);
      const emptyPath = screen.getByTestId("pe-svg-fallback").querySelector("path");
      expect(emptyPath?.getAttribute("d") ?? "").toBe("");
      unmount();
      document.getElementById("ks-data")?.remove();

      // Exact singularity at x = 0 across [-2, 2] with step 1 -> xs = [-2, -1, 0, 1, 2]
      mountKsData({
        lang: "en-US",
        title: "Reciprocal Split",
        xRange: { min: -2, max: 2, step: 1 },
        params: [{ name: "a", label: "Scale a", min: 1, max: 5, step: 1, default: 1 }],
        series: [{ label: "1/x", expression: "a / x" }],
      });
      render(<ParamExplorerApp />);
      const pathEl = screen.getByTestId("pe-svg-fallback").querySelector("path");
      const dAttr = pathEl?.getAttribute("d") ?? "";
      const moveCommands = dAttr.match(/M/g) ?? [];
      expect(moveCommands.length).toBe(2);
    } finally {
      ctxSpy.mockRestore();
    }
  });

  it("theme: blocks spoofed postMessage source and responds to system prefers-color-scheme in auto mode", async () => {
    const captured: { listener?: (e: MediaQueryListEvent) => void } = {};
    const origMatchMedia = window.matchMedia;
    window.matchMedia = vi.fn().mockImplementation((query: string) => ({
      matches: false,
      media: query,
      onchange: null,
      addListener: () => {},
      removeListener: () => {},
      addEventListener: (_type: string, cb: (e: MediaQueryListEvent) => void) => {
        captured.listener = cb;
      },
      removeEventListener: () => {},
      dispatchEvent: () => false,
    }));

    try {
      render(<FlashcardsApp />);
      expect(document.documentElement.dataset.theme).toBe("light");

      // Spoofed MessageEvent from a foreign frame window (not window.parent / window) must be ignored
      window.dispatchEvent(
        new MessageEvent("message", {
          data: { source: "knowstar-host", type: "set-theme", theme: "dark" },
          source: {} as Window,
        }),
      );
      expect(document.documentElement.dataset.theme).toBe("light");

      // Auto mode follows prefers-color-scheme change
      expect(captured.listener).toBeDefined();
      act(() => {
        captured.listener?.({ matches: true } as MediaQueryListEvent);
      });
      await waitFor(() => {
        expect(document.documentElement.dataset.theme).toBe("dark");
      });

      // Once explicit theme is toggled, system media changes no longer override it
      fireEvent.click(screen.getByTestId("ks-theme-toggle"));
      expect(document.documentElement.dataset.theme).toBe("light");
      act(() => {
        captured.listener?.({ matches: true } as MediaQueryListEvent);
      });
      expect(document.documentElement.dataset.theme).toBe("light");
    } finally {
      window.matchMedia = origMatchMedia;
    }
  });

  it("MathText: preserves currency amounts like '$10 and $20' while rendering real inline formulas", () => {
    const { container } = render(
      <MathText text="Tickets cost $10 and $20, while $x^2 + 1 = 5$ holds." />,
    );
    expect(container.textContent).toContain("Tickets cost $10 and $20, while ");
    expect(container.querySelectorAll(".katex").length).toBe(1);
  });

  it("flashcards: shows empty filter state and does not skip next card when rating removes card from active filter", () => {
    mountKsData({
      lang: "en-US",
      title: "Filter Cursor Deck",
      cards: [
        { id: "c1", front: "Card One", back: "Back One" },
        { id: "c2", front: "Card Two", back: "Back Two" },
      ],
    });
    render(<FlashcardsApp />);

    // Empty filter shows empty state instead of silently showing all cards
    fireEvent.click(screen.getByTestId("fc-stat-again"));
    expect(screen.getByTestId("fc-empty-filter")).toBeInTheDocument();

    // Return to all, mark both as "again", then filter to "again"
    fireEvent.click(screen.getByTestId("fc-clear-filter"));
    fireEvent.click(screen.getByTestId("fc-rate-again"));
    fireEvent.click(screen.getByTestId("fc-rate-again"));

    fireEvent.click(screen.getByTestId("fc-stat-again"));
    expect(screen.getByTestId("fc-front-text")).toHaveTextContent("Card One");

    // Rating Card One as "mastered" removes it from "again" filter -> cursor must show Card Two (not wrap/skip!)
    fireEvent.click(screen.getByTestId("fc-rate-mastered"));
    expect(screen.getByTestId("fc-front-text")).toHaveTextContent("Card Two");
  });

  it("concept-map: renders KaTeX in inspector and offsets bidirectional edges onto distinct curves", () => {
    mountKsData({
      lang: "en-US",
      title: "Bidirectional Graph",
      nodes: [
        { id: "a", label: "Node A", summary: "Energy $E = mc^2$", x: 180, y: 220 },
        { id: "b", label: "Node B", summary: "Momentum $p = mv$", x: 520, y: 220 },
      ],
      edges: [
        { id: "ab", source: "a", target: "b", label: "Forward" },
        { id: "ba", source: "b", target: "a", label: "Backward" },
      ],
    });
    const { container } = render(<ConceptMapApp />);
    expect(container.querySelectorAll("#root .katex, .katex").length).toBeGreaterThan(0);

    const e0 = screen.getByTestId("cmap-edge-0");
    const e1 = screen.getByTestId("cmap-edge-1");
    expect(e0).toHaveAttribute("data-curved", "true");
    expect(e1).toHaveAttribute("data-curved", "true");
    const d0 = screen.getByTestId("cmap-edge-path-0").getAttribute("d");
    const d1 = screen.getByTestId("cmap-edge-path-1").getAttribute("d");
    expect(d0).toContain("Q ");
    expect(d1).toContain("Q ");
    expect(d0).not.toBe(d1);
  });

  it("unified runtime dispatches all 8 template slugs via data-ks-template", () => {
    const expectedTestIds: Record<(typeof TEMPLATE_SLUGS)[number], string> = {
      flashcards: "fc-front-text",
      quiz: "quiz-grade-all",
      "concept-map": "cmap-svg",
      timeline: "tl-container",
      "step-derivation": "sd-step-0",
      "param-explorer": "pe-reset",
      "comparison-table": "ct-search",
      mindmap: "mm-svg",
    };

    for (const slug of TEMPLATE_SLUGS) {
      document.documentElement.setAttribute("data-ks-template", slug);
      expect(resolveTemplateSlugFromDocument(document)).toBe(slug);
      const { unmount } = render(<InteractiveRuntimeRoot />);
      expect(screen.getByTestId(expectedTestIds[slug])).toBeInTheDocument();
      unmount();
    }
    document.documentElement.removeAttribute("data-ks-template");
  });
});
