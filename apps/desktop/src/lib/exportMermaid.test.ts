import { describe, expect, it, vi, afterEach } from "vitest";
import {
  extractMermaidBlocks,
  normalizeMermaidSource,
  renderMermaidDiagramsForExport,
} from "./exportMermaid";

const mockRender = vi.fn();
const mockInitialize = vi.fn();

vi.mock("mermaid", () => ({
  default: {
    initialize: (...args: unknown[]) => mockInitialize(...args),
    render: (...args: unknown[]) => mockRender(...args),
  },
}));

describe("exportMermaid", () => {
  afterEach(() => {
    vi.clearAllMocks();
  });

  it("extracts explicit mermaid fences, bare mermaid fences, tilde fences, and deduplicates", () => {
    const md = [
      "# Notes",
      "",
      "```mermaid",
      "flowchart TD",
      "  A --> B",
      "```",
      "",
      "```",
      "sequenceDiagram",
      "  Alice->>Bob: Hi",
      "```",
      "",
      "~~~mermaid",
      "flowchart TD",
      "  A --> B",
      "~~~",
      "",
      "```python",
      "print('not mermaid')",
      "```",
    ].join("\n");

    const blocks = extractMermaidBlocks(md);
    expect(blocks).toEqual([
      normalizeMermaidSource("flowchart TD\n  A --> B"),
      normalizeMermaidSource("sequenceDiagram\n  Alice->>Bob: Hi"),
    ]);
  });

  it("returns empty map without loading mermaid when no diagrams exist", async () => {
    const res = await renderMermaidDiagramsForExport(["# Plain markdown\n\nNo diagrams here."]);
    expect(res).toEqual({});
    expect(mockInitialize).not.toHaveBeenCalled();
  });

  it("falls back to pure sanitized SVG when canvas image decode is unavailable and skips foreignObject SVGs", async () => {
    // In jsdom Image.onload does not fire for data-URI SVGs; stub Image.onerror so fallback resolves immediately
    const origImage = globalThis.Image;
    class FailingImage {
      onerror: (() => void) | null = null;
      onload: (() => void) | null = null;
      set src(_v: string) {
        queueMicrotask(() => this.onerror?.());
      }
    }
    vi.stubGlobal("Image", FailingImage);

    try {
      mockRender
        .mockResolvedValueOnce({
          svg: '<svg viewBox="0 0 200 100"><rect width="200" height="100"/><text x="10" y="50">OK</text></svg>',
        })
        .mockResolvedValueOnce({
          svg: '<svg viewBox="0 0 200 100"><foreignObject width="100" height="50"><div>bad</div></foreignObject></svg>',
        })
        .mockRejectedValueOnce(new Error("syntax error"));

      const md = [
        "```mermaid\nflowchart TD\n  A --> B\n```",
        "```mermaid\nmindmap\n  root\n```",
        "```mermaid\ninvalid syntax\n```",
      ].join("\n\n");

      const out = await renderMermaidDiagramsForExport([md]);
      const keys = Object.keys(out);
      expect(keys).toEqual(["flowchart TD\n  A --> B"]);
      expect(out[keys[0]]).toMatch(/^data:image\/svg\+xml;base64,/);
      expect(mockInitialize).toHaveBeenCalledWith(
        expect.objectContaining({
          htmlLabels: false,
          securityLevel: "strict",
          theme: "base",
        }),
      );
    } finally {
      vi.stubGlobal("Image", origImage);
    }
  });
});
