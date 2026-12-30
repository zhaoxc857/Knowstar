import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, it, expect, vi } from "vitest";
import { Route, useLocation, useNavigate } from "react-router";
import * as pdf from "@/lib/pdf";
import i18n from "@/i18n";
import { api, type ArtifactDetail } from "@/lib/ipc";
import { decodeReviewMeta, decodeSourceList } from "@/lib/reviewIpc";
import source from "@/lib/review-fixtures/source.json";
import artifact from "@/lib/review-fixtures/artifact.json";
import { renderWithProviders } from "@/test/testUtils";
import { DocRenderer } from "@/components/DocRenderer";
import { reviewMetadata, useReviewReading } from "./reviewMeta";
import { ReviewCoverage } from "./ReviewSourceBlock";

const meta = decodeReviewMeta(artifact);
const rows = decodeSourceList(source);
const uri = "data:image/png;base64,QUJD";
const directive = (...keys: string[]) => ":::review-source\n" + JSON.stringify({ keys }) + "\n:::";
function Reader() {
  const loc = useLocation();
  const navigate = useNavigate();
  return <button onClick={() => navigate(-1)}>{loc.pathname + loc.search}</button>;
}
function Host({ id = "doc", value = meta, keys = ["alpha-8", "beta-14"] }) {
  const reading = useReviewReading();
  const review = reading.context(id, {
    summary: { id },
    metadataJson: JSON.stringify({ reviewV1: value }),
  } as ArtifactDetail);
  return (
    <>
      <ReviewCoverage review={review} />
      <DocRenderer content={directive(...keys)} review={review} />
    </>
  );
}
afterEach(() => {
  vi.restoreAllMocks();
});

it("loads only the requested slide with the original PDF layers, then releases the canvas", async () => {
  const destroy = vi.fn().mockResolvedValue(undefined);
  const cancel = vi.fn();
  const render = vi.fn().mockReturnValue({ cancel, promise: Promise.resolve() });
  const getPage = vi.fn().mockResolvedValue({
    getViewport: ({ scale }: { scale: number }) => ({ width: 960 * scale, height: 540 * scale }),
    render,
  });
  const open = vi.spyOn(pdf, "loadPdfDocument").mockReturnValue({
    destroy,
    promise: Promise.resolve({ numPages: 50, getPage }),
  } as unknown as ReturnType<typeof pdf.loadPdfDocument>);
  vi.spyOn(api, "reviewSourceList").mockResolvedValue(
    decodeSourceList([{ ...source[0], pdfPreview: true }, source[1]]),
  );
  const image = vi.spyOn(api, "reviewImageGet").mockRejectedValue(new Error("wrong reader"));
  renderWithProviders(<Host />);
  const page = await screen.findByTestId("review-show-page");
  expect(open).not.toHaveBeenCalled();
  fireEvent.click(page);
  const canvas = await screen.findByRole("img", { name: /数电甲/ });
  expect(canvas.tagName).toBe("CANVAS");
  expect(getPage).toHaveBeenCalledWith(8);
  expect(render).toHaveBeenCalledTimes(1);
  expect((canvas as HTMLCanvasElement).width).toBeLessThanOrEqual(2000);
  expect(image).not.toHaveBeenCalled();
  fireEvent.click(page);
  expect(destroy).toHaveBeenCalledOnce();
  expect(canvas).not.toBeInTheDocument();
});

it.each(["swatch", "invalid", "decode error"])("uses only a verified full page for a %s figure", async (kind) => {
  const destroy = vi.fn().mockResolvedValue(undefined);
  const getPage = vi.fn().mockResolvedValue({
    getViewport: ({ scale }: { scale: number }) => ({ width: 960 * scale, height: 540 * scale }),
    render: () => ({ cancel: vi.fn(), promise: Promise.resolve() }),
  });
  const open = vi.spyOn(pdf, "loadPdfDocument").mockReturnValue({
    destroy, promise: Promise.resolve({ numPages: 50, getPage }),
  } as unknown as ReturnType<typeof pdf.loadPdfDocument>);
  vi.spyOn(api, "reviewSourceList").mockResolvedValue(
    decodeSourceList([{ ...source[0], pdfPreview: true }, source[1]]),
  );
  vi.spyOn(api, "reviewImageGet").mockResolvedValue({ dataUri: kind === "invalid" ? "bad" : uri });
  renderWithProviders(<Host keys={["alpha-8"]} />);
  await screen.findByTestId("review-show-page");
  expect(open).not.toHaveBeenCalled();
  const images = screen.getByTestId("review-show-image");
  fireEvent.click(images);
  if (kind !== "invalid") {
    const img = await screen.findByRole("img");
    if (kind === "swatch") {
      Object.defineProperties(img, { naturalWidth: { value: 2 }, naturalHeight: { value: 2 } });
      fireEvent.load(img);
    } else fireEvent.error(img);
  }
  await waitFor(() => expect(getPage).toHaveBeenCalledWith(8));
  expect(open).toHaveBeenCalledOnce();
  expect((await screen.findByRole("img")).tagName).toBe("CANVAS");
  expect(screen.getByTestId(kind === "swatch" ? "review-fragment" : "review-damaged")).toBeVisible();
  fireEvent.click(images);
  expect(destroy).toHaveBeenCalledOnce();
});

it("does not show the wrong document when the PDF no longer matches the source", async () => {
  const getPage = vi.fn();
  vi.spyOn(pdf, "loadPdfDocument").mockReturnValue({
    destroy: vi.fn().mockResolvedValue(undefined),
    promise: Promise.resolve({ numPages: 49, getPage }),
  } as unknown as ReturnType<typeof pdf.loadPdfDocument>);
  vi.spyOn(api, "reviewSourceList").mockResolvedValue(
    decodeSourceList([{ ...source[0], pdfPreview: true }, source[1]]),
  );
  renderWithProviders(<Host />);
  fireEvent.click(await screen.findByTestId("review-show-page"));
  await screen.findByText(i18n.t("reader.pdfError"));
  expect(getPage).not.toHaveBeenCalled();
  expect(screen.getAllByTestId("review-original")[0]).toBeEnabled();
  expect(() => decodeSourceList([{ ...source[0], pdfPreview: "true" }])).toThrow();
});

it("verifies published identity and metadata before enabling any references", () => {
  const detail = (value: unknown) =>
    ({
      summary: { id: "doc" },
      metadataJson: JSON.stringify({ reviewV1: value }),
    }) as ArtifactDetail;
  expect(reviewMetadata("other", detail(meta))).toBeNull();
  expect(reviewMetadata("doc", detail({ ...meta, version: 2 }))).toBeNull();
  expect(
    reviewMetadata("doc", detail({ ...meta, refs: [{ ...meta.refs[0], page: 7 }] })),
  ).toBeNull();
  expect(reviewMetadata("doc", { ...detail(meta), metadataJson: "{" })).toBeNull();
  expect(reviewMetadata("doc", detail(meta))).toEqual(meta);
});

it("shows gaps in the collapsed publication summary even for pages with no reference", () => {
  const value = decodeReviewMeta({
    ...meta,
    refs: [meta.refs[0]],
    coverage: meta.coverage.map((c) =>
      c.page === 8 ? c : { ...c, state: c.page === 9 ? "unreadable" : "partial" },
    ),
  });
  renderWithProviders(<Host keys={[]} value={value} />);
  const summary = screen.getByTestId("review-coverage").querySelector("summary");
  expect(summary).toHaveTextContent("3/4");
  expect(summary).toHaveTextContent(i18n.t("review.v1.partial") + " 2");
  expect(summary).toHaveTextContent(i18n.t("review.v1.unreadable") + " 1");
  expect(screen.getByTestId("review-coverage-alpha")).toHaveTextContent(
    i18n.t("review.v1.unreadable") + " · 9",
  );
  expect(screen.queryByTestId("review-original")).toBeNull();
});

it("opens verified images only on demand in citation order, coverage is independent, links use mapped reader pages", async () => {
  vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
  const get = vi.spyOn(api, "reviewImageGet").mockResolvedValue({ dataUri: uri });
  renderWithProviders(<Host />, {
    extraRoutes: [<Route key="r" path="/reader/:id" element={<Reader />} />],
  });
  expect(screen.getByTestId("review-coverage-alpha")).toHaveTextContent("8–10");
  expect(screen.getByTestId("review-coverage-beta")).toHaveTextContent("14");
  const links = screen.getAllByTestId("review-original");
  expect(links.map((link) => link.textContent)).toEqual([
    expect.stringContaining(rows[0].title),
    expect.stringContaining(rows[1].title),
  ]);
  expect(get).not.toHaveBeenCalled();
  for (const button of screen.getAllByTestId("review-show-image")) fireEvent.click(button);
  await waitFor(() => expect(screen.getAllByRole("img")).toHaveLength(2));
  expect(get.mock.calls).toEqual([
    [{ materialId: "alpha", revision: "a1", imageId: "alpha-8-figure" }],
    [{ materialId: "beta", revision: "b1", imageId: "beta-figure" }],
  ]);
  await waitFor(() => expect(links[1]).toBeEnabled());
  fireEvent.click(links[1]);
  await screen.findByText("/reader/beta?page=13");
});
it("does not replace historical figures with new versions or follow stale links", async () => {
  vi.spyOn(api, "reviewSourceList").mockResolvedValue([{ ...rows[0], revision: "a2" }]);
  const get = vi.spyOn(api, "reviewImageGet").mockResolvedValue({ dataUri: uri });
  renderWithProviders(<Host keys={["alpha-8"]} />);
  await screen.findByTestId("review-unmapped");
  expect(screen.getByTestId("review-original")).toBeDisabled();
  fireEvent.click(screen.getByTestId("review-show-image"));
  await screen.findByRole("img");
  expect(get.mock.calls[0][0].revision).toBe("a1");
});
it("groups repeated page links, opens the least repeated figure first and keeps the others accessible", async () => {
  vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
  const get = vi.spyOn(api, "reviewImageGet").mockResolvedValue({ dataUri: uri });
  const a = meta.refs[0];
  const value = decodeReviewMeta({
    ...meta,
    refs: [
      { ...a, key: "text", imageId: null, chunkId: "a8" },
      a,
      { ...a, key: "drawing", imageId: "logic" },
      { ...meta.refs[1], imageId: a.imageId },
    ],
  });
  renderWithProviders(<Host keys={["text", "alpha-8", "drawing", "drawing"]} value={value} />);
  expect(screen.getAllByTestId("review-original")).toHaveLength(1);
  expect(get).not.toHaveBeenCalled();
  const toggle = screen.getByTestId("review-show-image");
  expect(toggle).toHaveTextContent("2");
  fireEvent.click(toggle);
  await screen.findByRole("img");
  expect(get).toHaveBeenCalledTimes(1);
  expect(get.mock.calls[0][0].imageId).toBe("logic");
  fireEvent.click(screen.getByRole("button", { name: i18n.t("review.v1.prevImage") }));
  await screen.findByRole("img");
  expect(get.mock.calls[1][0].imageId).toBe(a.imageId);
  fireEvent.click(toggle);
  expect(screen.queryByRole("img")).toBeNull();
});

it("isolates reused keys per artifact and preserves partial, unreadable and missing image states", async () => {
  vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
  let complete!: (res: { dataUri: string }) => void;
  const get = vi
    .spyOn(api, "reviewImageGet")
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    )
    .mockRejectedValue({ code: "review_image_unavailable", message: "" });
  const { rerender } = renderWithProviders(<Host keys={["alpha-8"]} />);
  fireEvent.click(screen.getByTestId("review-show-image"));
  await waitFor(() => expect(get).toHaveBeenCalledOnce());
  const updated = decodeReviewMeta({
    ...meta,
    refs: [{ ...meta.refs[3], key: "alpha-8", state: "partial" }],
    coverage: meta.coverage.map((c) => ({
      ...c,
      state: c.page === 14 ? "partial" : c.page === 9 ? "unreadable" : c.state,
    })),
  });
  rerender(<Host id="other" value={updated} keys={["alpha-8"]} />);
  await act(async () => complete({ dataUri: uri }));
  expect(screen.queryByRole("img")).toBeNull();
  expect(screen.getByTestId("review-original")).toHaveTextContent(rows[1].title);
  expect(screen.getByTestId("review-partial")).toBeInTheDocument();
  expect(screen.getByTestId("review-coverage-alpha")).toHaveTextContent("9");
  fireEvent.click(screen.getByTestId("review-show-image"));
  await screen.findByTestId("review-damaged");
});

it("restores the publication and scroll offset only on returning to its history entry", async () => {
  vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
  function HistoryHost() {
    const reading = useReviewReading();
    return (
      <main>
        <span>{reading.bookmark?.artifactId}</span>
        <Host id="publication-2" keys={["beta-14"]} />
      </main>
    );
  }
  renderWithProviders(<HistoryHost />, {
    extraRoutes: [<Route key="r" path="/reader/:id" element={<Reader />} />],
  });
  const link = screen.getByTestId("review-original");
  await waitFor(() => expect(link).toBeEnabled());
  screen.getByRole("main").scrollTop = 237;
  fireEvent.click(link);
  fireEvent.click(await screen.findByText("/reader/beta?page=13"));
  expect(await screen.findByText("publication-2")).toBeInTheDocument();
  expect(screen.getByRole("main").scrollTop).toBe(237);
});

it("returns to the same citation when nearby formulas and figures change the page height", async () => {
  vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
  let y = 410;
  const measure = HTMLButtonElement.prototype.getBoundingClientRect;
  vi.spyOn(HTMLButtonElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLButtonElement) {
    if (this.dataset.testid !== "review-original") return measure.call(this);
    const index = screen.getAllByTestId("review-original").indexOf(this);
    return new DOMRect(0, y + 300 * index - (this.closest("main")?.scrollTop ?? 0), 120, 24);
  });
  renderWithProviders(<main><Host /></main>, {
    extraRoutes: [<Route key="r" path="/reader/:id" element={<Reader />} />],
  });
  const link = screen.getAllByTestId("review-original")[1];
  await waitFor(() => expect(link).toBeEnabled());
  screen.getByRole("main").scrollTop = 410;
  fireEvent.click(link);
  const back = await screen.findByText("/reader/beta?page=13");
  y += 640;
  const frames: FrameRequestCallback[] = [];
  vi.spyOn(window, "requestAnimationFrame").mockImplementation((f) => frames.push(f));
  const advance = () => frames.splice(0).forEach((f) => f(0));
  fireEvent.click(back);
  const restored = screen.getAllByTestId("review-original")[1];
  const main = screen.getByRole("main");
  expect(restored.getBoundingClientRect().top).toBe(300);
  // A browser scroll-anchor correction isn't a user scroll. The deferred
  // page heights may still settle after initial layout and a paint.
  main.scrollTop += 60;
  y += 230;
  advance();
  expect(restored.getBoundingClientRect().top).toBe(300);
  y -= 410;
  advance();
  expect(restored.getBoundingClientRect().top).toBe(300);
  fireEvent.wheel(main);
  main.scrollTop += 90;
  advance();
  expect(restored.getBoundingClientRect().top).toBe(210);
});

it("distinguishes vector-only notices in the saved guide without fetching more source pages", async () => {
  const value = decodeReviewMeta({
    ...meta,
    refs: meta.refs.map((r) => ({ ...r, state: "partial" })),
    coverage: meta.coverage.map((c) => ({ ...c, state: "partial" })),
  });
  const vector = { state: "partial" as const, warnings: ["pdf_page_render", "vector_graphics"] };
  const get = vi.spyOn(api, "reviewSourceList").mockImplementation(async ({ materialIds }) => rows
    .filter((row) => materialIds.includes(row.materialId))
    .map((row) => ({
      ...row,
      revision: row.materialId === "beta" ? "newer" : row.revision,
      pages: row.pages.map((p) => ({
        ...p,
        ...vector,
        ...(p.page === 9 ? { recognized: true, warnings: ["bit_width_mismatch"] } : {}),
        ...(p.page === 10 ? { warnings: ["image_extraction_failed"] } : {}),
      })),
    })));
  renderWithProviders(<Host value={value} keys={["alpha-8", "alpha-9", "alpha-10", "beta-14"]} />);
  const cover = screen.getByTestId("review-coverage");
  await waitFor(() => expect(cover.querySelector("summary")).toHaveTextContent(
    i18n.t("review.v1.vectorCount", { n: 1 }),
  ));
  expect(cover.querySelector("summary")).toHaveTextContent(i18n.t("review.v1.partial") + " 2");
  expect(cover.querySelector("summary")).toHaveTextContent(i18n.t("review.v1.readCheckCount", { n: 1 }));
  const list = screen.getByTestId("review-source");
  expect(list).toHaveTextContent(i18n.t("review.v1.vectorRead"));
  expect(list).toHaveTextContent(i18n.t("review.v1.readCheck"));
  expect(list).toHaveTextContent(i18n.t("review.v1.bitWidthMismatch"));
  expect(screen.getByTestId("review-coverage-beta")).toHaveTextContent(i18n.t("review.v1.partial") + " · 14");
  expect(get).toHaveBeenCalledTimes(2);
});

it("keeps both page labels for the same image and distinguishes missing originals from unreadable pages", async () => {
  vi.spyOn(api, "reviewSourceList").mockResolvedValue([]);
  const get = vi.spyOn(api, "reviewImageGet").mockResolvedValue({ dataUri: uri });
  const value = decodeReviewMeta({
    ...meta,
    refs: [meta.refs[0], { ...meta.refs[1], imageId: meta.refs[0].imageId, state: "unreadable" }],
    coverage: meta.coverage.map((c) => (c.page === 9 ? { ...c, state: "unreadable" } : c)),
  });
  renderWithProviders(<Host keys={["alpha-9", "alpha-8"]} value={value} />);
  await waitFor(() => expect(screen.getAllByTestId("review-missing")).toHaveLength(2));
  expect(screen.getByTestId("review-unreadable")).toBeInTheDocument();
  expect(screen.getAllByTestId("review-original").map((el) => el.textContent)).toEqual([
    expect.stringContaining("9"),
    expect.stringContaining("8"),
  ]);
  for (const button of screen.getAllByTestId("review-show-image")) fireEvent.click(button);
  await waitFor(() => expect(screen.getAllByRole("img")).toHaveLength(2));
  expect(get).toHaveBeenCalledOnce();
});
