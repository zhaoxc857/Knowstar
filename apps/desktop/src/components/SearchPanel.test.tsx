import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type SearchHit } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { SearchPanel } from "./SearchPanel";

const HITS: SearchHit[] = [
  {
    chunkId: "c14",
    materialId: "m1",
    materialTitle: "Ch5",
    courseId: "k1",
    sectionId: "s14",
    sectionTitle: "辛钦大数定律",
    pageStart: 14,
    pageEnd: 14,
    bboxJson: null,
    snippet: "辛钦大数定律内容",
    score: 0.95,
  },
  {
    chunkId: "c2",
    materialId: "m1",
    materialTitle: "Ch5",
    courseId: "k1",
    sectionId: "s2",
    sectionTitle: "大数定律的产生",
    pageStart: 2,
    pageEnd: 2,
    bboxJson: null,
    snippet: "大数定律背景",
    score: 0.42,
  },
  {
    chunkId: "c8",
    materialId: "m1",
    materialTitle: "Ch5",
    courseId: "k1",
    sectionId: "s8",
    sectionTitle: "切比雪夫大数定律",
    pageStart: 8,
    pageEnd: 9,
    bboxJson: null,
    snippet: "切比雪夫不等式推导",
    score: 0.78,
  },
];

describe("SearchPanel", () => {
  afterEach(() => {
    vi.restoreAllMocks();
  });

  it("keeps the source coordinates when typesetting formulas in search results", async () => {
    const result = { ...HITS[0], sectionTitle: "大数定律 $X_i^2$" };
    vi.spyOn(api, "ragSearch").mockResolvedValue([result]);
    const go = vi.fn();
    renderWithProviders(<SearchPanel materialId="m1" onSelectHit={go} />);
    fireEvent.change(screen.getByLabelText("检索与引用"), { target: { value: "大数定律" } });
    fireEvent.click(screen.getByRole("button", { name: "检索" }));
    const hit = (await screen.findByText(result.snippet)).closest("button")!;
    expect(hit.querySelector("msubsup")).not.toBeNull();
    fireEvent.click(hit);
    expect(go).toHaveBeenCalledWith(result);
  });

  it("sorts search results by page ascending by default and supports switching to relevance", async () => {
    vi.spyOn(api, "ragSearch").mockResolvedValue(HITS);

    renderWithProviders(<SearchPanel materialId="m1" onSelectHit={vi.fn()} />);

    fireEvent.change(screen.getByLabelText("检索与引用"), { target: { value: "大数定律" } });
    fireEvent.click(screen.getByRole("button", { name: "检索" }));

    await waitFor(() => expect(screen.getByText("大数定律的产生")).toBeInTheDocument());

    const getOrderedTitles = () =>
      screen
        .getAllByRole("button")
        .filter((b) => b.textContent?.includes("大数定律"))
        .map((b) => b.textContent ?? "");

    const byPage = getOrderedTitles();
    expect(byPage[0]).toContain("第 2 页");
    expect(byPage[1]).toContain("第 8-9 页");
    expect(byPage[2]).toContain("第 14 页");

    fireEvent.click(screen.getByRole("button", { name: "按相关度" }));
    const byRelevance = getOrderedTitles();
    expect(byRelevance[0]).toContain("第 14 页");
    expect(byRelevance[1]).toContain("第 8-9 页");
    expect(byRelevance[2]).toContain("第 2 页");
  });

  it("disables search and renders notice when disabledReason is provided", () => {
    renderWithProviders(
      <SearchPanel materialId="m1" disabledReason="索引未完成" onSelectHit={vi.fn()} />,
    );
    expect(screen.getByTestId("search-not-ready")).toHaveTextContent("索引未完成");
    expect(screen.getByLabelText("检索与引用")).toBeDisabled();
  });

  it("ignores stale out-of-order search responses and clears results when scope changes", async () => {
    let resolveSlow!: (hits: SearchHit[]) => void;
    let callIdx = 0;
    vi.spyOn(api, "ragSearch").mockImplementation(() => {
      callIdx += 1;
      if (callIdx === 1) {
        return new Promise<SearchHit[]>((resolve) => {
          resolveSlow = resolve;
        });
      }
      return Promise.resolve([HITS[0]]);
    });

    const { rerender } = renderWithProviders(
      <SearchPanel materialId="m1" onSelectHit={vi.fn()} />,
    );

    const input = screen.getByLabelText("检索与引用");
    fireEvent.change(input, { target: { value: "slow query" } });
    fireEvent.submit(input.closest("form")!);

    fireEvent.change(input, { target: { value: "fast query" } });
    fireEvent.submit(input.closest("form")!);

    expect(await screen.findByText("辛钦大数定律")).toBeInTheDocument();

    // Resolve the older slow query AFTER the fast query succeeded -> must be ignored
    await act(async () => {
      resolveSlow([HITS[1]]);
    });
    expect(screen.queryByText("大数定律的产生")).not.toBeInTheDocument();
    expect(screen.getByText("辛钦大数定律")).toBeInTheDocument();

    // Switching materialId clears old hits immediately
    rerender(<SearchPanel materialId="m2" onSelectHit={vi.fn()} />);
    await waitFor(() => expect(screen.queryByText("辛钦大数定律")).not.toBeInTheDocument());
  });
});
