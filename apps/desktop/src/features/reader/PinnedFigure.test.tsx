import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type { QuickNoteRef } from "@/lib/quickNotesIpc";
import { MaskedFigure } from "./MaskedFigure";
import { PinnedFigure } from "./PinnedFigure";

const capture: QuickNoteRef = { id: "a", kind: "image", pngBase64: "AA==", pageStart: 5 };
const rect = { x: 0.25, y: 0.25, width: 0.5, height: 0.5 };
const button = (name: string) => screen.getByRole("button", { name });
const panel = () => screen.getByRole("region", { name: "固定截图" });

function draw() {
  const surface = screen.getByTestId("pin-surface");
  vi.spyOn(surface, "getBoundingClientRect").mockReturnValue(new DOMRect(100, 100, 400, 200));
  const from = { pointerId: 1, clientX: 400, clientY: 250 };
  const to = { pointerId: 1, clientX: 200, clientY: 150 };
  fireEvent.pointerDown(surface, from);
  fireEvent.pointerMove(surface, to);
  fireEvent.pointerUp(surface, to);
  return surface;
}

afterEach(() => vi.restoreAllMocks());

it("floats across page changes, moves within the viewport and keeps keyboard events local", () => {
  const props = { capture, onJump: vi.fn(), onClose: vi.fn() };
  const view = render(<PinnedFigure {...props} />);
  expect(panel().parentElement).toBe(document.body);
  expect(screen.getByRole("img")).toHaveAttribute("src", "data:image/png;base64,AA==");
  const handle = screen.getByTestId("pin-move");
  const shortcut = vi.fn();
  window.addEventListener("keydown", shortcut);
  try {
    fireEvent.pointerDown(handle, { pointerId: 1, clientX: 210, clientY: 130 });
    fireEvent.pointerMove(handle, { pointerId: 1, clientX: -2000, clientY: -2000 });
    fireEvent.pointerUp(handle, { pointerId: 1, clientX: -2000, clientY: -2000 });
    expect(panel()).toHaveStyle({ left: "12px", top: "12px" });
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(parseFloat(panel().style.left)).toBeGreaterThan(12);
    fireEvent.click(button("放大"));
    view.rerender(<PinnedFigure {...props} capture={{ ...capture }} />);
    expect(screen.getByTestId("pin-surface")).toHaveStyle({ width: "125%" });
    fireEvent.keyDown(button("放大"), { key: "Escape" });
    expect(screen.queryByRole("img")).toBeNull();
    expect(shortcut).not.toHaveBeenCalled();
    fireEvent.click(button("展开截图"));
    fireEvent.click(button("重置缩放"));
    expect(screen.getByTestId("pin-surface")).toHaveStyle({ width: "100%" });
    fireEvent.click(button("回到原页"));
    expect(props.onJump).toHaveBeenCalledTimes(1);
    fireEvent.click(button("关闭截图"));
    expect(props.onClose).toHaveBeenCalledTimes(1);
  } finally {
    window.removeEventListener("keydown", shortcut);
  }
});

it("clamps masks, ignores tiny or interrupted gestures, reveals individually and saves the normalized set once", async () => {
  let finish!: () => void;
  const save = vi.fn(() => new Promise<void>(resolve => { finish = resolve; }));
  render(<PinnedFigure capture={capture} onJump={vi.fn()} onClose={vi.fn()} onSave={save} />);
  fireEvent.click(button("添加遮挡"));
  expect(screen.queryByRole("button", { name: "生成闪卡" })).toBeNull();
  const surface = draw();
  const point = { pointerId: 3, clientX: 480, clientY: 110 };
  const outside = { pointerId: 3, clientX: 660, clientY: 0 };
  fireEvent.pointerDown(surface, point);
  fireEvent.pointerUp(surface, { ...point, clientX: 481, clientY: 111 });
  fireEvent.pointerDown(surface, point);
  fireEvent.pointerMove(surface, outside);
  fireEvent.pointerCancel(surface, outside);
  fireEvent.pointerUp(surface, outside);
  expect(screen.queryByRole("button", { name: "揭开第 2 处" })).toBeNull();
  fireEvent.pointerDown(surface, point);
  fireEvent.pointerUp(surface, outside);
  expect(button("揭开第 1 处")).toHaveStyle({ left: "25%", top: "25%", width: "50%", height: "50%" });
  fireEvent.click(button("揭开第 1 处"));
  expect(button("重新遮挡第 1 处")).toBeInTheDocument();
  expect(button("揭开第 2 处")).toBeInTheDocument();
  fireEvent.click(button("全部重新遮挡"));
  expect(button("揭开第 1 处")).toBeInTheDocument();
  fireEvent.click(button("生成闪卡"));
  expect(save).toHaveBeenCalledWith([rect, { x: 0.95, y: 0, width: 0.05, height: 0.05 }]);
  expect(button("保存中…")).toBeDisabled();
  expect(button("清空遮挡")).toBeDisabled();
  await act(async () => finish());
  expect(button("已保存")).toBeDisabled();
  fireEvent.click(button("撤销遮挡"));
  expect(screen.queryByRole("button", { name: "揭开第 2 处" })).toBeNull();
  expect(button("生成闪卡")).toBeEnabled();
  fireEvent.click(button("清空遮挡"));
  expect(screen.queryByRole("button", { name: "生成闪卡" })).toBeNull();
});

it("keeps masks after a failed save, supports keyboard drawing and resets on a replacement capture", async () => {
  const save = vi.fn().mockRejectedValueOnce(new Error("offline")).mockResolvedValue(undefined);
  const props = { capture, onJump: vi.fn(), onClose: vi.fn(), onSave: save };
  const view = render(<PinnedFigure {...props} />);
  fireEvent.click(button("添加遮挡"));
  const surface = screen.getByTestId("pin-surface");
  fireEvent.keyDown(surface, { key: "ArrowLeft" });
  fireEvent.keyDown(surface, { key: "ArrowUp", shiftKey: true });
  fireEvent.keyDown(surface, { key: "Enter" });
  expect(button("揭开第 1 处")).toBeInTheDocument();
  fireEvent.click(button("生成闪卡"));
  expect(await screen.findByRole("alert")).toHaveTextContent("offline");
  fireEvent.click(button("生成闪卡"));
  await waitFor(() => expect(button("已保存")).toBeDisabled());
  view.rerender(<PinnedFigure {...props} capture={{ ...capture, id: "b", pageStart: 9 }} />);
  expect(screen.queryByRole("button", { name: "揭开第 1 处" })).toBeNull();
  expect(panel()).toHaveTextContent("第 9 页");
});

it("keeps answers paired with the original masks when the last area is undone and redrawn", async () => {
  const save = vi.fn().mockResolvedValue(undefined);
  render(<PinnedFigure capture={capture} onJump={vi.fn()} onClose={vi.fn()} onSave={save} />);
  fireEvent.click(button("添加遮挡"));
  const surface = draw();
  const addAnother = () => {
    fireEvent.pointerDown(surface, { pointerId: 1, clientX: 440, clientY: 120 });
    fireEvent.pointerUp(surface, { pointerId: 1, clientX: 480, clientY: 160 });
  };
  addAnother();
  fireEvent.click(screen.getByText("填写图中原文（可选）"));
  const first = screen.getByLabelText("第 1 处原文");
  expect(first).toHaveAttribute("maxlength", "200");
  fireEvent.change(first, { target: { value: "  场强  " } });
  fireEvent.change(screen.getByLabelText("第 2 处原文"), { target: { value: "电势" } });
  fireEvent.keyDown(first, { key: "z", ctrlKey: true });
  expect(button("揭开第 2 处")).toBeInTheDocument();
  fireEvent.click(button("撤销遮挡"));
  addAnother();
  expect(screen.getByLabelText("第 2 处原文")).toHaveValue("");
  fireEvent.click(button("生成闪卡"));
  await waitFor(() => expect(button("已保存")).toBeDisabled());
  expect(save).toHaveBeenCalledWith([rect, { x: 0.85, y: 0.1, width: 0.1, height: 0.2 }], ["场强", ""]);
});

it("repositions the panel after a narrow resize and drops a gesture interrupted by window blur", () => {
  render(<PinnedFigure capture={capture} onJump={vi.fn()} onClose={vi.fn()} />);
  vi.spyOn(panel(), "getBoundingClientRect").mockReturnValue(new DOMRect(500, 80, 296, 372));
  vi.stubGlobal("innerWidth", 320);
  vi.stubGlobal("innerHeight", 400);
  try {
    fireEvent(window, new Event("resize"));
    expect(panel()).toHaveStyle({ left: "12px", top: "16px" });
    fireEvent.click(button("添加遮挡"));
    const surface = screen.getByTestId("pin-surface");
    vi.spyOn(surface, "getBoundingClientRect").mockReturnValue(new DOMRect(0, 0, 200, 200));
    fireEvent.pointerDown(surface, { pointerId: 1, clientX: 10, clientY: 10 });
    fireEvent.pointerMove(surface, { pointerId: 1, clientX: 60, clientY: 60 });
    fireEvent(window, new Event("blur"));
    fireEvent.pointerUp(surface, { pointerId: 1, clientX: 60, clientY: 60 });
    expect(screen.queryByRole("button", { name: /^揭开第/ })).toBeNull();
  } finally {
    vi.unstubAllGlobals();
  }
});

it("limits the number of masks, supports practice without saving and abandons an active drag on unmount", () => {
  const view = render(<PinnedFigure capture={capture} onJump={vi.fn()} onClose={vi.fn()} />);
  fireEvent.click(button("添加遮挡"));
  const surface = screen.getByTestId("pin-surface");
  for (let i = 0; i < 21; i++) {
    fireEvent.keyDown(surface, { key: "ArrowLeft" });
    fireEvent.keyDown(surface, { key: "Enter" });
  }
  expect(screen.getAllByRole("button", { name: /^揭开第/ })).toHaveLength(20);
  expect(screen.queryByRole("button", { name: "生成闪卡" })).toBeNull();
  const handle = screen.getByTestId("pin-move");
  handle.setPointerCapture = vi.fn();
  handle.hasPointerCapture = () => true;
  handle.releasePointerCapture = vi.fn();
  fireEvent.pointerDown(handle, { pointerId: 4, clientX: 100, clientY: 150 });
  view.unmount();
  expect(handle.releasePointerCapture).toHaveBeenCalledWith(4);
});

it("renders the same masks in review without interactive controls and uncovers the whole answer", async () => {
  const props = { pngBase64: "AA==", masks: [rect], alt: "Diagram" };
  const view = render(<MaskedFigure {...props} />);
  expect(screen.queryByRole("button")).toBeNull();
  expect(screen.getByText("1")).toHaveStyle({ left: "25%", width: "50%" });
  view.rerender(<MaskedFigure {...props} revealed />);
  expect(screen.queryByText("1")).toBeNull();
  expect(screen.getByRole("img")).toHaveAttribute("alt", "Diagram");
  await act(async () => { await i18n.changeLanguage("en-US"); });
  try {
    view.rerender(<PinnedFigure capture={capture} onJump={vi.fn()} onClose={vi.fn()} />);
    expect(screen.getByRole("region", { name: "Pinned image" })).toHaveTextContent("Page 5");
    fireEvent.click(button("Add mask"));
    draw();
    expect(button("Reveal area 1")).toBeInTheDocument();
  } finally {
    await act(async () => { await i18n.changeLanguage("zh-CN"); });
  }
});
