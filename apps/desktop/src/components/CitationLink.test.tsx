import { fireEvent, render, screen } from "@testing-library/react";
import { Route, useLocation, useParams } from "react-router";
import { describe, expect, it, vi } from "vitest";
import type { ResolvedChunk } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { CitationLink } from "./CitationLink";

const SAMPLE_CHUNK: ResolvedChunk = {
  chunkId: "ck_la_04",
  materialId: "m_la",
  materialTitle: "Linear Algebra",
  sectionId: "sec_eigen",
  sectionTitle: "Chapter 5: Eigenvalues",
  pageStart: 12,
  pageEnd: 13,
  bboxJson: null,
  snippet: "An eigenvector satisfies Av = lambda v for a nonzero vector v.",
};

function ReaderRouteSpy() {
  const { materialId } = useParams<{ materialId: string }>();
  const location = useLocation();
  return (
    <div data-testid="reader-route-spy">
      {materialId}
      {location.search}
    </div>
  );
}

describe("CitationLink", () => {
  it("renders the complete section formula and the cited excerpt on focus", () => {
    const source = { ...SAMPLE_CHUNK, sectionTitle: "第 1 节 $Q_0^{n+1}$", snippet: "上限 10^{-3}" };
    render(<CitationLink chunkId="ck_la_04" label="p. 12" resolved={source} />);
    fireEvent.focus(screen.getByTestId("citation-link-trigger"));
    const tooltip = screen.getByRole("tooltip");
    expect(tooltip.querySelector("msubsup")).not.toBeNull();
    expect(tooltip.querySelector("msup")).not.toBeNull();
    expect(tooltip.querySelector(".katex-error")).toBeNull();
  });

  it("renders safely outside MemoryRouter without crashing", () => {
    render(<CitationLink chunkId="ck_la_04" label="p. 12" resolved={SAMPLE_CHUNK} />);
    const trigger = screen.getByTestId("citation-link-trigger");
    expect(trigger).toHaveTextContent("[p. 12]");

    fireEvent.mouseEnter(trigger);
    const tooltip = screen.getByRole("tooltip");
    expect(tooltip).toHaveTextContent("Linear Algebra");
    expect(tooltip).toHaveTextContent("Chapter 5: Eigenvalues");
    expect(tooltip).toHaveTextContent("第 12–13 页");
    expect(tooltip).toHaveTextContent(SAMPLE_CHUNK.snippet);

    fireEvent.keyDown(trigger, { key: "Escape" });
    expect(screen.queryByRole("tooltip")).not.toBeInTheDocument();
  });

  it("navigates to /reader/:materialId?page=N&chunkId=... on click inside Router", async () => {
    renderWithProviders(
      <CitationLink chunkId="ck_la_04" label="p. 12" resolved={SAMPLE_CHUNK} />,
      {
        route: "/doc",
        path: "/doc",
        extraRoutes: [
          <Route key="reader" path="/reader/:materialId" element={<ReaderRouteSpy />} />,
        ],
      },
    );

    fireEvent.click(screen.getByTestId("citation-link-trigger"));
    const spy = await screen.findByTestId("reader-route-spy");
    expect(spy).toHaveTextContent("m_la?page=12&chunkId=ck_la_04");
  });

  it("calls custom onNavigate when provided", () => {
    const onNavigate = vi.fn();
    render(
      <CitationLink
        chunkId="ck_la_04"
        label="p. 12"
        resolved={SAMPLE_CHUNK}
        onNavigate={onNavigate}
      />,
    );
    fireEvent.click(screen.getByTestId("citation-link-trigger"));
    expect(onNavigate).toHaveBeenCalledWith(SAMPLE_CHUNK);
  });

  it("renders disabled fallback pill with missing-source tooltip when chunk is unresolved", () => {
    renderWithProviders(<CitationLink chunkId="ck_missing" label="p. 99" resolved={null} />, {
      route: "/doc",
      path: "/doc",
      extraRoutes: [
        <Route key="reader" path="/reader/:materialId" element={<ReaderRouteSpy />} />,
      ],
    });

    const trigger = screen.getByTestId("citation-link-trigger");
    expect(trigger).toHaveAttribute("aria-disabled", "true");
    expect(trigger).toHaveAttribute("data-citation-missing", "true");
    expect(trigger).toHaveTextContent("[p. 99]");

    fireEvent.focus(trigger);
    expect(screen.getByRole("tooltip")).toHaveTextContent("引用来源不可用或对应资料已被删除");

    fireEvent.click(trigger);
    expect(screen.queryByTestId("reader-route-spy")).not.toBeInTheDocument();
  });
});
