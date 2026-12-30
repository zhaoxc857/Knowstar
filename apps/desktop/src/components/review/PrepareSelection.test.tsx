import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter } from "react-router";
import { afterEach, expect, it, vi } from "vitest";
import { api, type Material } from "@/lib/ipc";
import i18n from "@/i18n";
import * as pdf from "@/lib/pdf";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { createTestQueryClient } from "@/test/testUtils";
import { ReviewDocGeneratorForm } from "../ReviewDocGeneratorForm";
import {
  decodeApplyResult,
  decodePrepareQuote,
  decodeReviewQuote,
  decodeSourceList,
  type PrepareQuote,
} from "@/lib/reviewIpc";
import source from "@/lib/review-fixtures/source.json";
import quote from "@/lib/review-fixtures/quote.json";
import prepare from "@/lib/review-fixtures/prepare.json";

const rows = decodeSourceList(source);
const reply = decodePrepareQuote(prepare.quote, prepare.request);
const result = decodeApplyResult(prepare.result);
const get = (key: string) => screen.getByTestId("review-" + key);
const click = (key: string) => fireEvent.click(get(key));
const confirmation = () => screen.queryByTestId("review-prepare-apply");
function setup(extra = false, initial = rows) {
  const qc = createTestQueryClient();
  let current = extra
    ? [...rows, ...["c", "d"].map((materialId) => ({ ...rows[1], materialId }))]
    : initial;
  const list = vi.spyOn(api, "reviewSourceList").mockImplementation(async () => current);
  const materials = current.map(
    ({ materialId: id, title, pageCount }) =>
      ({ id, title, pageCount, courseId: "c1", parseStatus: "ready" }) as Material,
  );
  vi.spyOn(api, "skillList").mockResolvedValue([]);
  const draft = vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
  const estimate = vi.spyOn(api, "reviewPrepareEstimate").mockResolvedValue(reply);
  const apply = vi.spyOn(api, "reviewPrepareApply").mockResolvedValue(result);
  const save = vi.spyOn(api, "reviewChapterSave");
  const image = vi
    .spyOn(api, "reviewImageGet")
    .mockResolvedValue({ dataUri: "data:image/png;base64,AQID" });
  render(
    <QueryClientProvider client={qc}>
      <MemoryRouter>
        <ReviewDocGeneratorForm scopeId="c1" scopeKind="course" materials={materials} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
  click("more-toggle");
  return {
    qc,
    list,
    draft,
    estimate,
    apply,
    save,
    image,
    revise() {
      current = [
        {
          ...current[0],
          revision: "a2",
          chapters: [{ ...current[0].chapters[0], startPage: 21, endPage: 24 }],
        },
        ...current.slice(1),
      ];
      return current[0];
    },
  };
}
async function select() {
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  click("prepare-outline-alpha");
  click("prepare-outline-beta");
  click("prepare-page-alpha-48");
}
afterEach(() => vi.restoreAllMocks());

it("previews a vector-only full page before sending, separates prior receipts and only selects pending pages", async () => {
  const file = {
    ...source[0],
    pdfPreview: true,
    pages: source[0].pages.map((p) => ({
      ...p, state: [2, 3, 4].includes(p.page) ? "partial" : "ready", imageIds: [],
      warnings: ["pdf_page_render", "vector_graphics"],
      ...([3, 5].includes(p.page) && { recognized: true }),
    })),
  };
  const files = decodeSourceList([file]);
  const destroy = vi.fn().mockResolvedValue(undefined);
  const getPage = vi.fn().mockResolvedValue({
    getViewport: ({ scale }: { scale: number }) => ({ width: 960 * scale, height: 540 * scale }),
    render: () => ({ cancel: vi.fn(), promise: Promise.resolve() }),
  });
  const open = vi.spyOn(pdf, "loadPdfDocument").mockReturnValue({
    destroy,
    promise: Promise.resolve({ numPages: 50, getPage }),
  } as unknown as ReturnType<typeof pdf.loadPdfDocument>);
  const { image, estimate, apply, qc, revise } = setup(false, files);
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  expect(get("prepare-received-alpha")).toHaveTextContent("3, 5");
  expect(open).not.toHaveBeenCalled();
  click("prepare-pending");
  expect(get("prepare-ranges-alpha")).toHaveValue("2, 4");
  click("prepare-pdf-alpha");
  await waitFor(() => expect(getPage).toHaveBeenCalledWith(2));
  expect(get("prepare-preview-select")).toBeChecked();
  const zoom = await screen.findByTestId("review-prepare-zoom");
  expect(zoom).toHaveAttribute("aria-pressed", "false");
  fireEvent.click(zoom);
  expect(zoom).toHaveAttribute("aria-pressed", "true");
  expect(getPage).toHaveBeenCalledOnce();
  click("prepare-preview-next");
  await waitFor(() => expect(getPage).toHaveBeenCalledWith(3));
  expect(open).toHaveBeenCalledOnce();
  expect(destroy).not.toHaveBeenCalled();
  expect(await screen.findByTestId("review-prepare-zoom")).toHaveAttribute("aria-pressed", "false");
  expect(get("prepare-preview-select")).not.toBeChecked();
  click("prepare-preview-select");
  expect(get("prepare-ranges-alpha")).toHaveValue("2–4");
  expect(get("prepare-repeat")).toBeInTheDocument();
  expect(image).not.toHaveBeenCalled();
  expect(estimate).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
  revise();
  await act(async () => { await qc.invalidateQueries({ queryKey: ["reviewSourceList"] }); });
  await waitFor(() => expect(screen.queryByTestId("review-prepare-preview-next")).toBeNull());
  expect(destroy).toHaveBeenCalledOnce();
});

it("compares one receipt with its source, previews safe math and saves only on confirmation", async () => {
  const files = structuredClone(rows);
  Object.assign(files[0].pages[47], {
    state: "partial", recognized: true, imageIds: ["left"], warnings: ["image_mask", "bit_width_mismatch"],
  });
  const req = { materialId: "alpha", revision: files[0].revision, page: 48 };
  const text = [
    "$Q_3^{n+1}=\\overline{Q}$",
    "",
    "| LED | Pin |",
    "| --- | --- |",
    "| LED2 | F14 |",
    "",
    "![unsafe](https://example.org/p.png) [link](https://example.org) <img src=//example.org>",
  ].join("\n");
  const read = vi.spyOn(api, "reviewTranscriptGet").mockResolvedValue({ ...req, text, edited: false });
  const save = vi.spyOn(api, "reviewTranscriptSave").mockRejectedValueOnce({ code: "db_error" });
  const { revise, estimate, apply, image } = setup(false, files);
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  expect(read).not.toHaveBeenCalled();
  click("prepare-transcript-alpha");
  const view = await screen.findByTestId("review-transcript-preview");
  expect(read).toHaveBeenCalledWith(req);
  expect(read).toHaveBeenCalledOnce();
  expect(image).toHaveBeenCalledOnce();
  expect(view.querySelector("table")).toHaveTextContent("F14");
  expect(view.querySelector("msubsup")).not.toBeNull();
  expect(view.querySelector("mover")).not.toBeNull();
  expect(view.querySelector("img,a,.katex-error")).toBeNull();
  click("transcript-edit");
  expect(get("transcript-save")).toBeDisabled();
  expect(get("transcript-input")).toHaveValue(text);
  expect(get("mode-chapters")).toBeDisabled();
  expect(get("doc-start-btn")).toBeDisabled();
  for (const value of ["   ", "[unclear]", "我".repeat(21846)]) {
    fireEvent.change(get("transcript-input"), { target: { value } });
    expect(get("transcript-save")).toBeDisabled();
  }
  click("transcript-cancel");
  expect(get("mode-chapters")).toBeEnabled();
  expect(save).not.toHaveBeenCalled();
  click("transcript-edit");
  const corrected = text.replace("F14", "E14");
  fireEvent.change(get("transcript-input"), { target: { value: corrected } });
  await waitFor(() => expect(get("transcript-preview").querySelector("table")).toHaveTextContent("E14"));
  expect(get("prepare-transcript-alpha")).toBeDisabled();
  expect(get("prepare-skip")).toBeDisabled();
  click("transcript-save");
  await screen.findByTestId("review-transcript-error");
  expect(get("transcript-input")).toHaveValue(corrected);
  expect(save).toHaveBeenCalledTimes(1);
  save.mockImplementationOnce(async () => ({ ...req, text: corrected, revision: revise().revision, edited: true }));
  click("transcript-save");
  await screen.findByTestId("review-transcript-saved");
  expect(get("mode-chapters")).toBeEnabled();
  expect(screen.queryByTestId("review-transcript-input")).toBeNull();
  expect(save).toHaveBeenLastCalledWith({ req, text: corrected });
  expect(save).toHaveBeenCalledTimes(2);
  expect(estimate).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
});

it("opens the first incomplete transcript and cycles only through pages needing a check", async () => {
  const files = structuredClone(rows);
  for (const page of [3, 4, 47, 48]) {
    Object.assign(files[0].pages[page - 1], {
      state: [4, 48].includes(page) ? "partial" : "ready", recognized: true, imageIds: ["left"], warnings: [],
    });
  }
  const read = vi.spyOn(api, "reviewTranscriptGet").mockImplementation(async (req) => ({
    ...req, text: "Receipt " + req.page, edited: false,
  }));
  const { estimate, apply } = setup(false, files);
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  const summary = get("prepare-check-alpha");
  expect(summary).toHaveTextContent("4");
  expect(summary).toHaveTextContent("48");
  expect(summary).not.toHaveTextContent("47");
  expect(read).not.toHaveBeenCalled();
  click("prepare-transcript-alpha");
  expect(await screen.findByTestId("review-transcript-preview")).toHaveTextContent("Receipt 4");
  const list = get("transcript-page") as HTMLSelectElement;
  expect(list.options[1].textContent).toContain(i18n.t("review.v1.readCheck"));
  expect(list.options[0].textContent).not.toContain(i18n.t("review.v1.readCheck"));
  for (const page of [48, 4]) {
    click("transcript-next-check");
    await waitFor(() => expect(get("transcript-preview")).toHaveTextContent("Receipt " + page));
  }
  expect(read.mock.calls.map(([arg]) => arg.page)).toEqual([4, 48, 4]);
  click("transcript-edit");
  expect(get("transcript-next-check")).toBeDisabled();
  expect(estimate).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
});

it("selects unclear spans in the local draft, accounts for CRLF and never saves on navigation", async () => {
  const files = structuredClone(rows);
  Object.assign(files[0].pages[47], {
    state: "partial", recognized: true, imageIds: ["left"], warnings: ["image_mask"],
  });
  const text = "图一 🔎\r\n$Q_3^{n+1}$ [unclear]\r\n\r\n图二 [UNCLEAR]。";
  vi.spyOn(api, "reviewTranscriptGet").mockImplementation(async (req) => ({ ...req, text, edited: false }));
  const save = vi.spyOn(api, "reviewTranscriptSave");
  const { estimate, apply } = setup(false, files);
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  click("prepare-transcript-alpha");
  await screen.findByTestId("review-transcript-preview");
  expect(get("transcript-find")).toHaveTextContent("2");
  click("transcript-find");
  const input = get("transcript-input") as HTMLTextAreaElement;
  const selected = () => input.value.slice(input.selectionStart, input.selectionEnd);
  expect(input).toHaveFocus();
  expect(selected()).toBe("[unclear]");
  expect(get("transcript-save")).toBeDisabled();
  click("transcript-find");
  expect(selected()).toBe("[UNCLEAR]");
  click("transcript-find");
  expect(selected()).toBe("[unclear]");
  fireEvent.change(input, { target: { value: text.replace("[unclear]", "1") } });
  expect(get("transcript-find")).toHaveTextContent("1");
  click("transcript-find");
  expect(selected()).toBe("[UNCLEAR]");
  fireEvent.change(input, { target: { value: text.replace(/\[unclear\]/gi, "1") } });
  expect(screen.queryByTestId("review-transcript-find")).toBeNull();
  click("transcript-cancel");
  expect(get("transcript-find")).toHaveTextContent("2");
  expect(get("transcript-preview").querySelector("msubsup")).not.toBeNull();
  expect(save).not.toHaveBeenCalled();
  expect(estimate).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
});

it("allows navigation among recognized pages only and drops a late answer from another page", async () => {
  const files = structuredClone(rows);
  for (const page of [3, 48]) {
    Object.assign(files[0].pages[page - 1], {
      state: "ready", recognized: true, imageIds: ["left"], warnings: [],
    });
  }
  let finish!: () => void;
  const read = vi.spyOn(api, "reviewTranscriptGet").mockImplementation(async (req) => {
    if (req.page === 3) await new Promise<void>((resolve) => { finish = resolve; });
    return { ...req, text: "Receipt " + req.page, edited: req.page === 48 };
  });
  const { estimate, apply } = setup(false, files);
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  click("prepare-transcript-alpha");
  await waitFor(() => expect(read).toHaveBeenCalledWith(expect.objectContaining({ page: 3 })));
  click("prepare-preview-next");
  expect(await screen.findByTestId("review-transcript-preview")).toHaveTextContent("Receipt 48");
  expect(get("transcript-mark")).toBeInTheDocument();
  await act(async () => finish());
  expect(get("transcript-preview")).toHaveTextContent("Receipt 48");
  expect(read).toHaveBeenCalledTimes(2);
  expect(estimate).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
});

it("identifies uncertain bit widths by page while keeping the receipt out of recommended retries", async () => {
  const files = structuredClone(rows);
  Object.assign(files[0].pages[47], {
    state: "partial", recognized: true, warnings: ["image_mask", "bit_width_mismatch"],
  });
  const { image, estimate } = setup(false, files);
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  expect(get("prepare-bits-alpha")).toHaveTextContent(i18n.t("review.v1.bitWidthMismatch"));
  expect(get("prepare-bits-alpha")).toHaveTextContent("48");
  expect(get("prepare-page-alpha-48")).not.toBeChecked();
  expect(screen.queryByTestId("review-prepare-pending")).toBeNull();
  expect(image).not.toHaveBeenCalled();
  expect(estimate).not.toHaveBeenCalled();
});

it("does not expose or accept recognition content in the page index", () => {
  for (const v of [false, null, "secret", 1]) {
    const file = { ...source[0], pages: [{ ...source[0].pages[0], recognized: v }, ...source[0].pages.slice(1)] };
    expect(() => decodeSourceList([file])).toThrow();
  }
  const hidden = { ...source[1], pages: source[1].pages.map((p) =>
    p.state === "hidden" ? { ...p, recognized: true } : p) };
  expect(() => decodeSourceList([hidden])).toThrow();
});

it("selects exact eligible physical ranges in long files and invalidates the quote on edits", async () => {
  const files = structuredClone(rows);
  for (const page of files[0].pages) {
    page.warnings = ["pdf_page_render"];
    page.state = page.page === 7 ? "hidden" : page.page === 22 ? "unreadable" : "partial";
  }
  const { estimate, apply, image } = setup(false, files);
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  const edit = get("prepare-ranges-alpha");
  const change = (value: string) => fireEvent.change(edit, { target: { value } });
  expect(screen.queryByTestId("review-prepare-page-alpha-48")).toBeNull();
  expect(edit).toHaveValue("");
  click("prepare-unreadable");
  expect(edit).toHaveValue("22");
  change("１，３–５、4, 48");
  expect(image).not.toHaveBeenCalled();
  expect(estimate).not.toHaveBeenCalled();
  click("prepare-estimate");
  await screen.findByTestId("review-prepare-apply");
  expect(estimate.mock.calls).toEqual([
    [{ items: [{ materialId: "alpha", revision: "a1", outline: false, pages: [1, 3, 4, 5, 48] }] }],
  ]);
  for (const invalid of ["1,6–8", "8-5", "0", "2,,4", "5,7", "3:6", "1-100000000", "1-"]) {
    change(invalid);
    expect(edit).toHaveAttribute("aria-invalid", "true");
    expect(confirmation()).toBeNull();
    expect(get("prepare-estimate")).toBeDisabled();
  }
  change("5, 22");
  click("prepare-show-alpha");
  expect(get("prepare-page-alpha-22")).toBeChecked();
  expect(screen.queryByTestId("review-prepare-page-alpha-7")).toBeNull();
  click("prepare-page-alpha-4");
  expect(edit).toHaveValue("4–5, 22");
  expect(get("prepare-estimate")).toBeEnabled();
  expect(estimate).toHaveBeenCalledOnce();
  expect(apply).not.toHaveBeenCalled();
});

it("quotes two of four outlines and only physical page 48, shows every target, then re-quotes failures with the refreshed revision", async () => {
  const { list, estimate, apply, revise, draft } = setup(true);
  await waitFor(() => expect(get("doc-start-btn")).toBeEnabled());
  const multi = structuredClone(reply);
  multi.lines[1].targets.push({ providerId: "local-mock", modelId: "other" });
  estimate
    .mockResolvedValueOnce(multi)
    .mockResolvedValueOnce({ ...reply, quoteId: "new", digest: "new-d", lines: [reply.lines[1]] });
  await select();
  expect(estimate).not.toHaveBeenCalled();
  click("prepare-estimate");
  await screen.findByTestId("review-prepare-apply");
  expect(estimate.mock.calls).toEqual([[prepare.request]]);
  const lines = screen.getAllByTestId("review-prepare-line");
  expect(lines).toHaveLength(3);
  expect(lines[0]).toHaveTextContent(/200.*500.*0.0200/);
  expect(lines[1]).toHaveTextContent(/local-mock.*image.*other/);
  expect(get("prepare-unknown")).toBeInTheDocument();
  expect(get("doc-start-btn")).toBeEnabled();
  expect(draft).toHaveBeenCalledOnce();
  expect(apply).not.toHaveBeenCalled();
  revise();
  click("prepare-apply");
  await screen.findByTestId("review-prepare-failed");
  expect(apply.mock.calls).toEqual([[prepare.apply]]);
  expect(list).toHaveBeenCalledTimes(2);
  expect(get("prepare-done")).toHaveTextContent(rows[0].title);
  expect(get("prepare-skipped")).toHaveTextContent(rows[1].title);
  expect(get("prepare-outline-alpha")).not.toBeChecked();
  expect(get("prepare-outline-beta")).not.toBeChecked();
  expect(get("prepare-page-alpha-48")).toBeChecked();
  expect(confirmation()).toBeNull();
  expect(estimate).toHaveBeenCalledOnce();
  expect(get("doc-start-btn")).toBeDisabled();
  click("prepare-estimate");
  await screen.findByTestId("review-prepare-apply");
  expect(estimate).toHaveBeenLastCalledWith({
    items: [{ materialId: "alpha", revision: "a2", outline: false, pages: [48] }],
  });
  expect(apply).toHaveBeenCalledOnce();
  apply.mockResolvedValueOnce({ items: [{ ...result.items[1], status: "done", code: null }] });
  click("prepare-apply");
  await waitFor(() => expect(apply).toHaveBeenLastCalledWith({ quoteId: "new", digest: "new-d" }));
  await screen.findByTestId("review-prepare-done");
  expect(get("prepare-page-alpha-48")).not.toBeChecked();
});

it("keeps layer recovery outside the page scroller and lets the user inspect the same original before choosing", async () => {
  const files = structuredClone(rows);
  const file = files[0];
  file.pdfPreview = true;
  file.pages[47].warnings = ["image_mask", "pdf_page_render"];
  file.pages[0].state = "partial";
  file.pages[0].warnings = ["vector_graphics", "pdf_page_render"];
  const getPage = vi.fn().mockResolvedValue({
    getViewport: () => ({ width: 960, height: 540 }),
    render: () => ({ cancel: vi.fn(), promise: Promise.resolve() }),
  });
  vi.spyOn(pdf, "loadPdfDocument").mockReturnValue({
    destroy: vi.fn().mockResolvedValue(undefined),
    promise: Promise.resolve({ numPages: 50, getPage }),
  } as unknown as ReturnType<typeof pdf.loadPdfDocument>);
  const { image, estimate, apply, qc, revise } = setup(false, files);
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  expect(get("prepare-pending").parentElement).toHaveTextContent(i18n.t("review.v1.pickWithVectors", { n: 2, vectors: 1 }));
  click("prepare-priority");
  expect(get("prepare-page-alpha-48")).toBeChecked();
  expect(get("prepare-page-alpha-1")).not.toBeChecked();
  click("prepare-preview-alpha-48");
  const figures = await screen.findByTestId("review-prepare-layers");
  expect(get("prepare-page-alpha-48").closest(".overflow-auto")).not.toContainElement(figures);
  expect(get("prepare-preview-select")).toBeChecked();
  expect(get("prepare-pdf-alpha")).toHaveAttribute("aria-expanded", "false");
  await waitFor(() => expect(image).toHaveBeenCalledTimes(2));
  expect(getPage).not.toHaveBeenCalled();
  click("prepare-original");
  expect(screen.queryByTestId("review-prepare-layers")).toBeNull();
  await waitFor(() => expect(getPage).toHaveBeenCalledWith(48));
  expect(get("prepare-pdf-alpha-48")).toHaveAttribute("aria-expanded", "true");
  expect(get("prepare-preview-select")).toBeChecked();
  click("prepare-preview-alpha-48");
  click("prepare-preview-select");
  expect(get("prepare-page-alpha-48")).not.toBeChecked();
  expect(estimate).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
  revise();
  await act(async () => { await qc.invalidateQueries({ queryKey: ["reviewSourceList"] }); });
  await waitFor(() => expect(screen.queryByTestId("review-prepare-layers")).toBeNull());
});

it("loads a bounded group of embedded layers at a time and never resends them", async () => {
  const files = structuredClone(rows);
  const ids = Array.from({ length: 332 }, (_, i) => "layer-" + i);
  files[0].pages[47].imageIds = ids;
  const { image, estimate, apply } = setup(false, files);
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  click("prepare-preview-alpha-48");
  await waitFor(() => expect(screen.getAllByRole("img")).toHaveLength(4));
  expect(image).toHaveBeenCalledTimes(4);
  expect(get("figure-previous")).toBeDisabled();
  click("figure-next");
  await waitFor(() => expect(image).toHaveBeenCalledTimes(8));
  expect(image.mock.calls.map(([req]) => req.imageId)).toEqual(ids.slice(0, 8));
  expect(get("figure-previous")).toBeEnabled();
  expect(get("figure-position")).toHaveTextContent("5–8 / 332");
  expect(estimate).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
});

it("previews every selected page image locally on demand, batches eligible targets separately and skips without writing", async () => {
  const { image, estimate, apply, save } = setup();
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  click("prepare-all-pages");
  expect(get("prepare-page-alpha-48")).toBeChecked();
  expect(get("prepare-outline-alpha")).not.toBeChecked();
  expect(screen.queryByTestId("review-prepare-page-beta-2")).toBeNull();
  expect(screen.queryByTestId("review-prepare-page-alpha-1")).toBeNull();
  click("prepare-all-outlines");
  expect(get("prepare-outline-beta")).toBeChecked();
  expect(image).not.toHaveBeenCalled();
  click("prepare-preview-alpha-48");
  await waitFor(() => expect(screen.getAllByRole("img")).toHaveLength(2));
  expect(image.mock.calls).toEqual(
    ["left", "right"].map((imageId) => [{ materialId: "alpha", revision: "a1", imageId }]),
  );
  click("prepare-skip");
  expect(estimate).not.toHaveBeenCalled();
  expect(apply).not.toHaveBeenCalled();
  expect(save).not.toHaveBeenCalled();
  click("scope-custom-btn");
  expect(get("partial-alpha")).toHaveTextContent("48");
});

it("offers an on-demand PDF page without embedded artwork and quotes only the selected page", async () => {
  const scanned = structuredClone(rows);
  scanned[0].pages[0] = {
    ...scanned[0].pages[0],
    state: "partial",
    warnings: ["vector_graphics", "pdf_page_render"],
  };
  scanned[0].pages[47].warnings = ["image_mask", "pdf_page_render"];
  const { estimate, image } = setup(false, scanned);
  estimate.mockResolvedValueOnce({ ...reply, lines: [{ ...reply.lines[1], page: 1 }] });
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  expect(get("prepare-render-alpha-1")).toBeInTheDocument();
  expect(get("prepare-render-alpha-48")).toBeInTheDocument();
  expect(get("prepare-page-alpha-1")).not.toBeChecked();
  expect(screen.queryByTestId("review-prepare-preview-alpha-1")).toBeNull();
  click("prepare-page-alpha-1");
  click("prepare-estimate");
  await screen.findByTestId("review-prepare-apply");
  expect(estimate.mock.calls).toEqual([
    [{ items: [{ materialId: "alpha", revision: "a1", outline: false, pages: [1] }] }],
  ]);
  expect(image).not.toHaveBeenCalled();
});

it("offers a scan with only a page render for recognition without an embedded image preview", async () => {
  const scanned = structuredClone(rows);
  scanned[0].pages[0] = { ...scanned[0].pages[0], state: "unreadable", warnings: ["page_render"] };
  scanned[1].pages[1].warnings = ["page_render"];
  const { estimate, image } = setup(false, scanned);
  estimate.mockResolvedValueOnce({ ...reply, lines: [{ ...reply.lines[1], page: 1 }] });
  fireEvent.click(await screen.findByTestId("review-prepare-open"));
  expect(screen.queryByTestId("review-prepare-page-beta-2")).toBeNull();
  expect(screen.queryByTestId("review-prepare-preview-alpha-1")).toBeNull();
  click("prepare-page-alpha-1");
  expect(get("prepare-render-alpha-1")).toBeInTheDocument();
  expect(get("prepare-figures-alpha-48")).toBeInTheDocument();
  click("prepare-estimate");
  await screen.findByTestId("review-prepare-apply");
  expect(estimate.mock.calls).toEqual([
    [{ items: [{ materialId: "alpha", revision: "a1", outline: false, pages: [1] }] }],
  ]);
  expect(image).not.toHaveBeenCalled();
});

it("discards A-B-A, provider, closed and old workspace quotes", async () => {
  const { qc, estimate, apply } = setup();
  let resolve!: (value: PrepareQuote) => void;
  estimate.mockImplementationOnce(() => new Promise<PrepareQuote>((r) => (resolve = r)));
  await select();
  click("prepare-estimate");
  await waitFor(() => expect(estimate).toHaveBeenCalledOnce());
  click("prepare-outline-alpha");
  click("prepare-outline-alpha");
  await act(async () => resolve(reply));
  expect(confirmation()).toBeNull();
  click("prepare-estimate");
  await screen.findByTestId("review-prepare-apply");
  act(() => {
    qc.setQueryData(["providers"], [{ id: "new-model" }]);
  });
  expect(confirmation()).toBeNull();
  click("prepare-estimate");
  await screen.findByTestId("review-prepare-apply");
  click("prepare-skip");
  expect(confirmation()).toBeNull();
  await select();
  click("prepare-estimate");
  await screen.findByTestId("review-prepare-apply");
  act(() => materialImportQueue(qc).workspace.setState({ generation: 9 }));
  expect(confirmation()).toBeNull();
  expect(apply).not.toHaveBeenCalled();
});

it("marks a fully recovered page separately from free model calls and still requires confirmation", async () => {
  const { estimate, apply } = setup();
  const recovered = structuredClone(reply);
  recovered.lines[0].costCny = 0;
  recovered.lines[1] = {
    ...reply.lines[1],
    promptTokens: 0,
    completionTokens: 0,
    costCny: 0,
    targets: [],
  };
  estimate.mockResolvedValueOnce(decodePrepareQuote(recovered, prepare.request));
  await select();
  click("prepare-estimate");
  const button = await screen.findByTestId("review-prepare-apply");
  const lines = screen.getAllByTestId("review-prepare-line");
  expect(screen.getAllByTestId("review-prepare-recovered")).toHaveLength(1);
  expect(lines[1]).toHaveTextContent(i18n.t("review.v1.recovered"));
  expect(lines[1]).toHaveTextContent("0.0000");
  expect(lines[1]).not.toHaveTextContent("local-mock");
  expect(lines[0]).toHaveTextContent("local-mock");
  expect(apply).not.toHaveBeenCalled();
  fireEvent.click(button);
  await waitFor(() => expect(apply.mock.calls).toEqual([[prepare.apply]]));
});

it.each([
  { code: "review_image_unavailable", message: "prepare:1:48", file: 0, page: 48 },
  { code: "review_prepare_unavailable", message: "prepare:2:0", file: 1, page: null },
])(
  "locates the blocked estimate item $message and clears it on selection change",
  async ({ code, message, file, page }) => {
    const { estimate, apply } = setup();
    estimate
      .mockRejectedValueOnce({ code, message })
      .mockRejectedValueOnce({ code, message: "prepare:1:48" });
    await select();
    click("prepare-estimate");
    const error = await screen.findByTestId("review-prepare-error");
    expect(error).toHaveTextContent(i18n.t("errors." + code));
    expect(error).toHaveTextContent(rows[file].title);
    expect(error).toHaveTextContent(
      page ? i18n.t("review.v1.page", { n: page }) : i18n.t("review.v1.outline"),
    );
    expect(error).not.toHaveTextContent(message);
    expect(confirmation()).toBeNull();
    click("prepare-page-alpha-48");
    expect(screen.queryByTestId("review-prepare-error")).toBeNull();
    click("prepare-estimate");
    const unselected = await screen.findByTestId("review-prepare-error");
    expect(unselected.textContent).toBe(i18n.t("errors." + code));
    expect(apply).not.toHaveBeenCalled();
  },
);

it.each(["missing", "extra"])(
  "rejects a %s receipt target instead of reporting completion",
  async (caseName) => {
    const { apply } = setup();
    apply.mockResolvedValueOnce({
      items:
        caseName === "missing"
          ? [result.items[0]]
          : [...result.items, { ...result.items[0], materialId: "not-requested" }],
    });
    await select();
    click("prepare-estimate");
    fireEvent.click(await screen.findByTestId("review-prepare-apply"));
    await screen.findByTestId("review-prepare-error");
    expect(screen.queryByTestId("review-prepare-done")).toBeNull();
    expect(confirmation()).toBeNull();
  },
);

it("drops rejected confirmations, refreshes sources and never retries an unknown outcome automatically", async () => {
  const { list, estimate, apply, qc } = setup();
  const invalidate = vi.spyOn(qc, "invalidateQueries");
  apply.mockRejectedValueOnce({ code: "review_prepare_interrupted", message: "" });
  await select();
  click("prepare-estimate");
  fireEvent.click(await screen.findByTestId("review-prepare-apply"));
  await screen.findByTestId("review-prepare-error");
  expect(confirmation()).toBeNull();
  expect(list).toHaveBeenCalledTimes(2);
  for (const key of ["reviewEstimate", "usageSummary", "providerBalance"]) {
    expect(invalidate).toHaveBeenCalledWith(expect.objectContaining({ queryKey: [key] }));
  }
  expect(estimate).toHaveBeenCalledOnce();
  expect(apply).toHaveBeenCalledOnce();
});

it("saves an explicitly titled in-bounds chapter only on request and preserves old physical selections across chapter changes", async () => {
  const { save, revise, draft } = setup();
  save.mockImplementation(async () => revise());
  await waitFor(() => expect(get("doc-start-btn")).toBeEnabled());
  click("scope-custom-btn");
  click("file-alpha");
  click("chapter-alpha-alpha-c");
  click("file-beta");
  click("chapter-beta-beta-c");
  const change = (key: string, value: string) =>
    fireEvent.change(get(key + "-alpha"), { target: { value } });
  change("from", "8");
  change("to", "10");
  change("chapter-title", "  ");
  expect(get("save-chapter-alpha")).toBeDisabled();
  change("chapter-title", " 卡诺图 ");
  change("to", "51");
  expect(get("save-chapter-alpha")).toBeDisabled();
  change("to", "10");
  expect(save).not.toHaveBeenCalled();
  click("save-chapter-alpha");
  await screen.findByTestId("review-changed-alpha");
  expect(save.mock.calls).toEqual([[prepare.chapter]]);
  expect(get("chapter-beta-beta-c")).toBeChecked();
  expect(get("doc-start-btn")).toBeDisabled();
  expect(get("changed-alpha")).toHaveTextContent("8–10");
  click("keep-alpha");
  await waitFor(() => expect(get("doc-start-btn")).toBeEnabled());
  expect(draft.mock.calls.at(-1)?.[0].parts.map((p) => p.range)).toEqual([
    { materialId: "alpha", revision: "a2", startPage: 8, endPage: 10 },
    { materialId: "beta", revision: "b1", startPage: 14, endPage: 14 },
  ]);
});
