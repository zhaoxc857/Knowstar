import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TutorDrawer } from "@/features/tutor/TutorDrawer";
import { api } from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { QuickNoteHost, QuickNoteToggle } from "./QuickNoteHost";
import { readWindowSettings, useQuickNoteWindow } from "./quickNoteWindow";

afterEach(() => {
  cleanup();
  useQuickNoteWindow.setState(useQuickNoteWindow.getInitialState());
  useTutorDrawerStore.setState({ isOpen: false });
  window.localStorage.removeItem("knowstar.quickNoteWindow");
  vi.restoreAllMocks();
});

function setup(tutor = true) {
  const minimize = vi.fn();
  useTutorDrawerStore.setState({ isOpen: tutor });
  const layout = {
    main: new DOMRect(64, 40, tutor ? 1306 : 1856, 1040),
    rail: new DOMRect(1370, 0, 550, 1080),
    messages: new DOMRect(1370, 130, 550, 760),
    composer: new DOMRect(1370, 890, 550, 190),
  };
  const view = render(
    <>
      <main data-quick-note-workspace>
        <button>reader</button>
        <QuickNoteToggle dirty />
        <QuickNoteHost materialId="lecture" onMinimize={minimize}>
          <textarea aria-label="editor" data-quick-note-editor />
        </QuickNoteHost>
      </main>
      <div data-quick-note-rail>
        {tutor && <aside>
          <div data-quick-note-tutor-messages />
          <div data-quick-note-tutor-composer />
        </aside>}
      </div>
    </>,
  );
  function measure(name: keyof typeof layout, selector: string) {
    const el = document.querySelector(selector)!;
    vi.spyOn(el, "getBoundingClientRect").mockImplementation(() => layout[name]);
  }
  measure("main", "[data-quick-note-workspace]");
  if (tutor) {
    measure("rail", "[data-quick-note-rail]");
    measure("messages", "[data-quick-note-tutor-messages]");
    measure("composer", "[data-quick-note-tutor-composer]");
  }
  const reader = screen.getByText("reader");
  reader.focus();
  return { ...view, reader, layout, minimize };
}

const part = (name: string) => screen.getByTestId("quick-note-" + name);
const toggle = () => fireEvent.click(part("toggle"));
const hotkey = { ctrlKey: true, shiftKey: true, key: "N" };
const escape = { key: "Escape" };
const start = { button: 0, pointerId: 1, clientX: 1500, clientY: 160 };

describe("Quick notes in the reader", () => {
  it("keeps a docked note on the real tutor rail when the loading panel is replaced", async () => {
    useTutorDrawerStore.setState({ isOpen: true });
    const layout = (loading: boolean) => (
      <>
        <main data-quick-note-workspace>
          <QuickNoteToggle dirty />
          <QuickNoteHost materialId="lecture"><textarea aria-label="editor" /></QuickNoteHost>
        </main>
        <aside key={String(loading)} data-quick-note-rail aria-busy={loading} />
      </>
    );
    const { rerender } = render(layout(true));
    toggle();
    const editor = screen.getByLabelText("editor");
    fireEvent.change(editor, { target: { value: "保留草稿" } });
    fireEvent.click(part("dock"));
    expect(screen.getByRole("complementary")).toContainElement(part("dock-space"));
    // Let the initial portal insertion settle, then swap the rail without resizing.
    await act(async () => {});
    rerender(layout(false));
    await waitFor(() => expect(screen.getByRole("complementary")).toContainElement(part("dock-space")));
    expect(screen.getByLabelText("editor")).toBe(editor);
    expect(editor).toHaveValue("保留草稿");
  });

  it("remembers paper per material without remounting the editor or moving the caret", () => {
    const { rerender } = setup();
    toggle();
    const field = screen.getByLabelText("editor") as HTMLTextAreaElement;
    fireEvent.change(field, { target: { value: "未保存的笔记" } });
    field.setSelectionRange(1, 4);
    expect(part("window")).toHaveAttribute("data-paper", "yellow");
    fireEvent.click(part("paper-mint"));
    expect(part("window")).toHaveAttribute("data-paper", "mint");
    fireEvent.click(part("dock"));
    expect(screen.getByLabelText("editor")).toBe(field);
    expect([field.selectionStart, field.selectionEnd]).toEqual([1, 4]);
    expect(part("paper-mint")).toHaveAttribute("aria-pressed", "true");
    rerender(<QuickNoteHost materialId="other"><textarea /></QuickNoteHost>);
    expect(part("window")).toHaveAttribute("data-paper", "yellow");
    rerender(<QuickNoteHost materialId="lecture"><textarea /></QuickNoteHost>);
    expect(part("window")).toHaveAttribute("data-paper", "mint");
    fireEvent.click(part("paper-yellow"));
  });

  it("applies exact paper colors, restores presets and dismisses only the palette on Escape", () => {
    const { minimize } = setup();
    toggle();
    const field = screen.getByLabelText("editor") as HTMLTextAreaElement;
    fireEvent.change(field, { target: { value: "保持选区" } });
    field.setSelectionRange(1, 3);
    fireEvent.click(part("paper-mint"));
    fireEvent.click(part("paper-custom"));
    fireEvent.change(part("paper-hex"), { target: { value: "162C41" } });
    const paper = part("window").style;
    expect(paper.getPropertyValue("--sheet")).toBe("#162c41");
    expect(paper.getPropertyValue("--ink")).toBe("#ffffff");
    fireEvent.change(part("paper-hex"), { target: { value: "#fffzzz" } });
    expect(part("paper-hex")).toHaveAttribute("aria-invalid", "true");
    expect(paper.getPropertyValue("--sheet")).toBe("#162c41");
    fireEvent.click(screen.getByRole("button", { name: "还原" }));
    expect(part("window")).toHaveAttribute("data-paper", "mint");
    expect(paper.getPropertyValue("--sheet")).toBe("");
    fireEvent.change(part("paper-hex"), { target: { value: "#ffddcc" } });
    expect(paper.getPropertyValue("--ink")).toBe("#000000");
    fireEvent.keyDown(part("paper-hex"), escape);
    expect(screen.queryByTestId("quick-note-paper-hex")).toBeNull();
    expect(part("paper-custom")).toHaveFocus();
    expect(minimize).not.toHaveBeenCalled();
    expect(JSON.parse(localStorage.getItem("knowstar.quickNotePapers")!)).toMatchObject({ lecture: "#ffddcc" });
    fireEvent.click(part("dock"));
    expect(part("window")).toHaveAttribute("data-paper", "#ffddcc");
    expect(screen.getByLabelText("editor")).toBe(field);
    expect([field.selectionStart, field.selectionEnd]).toEqual([1, 3]);
    fireEvent.click(part("paper-yellow"));
  });

  it("remembers only background opacity per material, including zero, independently of ink and color", () => {
    const { rerender } = setup();
    toggle();
    const opacity = () => part("window").style.getPropertyValue("--paper-opacity");
    const slider = () => screen.getByRole("slider", { name: "背景不透明度" });
    expect(opacity()).toBe("100%");
    fireEvent.click(part("paper-custom"));
    fireEvent.change(part("paper-hex"), { target: { value: "#28304b" } });
    fireEvent.change(slider(), { target: { value: "45" } });
    expect(slider()).toHaveAttribute("aria-valuetext", "45%");
    expect(opacity()).toBe("45%");
    expect(part("window").style.getPropertyValue("--ink")).toBe("#ffffff");
    expect(part("window").style.opacity).toBe("");
    fireEvent.click(part("paper-done"));
    fireEvent.click(part("paper-mint"));
    fireEvent.click(part("paper-custom"));
    expect(slider()).toHaveValue("45");
    fireEvent.change(slider(), { target: { value: "0" } });
    fireEvent.change(part("paper-hex"), { target: { value: "#abcdef" } });
    expect(opacity()).toBe("0%");
    fireEvent.click(screen.getByRole("button", { name: "还原" }));
    expect(opacity()).toBe("45%");
    expect(part("window")).toHaveAttribute("data-paper", "mint");
    fireEvent.change(slider(), { target: { value: "0" } });
    fireEvent.keyDown(slider(), escape);
    expect(JSON.parse(localStorage.getItem("knowstar.quickNotePaperOpacity")!)).toMatchObject({ lecture: 0 });
    fireEvent.click(part("dock"));
    expect(opacity()).toBe("0%");
    rerender(<QuickNoteHost materialId="other"><textarea /></QuickNoteHost>);
    expect(opacity()).toBe("100%");
    rerender(<QuickNoteHost materialId="lecture"><textarea /></QuickNoteHost>);
    expect(opacity()).toBe("0%");
    fireEvent.click(part("paper-custom"));
    fireEvent.change(slider(), { target: { value: "100" } });
    expect(JSON.parse(localStorage.getItem("knowstar.quickNotePaperOpacity")!)).not.toHaveProperty("lecture");
    fireEvent.click(part("paper-done"));
    fireEvent.click(part("paper-yellow"));
  });

  it("supports hue and shade keyboard controls, shorthand hex and outside dismissal", () => {
    const { reader } = setup();
    toggle();
    fireEvent.click(part("paper-custom"));
    const input = part("paper-hex");
    fireEvent.change(input, { target: { value: "#f00" } });
    fireEvent.blur(input);
    expect(input).toHaveValue("#FF0000");
    fireEvent.change(part("paper-hue"), { target: { value: "120" } });
    expect(input).toHaveValue("#00FF00");
    fireEvent.keyDown(part("paper-sv"), { key: "ArrowDown", shiftKey: true });
    expect(input).toHaveValue("#00E600");
    fireEvent.pointerDown(reader);
    expect(part("paper-custom")).toHaveAttribute("aria-expanded", "false");
    expect(part("window")).toHaveAttribute("data-paper", "#00e600");
    fireEvent.click(part("paper-custom"));
    expect(part("paper-hex")).toHaveValue("#00E600");
    fireEvent.click(part("paper-done"));
    fireEvent.click(part("paper-yellow"));
  });

  it("shares the tutor's rail without interrupting its composer or routing note keys to the reader", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue({
      uiLang: "zh-CN", outputLang: null, theme: "system", roles: { main: { model: "test-model", providerId: "test" } },
    });
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    vi.spyOn(api, "providersList").mockResolvedValue([]);
    useTutorDrawerStore.getState().openTutor({ scopeType: "global" });
    renderWithProviders(<>
      <main data-quick-note-workspace>
        <QuickNoteToggle dirty={false} />
        <QuickNoteHost materialId="a"><textarea aria-label="note" /></QuickNoteHost>
      </main>
      <TutorDrawer />
    </>);
    await screen.findByText("test-model");
    const tutor = screen.getByTestId("tutor-drawer");
    const chat = screen.getByRole("textbox");
    const messages = tutor.querySelector("[data-quick-note-tutor-messages]")!;
    const composer = tutor.querySelector("[data-quick-note-tutor-composer]")!;
    vi.spyOn(tutor, "getBoundingClientRect").mockReturnValue(new DOMRect(880, 0, 400, 800));
    vi.spyOn(messages, "getBoundingClientRect").mockReturnValue(new DOMRect(880, 125, 400, 505));
    vi.spyOn(composer, "getBoundingClientRect").mockReturnValue(new DOMRect(880, 630, 400, 170));
    fireEvent.change(chat, { target: { value: "对话草稿" } });
    chat.focus();
    fireEvent.keyDown(chat, hotkey);
    const editor = screen.getByLabelText("note");
    expect(editor).toHaveFocus();
    fireEvent.change(editor, { target: { value: "笔记草稿" } });
    expect(part("window")).toHaveStyle({ top: "137px", left: "892px" });
    fireEvent.click(part("dock"));
    expect(tutor).toContainElement(part("dock-space"));
    expect(composer).toContainElement(chat);
    const onReaderKey = vi.fn();
    window.addEventListener("keydown", onReaderKey);
    try {
      fireEvent.keyDown(part("splitter"), { key: "ArrowLeft" });
      fireEvent.keyDown(editor, escape);
      expect(onReaderKey).not.toHaveBeenCalled();
    } finally {
      window.removeEventListener("keydown", onReaderKey);
    }
    expect(chat).toHaveFocus();
    expect(chat).toHaveValue("对话草稿");
    expect(useTutorDrawerStore.getState().isOpen).toBe(true);
    toggle();
    expect(editor).toHaveValue("笔记草稿");
    act(() => useTutorDrawerStore.getState().closeTutor());
    expect(editor).toBeVisible();
  });

  it("opens a cold editor only when ready and returns to edit mode for the shortcut", async () => {
    function Editor() {
      const [preview, setPreview] = useState(false);
      return <>
        <button data-quick-note-edit={preview || undefined} onClick={() => setPreview(!preview)}>preview</button>
        <textarea aria-label="note" data-quick-note-editor className={preview ? "hidden" : ""} hidden={preview} />
      </>;
    }
    const view = render(<QuickNoteHost materialId="a">loading</QuickNoteHost>);
    fireEvent.keyDown(document.body, hotkey);
    expect(screen.getByText("loading")).toBeVisible();
    view.rerender(<QuickNoteHost materialId="a"><Editor /></QuickNoteHost>);
    const field = screen.getByLabelText("note");
    await waitFor(() => expect(field).toHaveFocus());
    fireEvent.click(screen.getByText("preview"));
    expect(field).not.toBeVisible();
    fireEvent.click(part("minimize"));
    fireEvent.keyDown(document.body, hotkey);
    await waitFor(() => expect(field).toBeVisible());
    expect(field).toHaveFocus();
    fireEvent.keyDown(field, escape);
    view.rerender(<QuickNoteHost materialId="b"><Editor /></QuickNoteHost>);
    expect(screen.queryByLabelText("note")).toBeNull();
  });

  it("does not steal focus after the reader moves on, or interrupt an active page capture", async () => {
    const workspace = (ready: boolean, capture: boolean) => <>
      <input aria-label="reader search" />
      {capture && <div data-quick-note-capture />}
      <QuickNoteHost materialId="a">{ready ? <textarea aria-label="note" /> : "loading"}</QuickNoteHost>
    </>;
    const view = render(workspace(false, true));
    fireEvent.keyDown(document.body, hotkey);
    expect(screen.queryByText("loading")).toBeNull();
    view.rerender(workspace(false, false));
    fireEvent.keyDown(document.body, hotkey);
    const search = screen.getByLabelText("reader search");
    search.focus();
    await act(async () => view.rerender(workspace(true, false)));
    expect(search).toHaveFocus();
  });

  it("leaves the latest answer scrollable above a floating note until the user places it", () => {
    const { layout } = setup();
    const spacer = document.createElement("div");
    spacer.setAttribute("data-quick-note-tutor-gap", "");
    document.querySelector("[data-quick-note-tutor-composer]")!.before(spacer);
    toggle();
    expect(part("window")).toHaveStyle({ top: "478px", height: "400px" });
    expect(spacer.firstElementChild).toHaveStyle({ height: "424px" });
    layout.composer = new DOMRect(1370, 570, 550, 510);
    fireEvent(window, new Event("resize"));
    expect(part("window")).toHaveStyle({ top: "318px", height: "240px" });
    fireEvent.keyDown(part("title"), { key: "ArrowLeft" });
    expect(spacer.childElementCount).toBe(0);
    expect(part("window")).toHaveStyle({ left: "1484px" });
    const editor = screen.getByLabelText("editor");
    fireEvent.doubleClick(part("title"));
    expect(readWindowSettings().rect).toBeNull();
    expect(part("window")).toHaveStyle({ left: "1508px", top: "318px" });
    expect(spacer.firstElementChild).toHaveStyle({ height: "264px" });
    expect(screen.getByLabelText("editor")).toBe(editor);
    fireEvent.keyDown(part("resize"), { key: "ArrowUp" });
    expect(readWindowSettings().rect).not.toBeNull();
    fireEvent.keyDown(part("title"), { key: "Enter" });
    expect(readWindowSettings().rect).toBeNull();
  });

  it("keeps the input free on a scaled display and restores the split when height returns", () => {
    const { layout } = setup();
    layout.main = new DOMRect(64, 40, 816, 760);
    layout.rail = new DOMRect(880, 0, 400, 800);
    layout.messages = new DOMRect(880, 145, 400, 380);
    layout.composer = new DOMRect(880, 525, 400, 275);
    toggle();
    expect(part("window")).toHaveStyle({ left: "892px", top: "157px", width: "376px", height: "356px" });
    fireEvent.click(part("dock"));
    expect(part("dock-space")).toHaveStyle({ height: "308px" });
    layout.main = new DOMRect(64, 40, 469, 493);
    layout.rail = new DOMRect(533, 0, 320, 533);
    layout.messages = new DOMRect(533, 130, 320, 200);
    layout.composer = new DOMRect(533, 330, 320, 203);
    fireEvent(window, new Event("resize"));
    expect(screen.queryByTestId("quick-note-dock-space")).toBeNull();
    expect(part("window")).toHaveStyle({ width: "320px", height: "533px" });
    layout.rail = new DOMRect(533, 0, 320, 850);
    fireEvent(window, new Event("resize"));
    expect(part("dock-space")).toHaveStyle({ height: "383px" });
  });

  it("does not retain a cancelled drag or save untrusted layout data", () => {
    localStorage.setItem("knowstar.quickNoteWindow", JSON.stringify({
      ratio: -1, lastMode: "hidden", rect: { left: "outside", top: 1, height: 2, width: 3 },
    }));
    expect(readWindowSettings()).toEqual({ ratio: 0.45, lastMode: "floating", rect: null });
    setup();
    toggle();
    const title = part("title");
    title.setPointerCapture = vi.fn();
    fireEvent.pointerDown(title, start);
    fireEvent.pointerMove(title, { ...start, clientX: 1300 });
    expect(part("window")).toHaveStyle({ left: "1308px" });
    fireEvent.pointerCancel(title, start);
    expect(part("window")).toHaveStyle({ left: "1508px" });
    expect(readWindowSettings().rect).toBeNull();
  });

  it("mounts on demand above the composer and preserves the editor, caret and mode", () => {
    const { reader, minimize } = setup();
    expect(screen.queryByLabelText("editor")).toBeNull();
    expect(part("toggle")).toHaveAttribute("aria-expanded", "false");
    expect(part("dirty")).toBeInTheDocument();
    toggle();
    expect(reader).toHaveFocus();
    const note = part("window");
    expect(note.parentNode).toBe(document.body);
    expect(note).toHaveStyle({ left: "1508px", top: "142px", width: "400px", height: "400px" });
    const editor = screen.getByLabelText("editor") as HTMLTextAreaElement;
    fireEvent.change(editor, { target: { value: "保持草稿" } });
    editor.setSelectionRange(1, 2);
    fireEvent.click(part("dock"));
    expect(part("dock-space")).toHaveStyle({ height: "486px" });
    expect(note).toHaveStyle({ left: "1370px", width: "550px", top: "594px", height: "486px" });
    fireEvent.keyDown(part("splitter"), { key: "ArrowUp" });
    expect(part("dock-space")).toHaveStyle({ height: "510px" });
    fireEvent.click(part("minimize"));
    expect(minimize).toHaveBeenCalledOnce();
    expect(note).not.toBeVisible();
    expect(screen.queryByTestId("quick-note-dock-space")).toBeNull();
    toggle();
    expect(note).toHaveStyle({ height: "510px" });
    fireEvent.click(part("float"));
    expect(screen.getByLabelText("editor")).toBe(editor);
    expect(editor).toHaveValue("保持草稿");
    expect([editor.selectionStart, editor.selectionEnd]).toEqual([1, 2]);
    expect(note).toHaveStyle({ width: "400px", height: "400px" });
    expect(localStorage.getItem("knowstar.quickNoteWindow")).not.toContain("保持草稿");
  });

  it("respects IME, dialogs, outside clicks, and restores focus only for an in-note Escape", () => {
    const { reader } = setup(false);
    fireEvent.keyDown(reader, hotkey);
    const editor = screen.getByLabelText("editor");
    expect(editor).toHaveFocus();
    fireEvent.keyDown(editor, { ...escape, isComposing: true });
    expect(part("window")).toBeVisible();
    const modal = document.createElement("div");
    modal.setAttribute("role", "dialog");
    document.body.append(modal);
    fireEvent.keyDown(editor, escape);
    expect(part("window")).toBeVisible();
    modal.remove();
    reader.focus();
    fireEvent.click(reader);
    fireEvent.keyDown(reader, escape);
    expect(part("window")).toBeVisible();
    editor.focus();
    fireEvent.keyDown(editor, escape);
    expect(part("window")).not.toBeVisible();
    expect(reader).toHaveFocus();
    fireEvent.keyDown(reader, { metaKey: true, shiftKey: true, key: "n" });
    expect(editor).toHaveFocus();
    fireEvent.keyDown(editor, hotkey);
    expect(part("window")).not.toBeVisible();
    expect(reader).toHaveFocus();
  });

  it("snaps to the usable edges, persists only on release and clamps after a display change", () => {
    const { layout } = setup();
    toggle();
    const title = part("title");
    title.setPointerCapture = vi.fn();
    const writes = vi.spyOn(Storage.prototype, "setItem");
    fireEvent.pointerDown(title, start);
    expect(title.setPointerCapture).toHaveBeenCalledWith(start.pointerId);
    const moved = { ...start, clientX: 66, clientY: 63 };
    fireEvent.pointerMove(title, moved);
    expect(part("window")).toHaveStyle({ left: "64px", top: "40px" });
    expect(writes).not.toHaveBeenCalled();
    fireEvent.pointerUp(title, moved);
    expect(writes).toHaveBeenCalledOnce();
    const resize = part("resize");
    resize.setPointerCapture = vi.fn();
    fireEvent.pointerDown(resize, start);
    const end = { ...start, clientX: 1900, clientY: 950 };
    fireEvent.pointerMove(resize, end);
    fireEvent.pointerUp(resize, end);
    expect(part("window")).toHaveStyle({ width: "640px", height: "780px" });
    expect(readWindowSettings().rect).toMatchObject({ width: 640, height: 780 });
    layout.main = new DOMRect(224, 44, 270, 396);
    layout.rail = new DOMRect(494, 0, 320, 440);
    fireEvent(window, new Event("resize"));
    expect(part("window")).toHaveStyle({ left: "224px", top: "44px", width: "590px", height: "297px" });
    expect(readWindowSettings().rect).toMatchObject({ width: 640, height: 780 });
  });

  it("supports docking without opening the tutor and falls back to a reachable narrow panel", () => {
    const { layout } = setup(false);
    toggle();
    fireEvent.click(part("dock"));
    expect(part("dock-space")).toHaveStyle({ width: "400px" });
    expect(useTutorDrawerStore.getState().isOpen).toBe(false);
    expect(readWindowSettings().lastMode).toBe("docked");
    layout.main = new DOMRect(64, 40, 280, 360);
    fireEvent(window, new Event("resize"));
    expect(screen.queryByTestId("quick-note-dock-space")).toBeNull();
    expect(part("window")).toHaveStyle({ left: "64px", top: "40px", width: "280px" });
    expect(part("minimize")).toBeVisible();
    act(() => useQuickNoteWindow.getState().minimize());
    expect(part("window")).not.toBeVisible();
  });
});
