import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentSessionStartInput } from "@/lib/agentIpc";
import { renderWithProviders } from "@/test/testUtils";
import { TextReader } from "./TextReader";

describe("TextReader", () => {
  afterEach(() => {
    clearMocks();
  });
  it("normalizes LaTeX delimiters and JSON control chars and survives invalid KaTeX macros", () => {
    const md = [
      "# Formula Section",
      "",
      "Inline \\(E = mc^2\\) and repaired $\x0crac{1}{2}$ plus $a\times b$.",
      "",
      "\\[",
      "A = U \\Sigma V^T",
      "\\]",
      "",
      "Bad macro $\\invalidkatexmacroshouldnotcrash$ stays safe.",
    ].join("\n");

    const { container } = renderWithProviders(
      <TextReader
        kind="md"
        textContent={md}
        sections={[
          {
            id: "sec-1",
            materialId: "m1",
            parentId: null,
            ord: 0,
            level: 1,
            title: "Formula Section",
            pageStart: 3,
            pageEnd: 4,
          },
        ]}
        currentPage={3}
      />,
    );

    const reader = screen.getByTestId("text-reader");
    expect(reader.querySelectorAll(".katex").length).toBeGreaterThanOrEqual(4);
    expect(reader.querySelector(".katex-display")).not.toBeNull();
    expect(reader.textContent).not.toContain("\\(E = mc^2\\)");
    expect(container).toHaveTextContent("Formula Section · 第 3 页");
    expect(screen.getByRole("button", { name: "Formula Section · 第 3 页" })).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByRole("heading", { name: "Formula Section" })).toHaveAttribute("data-section-id", "sec-1");
  });

  it("propagates optional scopeKind and scopeId into SelectionActionMenu for Socratic Coach (R2-03)", async () => {
    const startCalls: AgentSessionStartInput[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startCalls.push(input);
        return {
          session: {
            id: "sess_tr_1",
            title: "Socratic",
            scopeType: input.scopeKind ?? "global",
            scopeId: input.scopeId ?? null,
            materialId: input.scopeId ?? null,
            kpId: null,
            mistakeId: null,
            artifactId: null,
            providerId: null,
            modelId: null,
            createdAt: "2026-01-01T00:00:00.000Z",
            updatedAt: "2026-01-01T00:00:00.000Z",
          },
          agentId: "socratic-coach",
          agentName: "苏格拉底引导教练",
          messages: [],
          phase: "diagnose",
          phaseTitle: "定位知识断点",
          hintLevel: 0,
          maxHintLevel: 4,
          turnCount: 0,
          completed: false,
          revealUnlocked: false,
          canUnlockReveal: false,
          toolEvents: [],
          summary: null,
          mistakeId: null,
          flawedRule: null,
          invariantRule: null,
          mistakeResolved: false,
          verifiedByAttemptId: null,
          defenseMode: false,
        };
      }
      return undefined;
    });

    renderWithProviders(
      <TextReader
        kind="md"
        textContent="Orthogonal matrices preserve Euclidean norm."
        sections={[]}
        currentPage={1}
        enableSelectionMenu
        scopeKind="material"
        scopeId="mat_text_42"
        onSelectionAction={vi.fn()}
      />,
    );

    const reader = screen.getByTestId("text-reader");
    const walker = document.createTreeWalker(reader, NodeFilter.SHOW_TEXT);
    const textNode = walker.nextNode()!;
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, 19);
    range.getBoundingClientRect = () =>
      ({
        top: 100,
        left: 120,
        bottom: 120,
        right: 220,
        width: 100,
        height: 20,
        x: 120,
        y: 100,
        toJSON: () => ({}),
      }) as DOMRect;
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);
    fireEvent.mouseUp(reader);

    fireEvent.click(await screen.findByTestId("selection-action-socratic-walkthrough"));
    await waitFor(() => expect(startCalls).toHaveLength(1));
    expect(startCalls[0].agentId).toBe("socratic-coach");
    expect(startCalls[0].scopeKind).toBe("material");
    expect(startCalls[0].scopeId).toBe("mat_text_42");
  });
});
