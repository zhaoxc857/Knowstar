import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { parseAnnotationRects, type MaterialAnnotation, type MaterialAnnotationCreateInput } from "@/lib/materialAnnotationsIpc";
import { renderWithProviders } from "@/test/testUtils";
import { MaterialReaderPage } from "./MaterialReaderPage";
import { extendStroke, parsePageMarkup, type PageMarkup } from "./pageMarkup";

vi.mock("@/lib/pdf", () => ({
  loadPdfDocument: () => ({
    promise: Promise.resolve({
      numPages: 2,
      getPage: async () => ({
        getViewport: ({ scale }: { scale: number }) => ({ width: 800 * scale, height: 400 * scale }),
        render: () => ({ promise: Promise.resolve(), cancel: vi.fn() }),
      }),
      cleanup: vi.fn(),
    }),
    destroy: vi.fn(),
  }),
}));

afterEach(() => {
  vi.useRealTimers();
  clearMocks();
});

function setupReader(kind = "pdf", failFirstWrite = false) {
  const records = new Map<string, MaterialAnnotation>();
  let seq = 0;
  mockIPC((cmd, args) => {
    if (cmd === "material_get") return {
      material: { id: "lecture", courseId: "course", title: "Lecture", kind, pageCount: 2,
        parseStatus: "ready", warnings: [], visionSkippedReason: null },
      sections: [], textContent: null, slideImages: [{ page: 1 }, { page: 2 }],
    };
    if (cmd === "material_read_bytes") return [37, 80, 68, 70];
    if (cmd === "material_read_slide_image") return "data:image/png;base64,AAAA";
    if (cmd === "material_annotations_list") return Array.from(records.values());
    if (cmd === "material_annotation_create") {
      if (failFirstWrite) {
        failFirstWrite = false;
        throw new Error("write failed");
      }
      const { input } = args as { input: MaterialAnnotationCreateInput };
      const annotation = {
        id: String(++seq), kind: input.kind, page: input.page, materialId: input.materialId,
        color: input.color ?? "amber", rectsJson: input.rectsJson ?? null,
        quoteText: input.quoteText ?? "", noteText: input.noteText ?? "", createdAt: seq, updatedAt: seq,
      };
      records.set(annotation.id, annotation);
      return annotation;
    }
    if (cmd === "material_annotation_delete") return records.delete((args as { id: string }).id);
    return [];
  });
  const renderReader = () => renderWithProviders(<MaterialReaderPage />, {
    route: "/reader/lecture", path: "/reader/:materialId",
  });
  const { unmount } = renderReader();
  return { records, unmount, renderReader };
}

const button = (name: string) => screen.getByTestId("markup-" + name);
const click = (name: string) => fireEvent.click(button(name));

async function surface(page = 1) {
  const layer = await screen.findByTestId("markup-layer-" + page);
  layer.setPointerCapture = vi.fn();
  vi.spyOn(layer, "getBoundingClientRect").mockReturnValue(new DOMRect(80, 30, 800, 400));
  return layer;
}

const start = { clientX: 160, clientY: 130, pointerId: 1, button: 0, isPrimary: true };
const end = { ...start, clientX: 560, clientY: 310 };
const pause = (ms: number) => act(() => { vi.advanceTimersByTime(ms); });

describe("Page markup", () => {
  it("straightens a held pen before release, tolerates jitter and lets the endpoint move", async () => {
    const { records } = setupReader();
    await screen.findByTestId("pdf-canvas");
    click("toggle");
    click("width-3");
    const layer = await surface();
    const path = () => layer.querySelector("path")?.getAttribute("d");
    vi.useFakeTimers();
    fireEvent.pointerDown(layer, start);
    fireEvent.pointerMove(layer, { ...start, clientX: 320, clientY: 224 });
    pause(300);
    fireEvent.pointerMove(layer, { ...end, clientX: 557 });
    pause(300);
    fireEvent.pointerMove(layer, end);
    expect(path()?.split(" L")).toHaveLength(4);
    pause(100);
    expect(path()).toBe("M100 125 L600 350");
    expect(records.size).toBe(0);
    fireEvent.pointerMove(layer, { ...end, clientX: 162 });
    expect(path()).toBe("M100 125 L100 350");
    vi.useRealTimers();
    fireEvent.pointerUp(layer, { ...end, clientX: 165, clientY: 330 });
    await waitFor(() => expect(button("undo")).toBeEnabled());
    expect(parsePageMarkup(records.get("1")?.rectsJson)).toEqual({
      v: 1, tool: "pen", width: 3, points: [[0.1, 0.25], [0.1, 0.75]],
    });
  });

  it("snaps a nearly horizontal highlight on a slide without changing its tool", async () => {
    const { records } = setupReader("pptx");
    await screen.findByTestId("slide-main-image");
    click("toggle");
    click("marker");
    const layer = await surface();
    const last = { ...end, clientY: 158 };
    vi.useFakeTimers();
    fireEvent.pointerDown(layer, start);
    fireEvent.pointerMove(layer, { ...start, clientX: 365, clientY: 118 });
    fireEvent.pointerMove(layer, last);
    pause(410);
    vi.useRealTimers();
    fireEvent.pointerUp(layer, last);
    await waitFor(() => expect(button("undo")).toBeEnabled());
    expect(parsePageMarkup(records.get("1")?.rectsJson)).toEqual({
      v: 1, tool: "marker", width: 2, points: [[0.1, 0.25], [0.6, 0.25]],
    });
  });

  it("ignores repeated small pen tremors while holding a short underline", async () => {
    setupReader();
    await screen.findByTestId("pdf-canvas");
    click("toggle");
    const layer = await surface();
    vi.useFakeTimers();
    fireEvent.pointerDown(layer, start);
    const tip = { ...start, clientX: 200 };
    fireEvent.pointerMove(layer, tip);
    for (const dy of [4, -4, 4, -4, 3, -3, 3, 0]) {
      fireEvent.pointerMove(layer, { ...tip, clientY: tip.clientY + dy });
      pause(50);
    }
    expect(layer.querySelector("path")).toHaveAttribute("d", "M100 125 L150 125");
    fireEvent.pointerCancel(layer, start);
  });

  it.each([
    { name: "quick release", points: [[320, 220], [560, 310]], hold: 200 },
    { name: "short stroke", points: [[164, 133], [168, 131]], hold: 500 },
    { name: "loop", points: [[440, 130], [440, 310], [160, 310], [190, 145]], hold: 500 },
  ])("preserves the original freehand path for a $name", async ({ points, hold }) => {
    const { records } = setupReader();
    await screen.findByTestId("pdf-canvas");
    click("toggle");
    const layer = await surface();
    vi.useFakeTimers();
    fireEvent.pointerDown(layer, start);
    for (const [clientX, clientY] of points) fireEvent.pointerMove(layer, { ...start, clientX, clientY });
    pause(hold);
    const [clientX, clientY] = points.at(-1)!;
    fireEvent.pointerUp(layer, { ...start, clientX, clientY });
    vi.useRealTimers();
    await waitFor(() => expect(button("undo")).toBeEnabled());
    expect(parsePageMarkup(records.get("1")?.rectsJson)?.points).toHaveLength(points.length + 1);
  });

  it("discards a pending hold on tool change, cancellation or closing markup", async () => {
    const { records } = setupReader();
    await screen.findByTestId("pdf-canvas");
    click("toggle");
    const layer = await surface();
    vi.useFakeTimers();
    for (const interrupt of [() => click("marker"), () => fireEvent.pointerCancel(layer, start), () => click("close")]) {
      fireEvent.pointerDown(layer, start);
      fireEvent.pointerMove(layer, end);
      expect(layer.querySelector("path")).not.toBeNull();
      interrupt();
      pause(500);
      expect(document.querySelector('[data-testid="markup-layer-1"] path')).toBeNull();
    }
    click("toggle");
    expect(button("layer-1").querySelector("path")).toBeNull();
    expect(records.size).toBe(0);
  });

  it("keeps selection rectangles and v1 graphic objects separate and ignores invalid geometry", () => {
    const stroke: PageMarkup = { v: 1, tool: "pen", width: 1, points: [[0, 0], [1, 1]] };
    expect(parsePageMarkup(JSON.stringify(stroke))).toEqual(stroke);
    expect(parseAnnotationRects(JSON.stringify(stroke))).toEqual([]);
    expect(parsePageMarkup("[[0,0,0.2,0.3]]")).toBeNull();
    for (const invalid of [{ v: 2 }, { width: 4 }, { extra: 1 }, { tool: "text" }, { tool: "other" },
      { points: [] }, { points: [[1.1, 0]] }, { points: [[0.3, null]] }]) {
      expect(parsePageMarkup(JSON.stringify({ ...stroke, ...invalid }))).toBeNull();
    }
    const points = Array.from({ length: 4096 }, () => [0.1, 0.2] as [number, number]);
    const extended = extendStroke({ ...stroke, points }, [1, 0.5]);
    expect(extended.points.length).toBeLessThanOrEqual(4096);
    expect(extended.points.at(-1)).toEqual([1, 0.5]);
  });

  it("draws, cancels, normalizes and restores PDF shapes under zoom, erase and repeated undo/redo", async () => {
    const { records, unmount, renderReader } = setupReader();
    await screen.findByTestId("pdf-canvas");
    click("toggle");
    const layer = await surface();
    fireEvent.pointerDown(layer, start);
    fireEvent.pointerMove(layer, end);
    fireEvent.pointerCancel(layer);
    fireEvent.pointerUp(layer, end);
    click("arrow");
    click("color-emerald");
    click("width-3");
    fireEvent.pointerDown(layer, start);
    fireEvent.pointerMove(layer, { ...end, clientX: 500 });
    fireEvent.pointerUp(layer, end);
    await waitFor(() => expect(button("undo")).toBeEnabled());
    expect(records.size).toBe(1);
    expect(records.get("1")).toMatchObject({ materialId: "lecture", page: 1, kind: "highlight", color: "emerald" });
    expect(parsePageMarkup(records.get("1")?.rectsJson)).toEqual({
      v: 1, width: 3, tool: "arrow", points: [[0.1, 0.25], [0.6, 0.7]],
    });
    const path = () => layer.querySelector("[data-mark-tool=arrow] path")?.getAttribute("d");
    const beforeZoom = path();
    expect(beforeZoom).toContain("M100 125 L600 350");
    fireEvent.click(screen.getByLabelText("放大"));
    await waitFor(() => expect(screen.getByTestId("pdf-canvas")).toHaveStyle({ width: "1000px" }));
    expect(path()).toBe(beforeZoom);

    click("eraser");
    fireEvent.click(layer.querySelector("[data-mark-id]")!);
    await waitFor(() => expect(path()).toBeUndefined());
    click("undo");
    await waitFor(() => expect(path()).toBe(beforeZoom));
    expect(records.has("2")).toBe(true);
    fireEvent.keyDown(window, { key: "z", ctrlKey: true });
    await waitFor(() => expect(path()).toBeUndefined());
    fireEvent.keyDown(window, { key: "z", ctrlKey: true, shiftKey: true });
    await waitFor(() => expect(path()).toBe(beforeZoom));
    click("redo");
    await waitFor(() => expect(path()).toBeUndefined());
    click("undo");
    await waitFor(() => expect(path()).toBe(beforeZoom));
    unmount();
    renderReader();
    const restored = await screen.findByTestId("markup-layer-1");
    expect(restored.querySelector("[data-mark-tool=arrow] path")).toHaveAttribute("d", beforeZoom);
    expect(screen.queryByTestId("markup-toolbar")).toBeNull();
  });

  it("holds the next stroke while a failed write awaits a retry, then preserves their undo order", async () => {
    const { records } = setupReader("pdf", true);
    await screen.findByTestId("pdf-canvas");
    click("toggle");
    const layer = await surface();
    fireEvent.pointerDown(layer, start);
    fireEvent.pointerUp(layer, end);
    click("ellipse");
    fireEvent.pointerDown(layer, start);
    fireEvent.pointerUp(layer, end);
    expect(await screen.findByRole("alert")).toHaveTextContent("write failed");
    expect(layer.querySelectorAll("path")).toHaveLength(2);
    expect(button("undo")).toBeDisabled();
    expect(records.size).toBe(0);
    fireEvent.click(screen.getByText("重试"));
    await waitFor(() => expect(layer.querySelectorAll("[data-mark-id]")).toHaveLength(2));
    expect(parsePageMarkup(records.get("1")?.rectsJson)?.tool).toBe("pen");
    expect(parsePageMarkup(records.get("2")?.rectsJson)?.tool).toBe("ellipse");
    click("undo");
    await waitFor(() => expect(records.size).toBe(1));
    expect(records.has("1")).toBe(true);
  });

  it("keeps text anchored to its slide and offers a retry without swallowing typing shortcuts", async () => {
    const { records } = setupReader("pptx", true);
    await screen.findByTestId("slide-main-image");
    click("toggle");
    click("text");
    const layer = await surface();
    fireEvent.pointerDown(layer, start);
    const field = screen.getByLabelText("批注内容");
    const note = "复习这张图 $Q_3^{n+1}$";
    fireEvent.change(field, { target: { value: "  " + note + "  " } });
    await waitFor(() => expect(field.closest("form")?.querySelector("msubsup")).toBeTruthy());
    expect(fireEvent.keyDown(field, { key: "z", ctrlKey: true })).toBe(true);
    fireEvent.keyDown(field, { key: "Enter" });
    expect(await screen.findByRole("alert")).toHaveTextContent("write failed");
    expect(records.size).toBe(0);
    fireEvent.click(screen.getByText("重试"));
    await waitFor(() => expect(layer.querySelector("foreignObject")).toHaveTextContent("复习这张图"));
    expect(records.get("1")).toMatchObject({ kind: "note", page: 1, noteText: note });
    expect(layer.querySelector("foreignObject msubsup")).toBeTruthy();
    fireEvent.click(screen.getByTestId("slide-thumb-2"));
    const next = await surface(2);
    expect(next.querySelector("foreignObject")).toBeNull();
    fireEvent.pointerDown(next, start);
    fireEvent.keyDown(screen.getByLabelText("批注内容"), { key: "Escape" });
    expect(screen.queryByRole("textbox", { name: "批注内容" })).toBeNull();
    expect(records.size).toBe(1);
    expect(button("toolbar")).toBeVisible();
  });
});
