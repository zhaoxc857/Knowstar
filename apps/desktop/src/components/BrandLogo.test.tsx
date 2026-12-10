import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { BrandLogo } from "./BrandLogo";

describe("BrandLogo", () => {
  it("renders the SVG brand mark with optional bilingual wordmark and subtitle", () => {
    const { rerender } = render(<BrandLogo size="sm" />);
    const logo = screen.getByTestId("brand-logo");
    const svg = logo.querySelector("svg");
    expect(svg).toBeInTheDocument();
    expect(svg).toHaveAttribute("viewBox", "0 0 512 512");
    expect(screen.queryByText(/智星/)).not.toBeInTheDocument();
    expect(screen.queryByText(/KnowStar/)).not.toBeInTheDocument();

    rerender(<BrandLogo size="lg" showWordmark subtitle="AI Studio" />);
    expect(screen.getByText(/KnowStar/)).toBeInTheDocument();
    expect(screen.getByText(/智星/)).toBeInTheDocument();
    expect(screen.getByText("AI Studio")).toBeInTheDocument();
    expect(screen.getByTestId("brand-wordmark").textContent).toBe("智星·KnowStar");
  });

  it("supports xs/sm/md/lg icon sizes and wordmarkOrder switching", () => {
    const { rerender } = render(
      <BrandLogo size="xs" showWordmark wordmarkOrder="zh-first" />,
    );
    expect(screen.getByTestId("brand-logo").querySelector("svg")).toHaveClass("size-6");
    expect(screen.getByTestId("brand-wordmark").textContent).toBe("智星·KnowStar");

    rerender(<BrandLogo size="sm" showWordmark wordmarkOrder="en-first" />);
    expect(screen.getByTestId("brand-logo").querySelector("svg")).toHaveClass("size-7");
    expect(screen.getByTestId("brand-wordmark").textContent).toBe("KnowStar·智星");

    rerender(<BrandLogo size="md" />);
    expect(screen.getByTestId("brand-logo").querySelector("svg")).toHaveClass("size-9");

    rerender(<BrandLogo size="lg" />);
    expect(screen.getByTestId("brand-logo").querySelector("svg")).toHaveClass("size-12");
  });

  it("isolates SVG gradient defs with unique useId() prefixes across multiple instances", () => {
    const { container } = render(
      <div>
        <BrandLogo size="sm" showWordmark />
        <BrandLogo size="lg" showWordmark wordmarkOrder="en-first" />
      </div>,
    );

    const defsElements = Array.from(container.querySelectorAll("svg defs [id]"));
    expect(defsElements.length).toBeGreaterThanOrEqual(20);
    const ids = defsElements.map((el) => el.id);
    expect(new Set(ids).size).toBe(ids.length);

    // Every url(#...) reference inside an SVG must resolve within that same SVG instance.
    const svgs = Array.from(container.querySelectorAll("svg"));
    expect(svgs).toHaveLength(2);
    for (const svg of svgs) {
      const localIds = new Set(
        Array.from(svg.querySelectorAll("defs [id]")).map((el) => el.id),
      );
      const urlAttrs = Array.from(svg.querySelectorAll("[fill^='url(#'], [stroke^='url(#']"));
      expect(urlAttrs.length).toBeGreaterThan(0);
      for (const node of urlAttrs) {
        for (const attrName of ["fill", "stroke"]) {
          const val = node.getAttribute(attrName);
          if (val?.startsWith("url(#")) {
            const refId = val.slice(5, -1);
            expect(localIds.has(refId)).toBe(true);
          }
        }
      }
    }
  });
});
