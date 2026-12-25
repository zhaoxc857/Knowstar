import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { BrandLogo } from "./BrandLogo";

describe("BrandLogo", () => {
  it("renders the SVG brand mark with optional bilingual wordmark and subtitle", () => {
    const { rerender } = render(<BrandLogo size="sm" />);
    const logo = screen.getByRole("img", { name: "智星 · KnowStar" });
    expect(logo).toHaveAttribute("src", "/logo.svg");
    expect(screen.queryByText(/智星/)).not.toBeInTheDocument();
    expect(screen.queryByText(/KnowStar/)).not.toBeInTheDocument();

    rerender(<BrandLogo size="lg" showWordmark subtitle="AI Studio" />);
    expect(logo).toHaveAttribute("alt", "");
    expect(screen.getByText(/KnowStar/)).toBeInTheDocument();
    expect(screen.getByText(/智星/)).toBeInTheDocument();
    expect(screen.getByText("AI Studio")).toBeInTheDocument();
    expect(screen.getByTestId("brand-wordmark").textContent).toBe("智星·KnowStar");
  });

  it("supports xs/sm/md/lg icon sizes and wordmarkOrder switching", () => {
    const { rerender } = render(
      <BrandLogo size="xs" showWordmark wordmarkOrder="zh-first" />,
    );
    expect(screen.getByTestId("brand-logo").querySelector("img")).toHaveClass("size-6");
    expect(screen.getByTestId("brand-wordmark").textContent).toBe("智星·KnowStar");

    rerender(<BrandLogo size="sm" showWordmark wordmarkOrder="en-first" />);
    expect(screen.getByTestId("brand-logo").querySelector("img")).toHaveClass("size-7");
    expect(screen.getByTestId("brand-wordmark").textContent).toBe("KnowStar·智星");

    rerender(<BrandLogo size="md" />);
    expect(screen.getByTestId("brand-logo").querySelector("img")).toHaveClass("size-9");

    rerender(<BrandLogo size="lg" />);
    expect(screen.getByTestId("brand-logo").querySelector("img")).toHaveClass("size-12");
  });

  it("uses the same vector file for the app and favicon, with self-contained gradients", () => {
    const desktop = resolve(import.meta.dirname, "../..");
    const html = readFileSync(resolve(desktop, "index.html"), "utf8");
    const parse = new DOMParser();
    const icon = parse.parseFromString(html, "text/html").querySelector('link[rel="icon"]');
    const { container } = render(<BrandLogo />);
    expect(container.querySelector("img")).toHaveAttribute("src", icon?.getAttribute("href"));
    const xml = readFileSync(resolve(desktop, "public/logo.svg"), "utf8");
    const svg = parse.parseFromString(xml, "image/svg+xml");
    expect(svg.documentElement.getAttribute("viewBox")).toBe("0 0 512 512");
    const ids = Array.from(svg.querySelectorAll("[id]"), (el) => el.id);
    expect(new Set(ids).size).toBe(ids.length);
    expect(svg.querySelector("linearGradient")).not.toBeNull();
    for (const [, target] of xml.matchAll(/(?:url\(#|xlink:href="#)([\w-]+)/g)) {
      expect(ids).toContain(target);
    }
  });
});
