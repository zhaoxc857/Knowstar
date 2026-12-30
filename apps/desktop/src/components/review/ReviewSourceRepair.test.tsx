import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { api, type Material } from "@/lib/ipc";
import { decodeReviewQuote, decodeSourceList } from "@/lib/reviewIpc";
import source from "@/lib/review-fixtures/source.json";
import quote from "@/lib/review-fixtures/quote.json";
import { renderWithProviders } from "@/test/testUtils";
import { ReviewDocGeneratorForm } from "../ReviewDocGeneratorForm";

const rows = decodeSourceList(source);
const materials = rows.map((row, i) => ({
  id: row.materialId, title: row.title, pageCount: row.pageCount,
  kind: i === 0 ? "pptx" : "pdf", sha256: "hash-" + row.materialId,
  courseId: "c1", parseStatus: "ready",
}) as Material);

function setup(existing: string[] = [], extras: Material[] = []) {
  const indexed = new Set(existing);
  vi.spyOn(api, "skillList").mockResolvedValue([]);
  const list = vi.spyOn(api, "reviewSourceList").mockImplementation(async () =>
    [...rows.map((row) => indexed.has(row.materialId)
      ? row
      : { ...row, revision: "", pageCount: 0, pages: [], chapters: [] }),
      ...extras.filter((file) => file.parseStatus === "ready").map((file) => ({
        materialId: file.id, title: file.title, revision: file.id === "scan" ? "r" : "",
        pageCount: 0, pages: [], chapters: [],
      }))],
  );
  const repair = vi.spyOn(api, "materialRepairReviewSource").mockImplementation(async ({ id }) => {
    indexed.add(id);
  });
  const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
  const reindex = vi.spyOn(api, "materialReindex");
  const apply = vi.spyOn(api, "reviewPrepareApply");
  const start = vi.spyOn(api, "reviewStart");
  renderWithProviders(
    <ReviewDocGeneratorForm scopeKind="course" scopeId="c1" materials={[...materials, ...extras]} />,
  );
  return { repair, list, estimate, reindex, apply, start };
}

afterEach(() => vi.restoreAllMocks());

it("repairs missing pages sequentially on request and retries only the failed file", async () => {
  const { repair, list, estimate, reindex, apply, start } = setup();
  let fail!: (error: unknown) => void;
  repair.mockImplementationOnce(() => new Promise<void>((_, reject) => { fail = reject; }));
  const button = await screen.findByTestId("review-repair-index");
  expect(button).toHaveTextContent("补建本地索引（2 份）");
  expect(screen.getByTestId("review-rebuild-alpha")).toHaveAttribute("href", "/reader/alpha");
  expect(repair).not.toHaveBeenCalled();
  fireEvent.click(button);
  await screen.findByText(/正在补建 1 \/ 2/);
  expect(button).toBeDisabled();
  expect(repair.mock.calls).toEqual([[{ id: "alpha", sha256: "hash-alpha" }]]);
  fail({ code: "file_not_found", message: "" });
  expect(await screen.findByRole("alert")).toHaveTextContent("找不到文件");
  expect(repair.mock.calls[1][0]).toEqual({ id: "beta", sha256: "hash-beta" });
  expect(button).toHaveTextContent("重试补建（1 份）");
  expect(screen.getByTestId("review-use-ready")).not.toBeChecked();
  expect(estimate).not.toHaveBeenCalled();
  fireEvent.click(button);
  await waitFor(() => expect(screen.getByTestId("review-doc-start-btn")).toBeEnabled());
  expect(estimate.mock.calls.at(-1)?.[0].parts.map((p) => p.range.materialId)).toEqual(["alpha", "beta"]);
  expect(repair.mock.calls.map(([input]) => input.id)).toEqual(["alpha", "beta", "alpha"]);
  expect(list).toHaveBeenCalledTimes(3);
  expect(screen.queryByTestId("review-repair-index")).toBeNull();
  expect(reindex).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
  expect(start).not.toHaveBeenCalled();
});

it("preserves a custom page range and does not silently add the repaired file", async () => {
  const { estimate } = setup(["alpha"]);
  await screen.findByTestId("review-file-alpha");
  fireEvent.change(screen.getByTestId("review-to-alpha"), { target: { value: "5" } });
  fireEvent.click(screen.getByTestId("review-remove-alpha"));
  fireEvent.click(screen.getByTestId("review-repair-index"));
  await waitFor(() => expect(screen.getByTestId("review-doc-start-btn")).toBeEnabled());
  expect(screen.getByTestId("review-file-beta")).not.toBeChecked();
  expect(estimate.mock.calls.at(-1)?.[0].parts).toMatchObject([
    { range: { materialId: "alpha", startPage: 6, endPage: 50 } },
  ]);
});

it("separates unsupported, unreadable, importing and failed files from missing indexes", async () => {
  const { repair } = setup(["alpha", "beta"], [
    { ...materials[1], id: "docx", kind: "docx" },
    { ...materials[1], id: "scan" },
    { ...materials[1], id: "pending", parseStatus: "parsing" },
    { ...materials[1], id: "failed", parseStatus: "failed" },
  ]);
  await screen.findByText(/不支持按页生成/);
  expect(screen.getByText(/没有可读页/)).toBeVisible();
  expect(screen.getByText(/仍在导入/)).toBeVisible();
  expect(screen.getByText(/资料解析失败/)).toBeVisible();
  expect(screen.queryByTestId("review-repair-index")).toBeNull();
  expect(repair).not.toHaveBeenCalled();
});
