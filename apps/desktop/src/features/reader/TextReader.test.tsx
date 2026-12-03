import { screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { renderWithProviders } from "@/test/testUtils";
import { TextReader } from "./TextReader";

describe("TextReader", () => {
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
  });
});
