import { EditorView } from "@codemirror/view";
import { redo, undo } from "@codemirror/commands";
import { createRef } from "react";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { api } from "@/lib/ipc";
import { quickNotesApi, type QuickNote, type QuickNoteRef } from "@/lib/quickNotesIpc";
import { renderWithProviders } from "@/test/testUtils";
import { NotePreview } from "./NotePreview";
import { flushNotes } from "./noteSession";
import { cropPage, referenceMarkdown, selectedAnswer, selectedPages } from "./noteSources";
import { useQuickNoteWindow } from "./quickNoteWindow";
import { ReaderQuickNotes, type AddQuote } from "./ReaderQuickNotes";

function viewFor(node: HTMLElement) {
  return EditorView.findFromDOM(node)!;
}

function write(editor: HTMLElement, text: string) {
  const view = viewFor(editor);
  act(() => view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text }, selection: { anchor: text.length } }));
}

const addQuote = createRef<AddQuote>();
const jump = vi.fn();
function reader(id: string, page: number) {
  return <main data-quick-note-workspace>
    <ReaderQuickNotes key={id} reader={{ materialId: id, page, pageCount: 23, title: id, slides: false, jump }}
      region={{ current: null }} addQuote={addQuote} canCapture={false} />
  </main>;
}

beforeEach(() => {
  vi.spyOn(api, "appInfo").mockResolvedValue({ dataDir: "test" } as Awaited<ReturnType<typeof api.appInfo>>);
  vi.spyOn(quickNotesApi, "get").mockResolvedValue(null);
  vi.spyOn(quickNotesApi, "save").mockImplementation(async input => ({
    ...input, id: input.materialId + "1", revision: input.expectedRevision + 1, refs: input.refs ?? [],
    materialTitleSnapshot: "Lecture", courseId: null, courseTitle: null, sourceStatus: "available",
    createdAt: 1, updatedAt: 2, deletedAt: null,
  }));
});

afterEach(async () => {
  cleanup();
  await flushNotes();
  useQuickNoteWindow.setState(useQuickNoteWindow.getInitialState());
  vi.restoreAllMocks();
  jump.mockReset();
});

it("shows primed signals and array cells consistently in the live widget and the preview", async () => {
  renderWithProviders(reader("state", 1));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  const first = "Q'_3^{n+1}=D_3";
  const body = "首项 $" + first + "$、$Q′_{i}^{k+1}$、$x''_1^2$、$y‴_{j}^{k+1}$、$β″_i^2$。"
    + "\n\n$$\\begin{array}{c@{\\quad}c} A & B \\\\ \\cline{1-2} 0 & 1\\end{array}$$\n\n末行";
  write(editor, body);
  const markup = (el: Element) => {
    expect(el.querySelector(".katex-error")).toBeNull();
    expect(el.querySelectorAll("msubsup")).toHaveLength(5);
    expect(el.querySelectorAll("msubsup")[0]).toHaveTextContent("′");
    expect(el.querySelectorAll("msubsup")[2]).toHaveTextContent("′′");
    expect(el.querySelectorAll("msubsup")[3]).toHaveTextContent("′′′");
    expect(el.querySelectorAll("msubsup")[4]).toHaveTextContent("′′");
    expect(el.querySelectorAll("mtd")).toHaveLength(4);
    return Array.from(el.querySelectorAll("annotation"), node => node.textContent);
  };
  const live = markup(editor);
  fireEvent.click(screen.getByTestId("quick-note-preview-toggle"));
  expect(markup(screen.getByTestId("quick-note-preview"))).toEqual(live);
  fireEvent.click(screen.getByTestId("quick-note-preview-toggle"));
  const view = viewFor(editor);
  fireEvent.click(editor.querySelector(".ks-note-formula")!);
  const { from, to } = view.state.selection.main;
  expect(view.state.doc.sliceString(from, to)).toBe(first);
  expect(view.state.doc.toString()).toBe(body);
});

it("keeps unmarked indexed signals out of Markdown emphasis and edits the exact original range", async () => {
  renderWithProviders(reader("signals", 1));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  const view = viewFor(editor);
  const first = "Q′_3";
  const second = "Q'_{3}^{n+1}";
  const source = "本拍 " + first + "、下拍 " + second + "、x_i^2、a″_3^2、Q_A、B₀、x_i_j、z^3^2。"
    + "\n\n`Q'_3`、run_Q'_3.txt、[页面](https://test.invalid/Q'_3)、_强调_、A^B、Q_2。";
  write(editor, source);
  expect(editor.querySelectorAll(".ks-note-formula")).toHaveLength(7);
  expect(editor.querySelectorAll("msubsup")).toHaveLength(4);
  expect(editor.querySelector("em")).toHaveTextContent("强调");
  expect(editor.querySelector("code")).toHaveTextContent("Q'_3");
  expect(editor).toHaveTextContent("run_Q'_3.txt");
  expect(editor).toHaveTextContent("x_i_j、z^3^2");
  expect(screen.getByRole("button", { name: "编辑公式 Q_2" })).toBeInTheDocument();
  expect(editor.querySelector(".katex-error")).toBeNull();
  fireEvent.click(screen.getByRole("button", { name: "编辑公式 " + second }));
  await waitFor(() => expect(editor.querySelector(".ks-note-math-edit")).toHaveTextContent(second));
  expect(view.state.sliceDoc(view.state.selection.main.from, view.state.selection.main.to)).toBe(second);
  const changed = "Q'_{1}^{k+1}";
  act(() => view.dispatch(view.state.replaceSelection(changed)));
  // An undelimited variable closes as soon as the caret leaves it. Enter
  // at its end must still insert a newline, just as it does for plain text.
  expect(view.state.doc.toString()).toBe(source.replace(second, changed));
  expect(editor.querySelectorAll(".ks-note-formula")).toHaveLength(7);
  expect(editor.querySelectorAll("msubsup")).toHaveLength(4);
  fireEvent.keyDown(editor, { key: "Enter" });
  expect(view.state.doc.toString()).toBe(source.replace(second, changed + "\n"));
});

it("takes the reader page at insertion and returns to that page after scrolling", async () => {
  const view = renderWithProviders(reader("a", 16));
  expect(quickNotesApi.get).not.toHaveBeenCalled();
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  write(editor, "中文 $I=V/R$");
  await act(async () => { fireEvent.click(screen.getByTestId("quick-note-reference")); });
  const visible = viewFor(editor).state.doc.toString();
  expect(visible).toContain("第 16 页");
  expect(visible).not.toContain("ks-note-ref:");
  write(editor, "开头 " + visible + " 结尾");
  view.rerender(reader("a", 17));
  await act(async () => { await flushNotes(); });
  expect(quickNotesApi.save).toHaveBeenCalledWith(expect.objectContaining({
    materialId: "a", bodyMarkdown: expect.stringMatching(/^开头 .*\[第 16 页\]\(ks-note-ref:[a-f0-9-]+\).* 结尾$/),
    refs: [expect.objectContaining({ pageStart: 16, sourceMaterialId: "a" })],
  }));
  fireEvent.click(screen.getByTestId("quick-note-preview-toggle"));
  const preview = screen.getByTestId("quick-note-preview");
  expect(preview.querySelector(".katex")).toBeTruthy();
  fireEvent.click(preview.querySelector("button")!);
  expect(jump).toHaveBeenCalledWith(16);
});

it("edits a saved paragraph directly on the paper, preserving formatting, sources and undo across save and minimize", async () => {
  const saved: QuickNote = {
    id: "existing", materialId: "lecture", title: "运放", materialTitleSnapshot: "数电",
    bodyMarkdown: "**虚地** [第 4 页](ks-note-ref:abcd)\n\n- 电流\n- $I=V/R$\n\n> [助教](ks-note-ref:abc2)\n>\n> 同相输入",
    refs: [
      { id: "abcd", kind: "page", pageStart: 4, sourceMaterialId: "lecture" },
      { id: "abc2", kind: "tutor", sourceStatus: "missing" },
    ], revision: 3, courseId: null, courseTitle: null,
    sourceStatus: "available", createdAt: 1, updatedAt: 2, deletedAt: null,
  };
  vi.mocked(quickNotesApi.get).mockResolvedValue(saved);
  vi.mocked(quickNotesApi.save).mockImplementation(async input => ({ ...saved, bodyMarkdown: input.bodyMarkdown, revision: 4 }));
  renderWithProviders(reader("lecture", 4));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByRole("textbox", { name: "笔记正文" });
  expect(editor).toHaveAttribute("contenteditable", "true");
  expect(editor.querySelector("strong")).toHaveTextContent("虚地");
  expect(editor.querySelector(".katex")).toBeTruthy();
  expect(editor).toHaveTextContent("原回答已移除");
  expect(editor).not.toHaveTextContent(/ks-note-ref|\*\*|\$I/);
  expect(quickNotesApi.save).not.toHaveBeenCalled();
  const view = viewFor(editor);
  const at = view.state.doc.toString().indexOf("电流");
  act(() => view.dispatch({ changes: { from: at, insert: "支路" }, selection: { anchor: at + 2 } }));
  await act(async () => { await flushNotes(); });
  expect(quickNotesApi.save).toHaveBeenCalledWith(expect.objectContaining({
    expectedRevision: 3, bodyMarkdown: saved.bodyMarkdown.replace("电流", "支路电流"),
  }));
  expect(editor.querySelector(".katex")).toBeTruthy();
  fireEvent.click(screen.getByTestId("quick-note-minimize"));
  fireEvent.keyDown(window, { key: "N", ctrlKey: true, shiftKey: true });
  await waitFor(() => expect(editor).toHaveFocus());
  expect(view.state.selection.main.head).toBe(at + 2);
  act(() => { expect(undo(view)).toBe(true); });
  expect(editor).not.toHaveTextContent("支路");
  act(() => { expect(redo(view)).toBe(true); });
  expect(editor).toHaveTextContent("支路电流");
  fireEvent.click(screen.getByRole("button", { name: "第 4 页" }));
  expect(jump).toHaveBeenCalledWith(4);
});

it("edits only the clicked formula and finishes it before handling Enter or Escape elsewhere", async () => {
  renderWithProviders(reader("math", 4));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  const view = viewFor(editor);
  write(editor, "**功率** $P=UI$\n\n$$\ny = 1\n$$\n\n`$literal$`");
  expect(editor.querySelectorAll(".katex")).toHaveLength(2);
  const inline = screen.getByRole("button", { name: "编辑公式 P=UI" });
  fireEvent.click(inline);
  await waitFor(() => expect(editor.querySelector(".ks-note-math-edit")).toHaveTextContent("$P=UI$"));
  expect(editor.querySelector(".katex-display")).toBeInTheDocument();
  expect(editor.querySelector("strong")).toHaveTextContent("功率");
  expect(editor.querySelector("code")).toHaveTextContent("$literal$");
  act(() => view.dispatch(view.state.replaceSelection("P=I^2R")));
  fireEvent.keyDown(editor, { key: "Enter" });
  expect(editor.querySelectorAll(".katex")).toHaveLength(2);
  expect(view.state.doc.toString()).toBe("**功率** $P=I^2R$\n\n$$\ny = 1\n$$\n\n`$literal$`");
  fireEvent.click(screen.getByRole("button", { name: /编辑公式 y = 1/ }));
  await waitFor(() => expect(editor.querySelector(".ks-note-math-edit")).toBeInTheDocument());
  fireEvent.keyDown(editor, { key: "Escape" });
  expect(screen.getByTestId("quick-note-window")).toBeVisible();
  expect(editor.querySelectorAll(".katex")).toHaveLength(2);
});

it("redoes even when Shift+Z reports a lowercase key and another undo is available", async () => {
  renderWithProviders(reader("redo", 4));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  const view = viewFor(editor);
  write(editor, "第一步");
  await act(async () => { fireEvent.click(screen.getByTestId("quick-note-reference")); });
  const secondStep = view.state.doc.toString();
  expect(secondStep).toContain("第 4 页");
  const shortcut = { ctrlKey: true, key: "z", code: "KeyZ", keyCode: 90 };
  fireEvent.keyDown(editor, shortcut);
  expect(view.state.doc.toString()).toBe("第一步");
  for (const key of ["z", "Z"]) {
    fireEvent.keyDown(editor, { ...shortcut, key, shiftKey: true });
    expect(view.state.doc.toString()).toBe(secondStep);
    fireEvent.keyDown(editor, { ...shortcut, key, shiftKey: true });
    expect(view.state.doc.toString()).toBe(secondStep);
    fireEvent.keyDown(editor, shortcut);
  }
  expect(view.state.doc.toString()).toBe("第一步");
});

it("deletes visible letters at the edge of bold text without exposing stray markers", async () => {
  renderWithProviders(reader("erase", 4));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  const view = viewFor(editor);
  write(editor, "要点 **虚地**");
  fireEvent.keyDown(editor, { key: "Backspace" });
  expect(view.state.doc.toString()).toBe("要点 **虚**");
  expect(editor.querySelector("strong")).toHaveTextContent("虚");
  fireEvent.keyDown(editor, { key: "Backspace" });
  expect(view.state.doc.toString()).toBe("要点 ");
  write(editor, "**运放** 原理");
  act(() => view.dispatch({ selection: { anchor: 0 } }));
  fireEvent.keyDown(editor, { key: "Delete" });
  expect(view.state.doc.toString()).toBe("**放** 原理");
  fireEvent.keyDown(editor, { key: "Delete" });
  expect(view.state.doc.toString()).toBe(" 原理");
  write(editor, "复习 **输入电压**");
  act(() => view.dispatch({ selection: { anchor: 5, head: 9 } }));
  fireEvent.keyDown(editor, { key: "Backspace" });
  expect(view.state.doc.toString()).toBe("复习 ");
  write(editor, "> 电压 \\$");
  fireEvent.keyDown(editor, { key: "Backspace" });
  expect(view.state.doc.toString()).toBe("> 电压 ");
});

it("pastes a plain URL over the selected words without adding link syntax", async () => {
  renderWithProviders(reader("paste", 4));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  const view = viewFor(editor);
  write(editor, "参考资料 待替换 课后看");
  act(() => view.dispatch({ selection: { anchor: 5, head: 8 } }));
  const url = "https://example.org/lecture";
  fireEvent.paste(editor, { clipboardData: { getData: (format: string) => format === "text/plain" ? url : "" } });
  expect(view.state.doc.toString()).toBe("参考资料 " + url + " 课后看");
  expect(editor.querySelector("a")).toBeNull();
  act(() => { expect(undo(view)).toBe(true); });
  expect(view.state.doc.toString()).toBe("参考资料 待替换 课后看");
});

it("keeps literal page labels in existing text and quoted source separate from real links", async () => {
  renderWithProviders(reader("literal", 4));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  write(editor, "原文 〔第 4 页·1〕 ");
  await act(async () => { fireEvent.click(screen.getByTestId("quick-note-reference")); });
  expect(viewFor(editor).state.doc.toString()).toBe("原文 〔第 4 页·1〕 〔第 4 页·2〕");
  await act(async () => { addQuote.current!("摘录 〔第 4 页·2〕", { pageStart: 4, pageEnd: 4 }); });
  write(editor, viewFor(editor).state.doc.toString() + "继续");
  await act(async () => { await flushNotes(); });
  const saved = vi.mocked(quickNotesApi.save).mock.calls.at(-1)![0];
  expect(saved.bodyMarkdown).toContain("原文 〔第 4 页·1〕 ");
  expect(saved.bodyMarkdown.match(/ks-note-ref:/g)).toHaveLength(2);
  expect(editor).toHaveTextContent("摘录 〔第 4 页·2〕");
  fireEvent.click(screen.getByTestId("quick-note-preview-toggle"));
  expect(screen.getByTestId("quick-note-preview").querySelector("blockquote")).toHaveTextContent("摘录 〔第 4 页·2〕");
});

it("renders only local attachments in editable paper, keeps missing sources disabled and reuses the image while typing", async () => {
  const getImage = vi.spyOn(quickNotesApi, "getAttachment").mockResolvedValue("data:image/png;base64,AAAA");
  const original = "![第 1 页](ks-note-ref:ff1)\n\n[第 2 页](ks-note-ref:ff2)\n\n" +
    "![外部](https://example.org/a.png) [x](javascript:alert) <script>evil</script>\n\n" +
    "$\\includegraphics{https://example.org/b.png}$\n\n待修改";
  vi.mocked(quickNotesApi.get).mockResolvedValue({
    id: "my-note", materialId: "safe", title: "图片", materialTitleSnapshot: "图片",
    bodyMarkdown: original, refs: [
      { id: "ff1", kind: "image", sourceMaterialId: "safe", attachmentId: "local", pageStart: 1 },
      { id: "ff2", kind: "page", sourceStatus: "missing", sourceMaterialId: "safe", pageStart: 2 },
    ], revision: 1, courseId: null, courseTitle: null, sourceStatus: "available", createdAt: 1, updatedAt: 2, deletedAt: null,
  });
  renderWithProviders(reader("safe", 5));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  const image = await screen.findByAltText("第 1 页");
  expect(image).toHaveAttribute("src", "data:image/png;base64,AAAA");
  expect(getImage).toHaveBeenCalledWith("my-note", "local");
  expect(editor.querySelectorAll("img[src]")).toHaveLength(1);
  expect(editor.querySelector("a, script, iframe")).toBeNull();
  expect(screen.getByRole("button", { name: /第 2 页/ })).toBeDisabled();
  fireEvent.click(image);
  expect(jump).toHaveBeenCalledWith(1);
  const view = viewFor(editor);
  act(() => view.dispatch({ changes: { from: view.state.doc.length - 3, to: view.state.doc.length, insert: "已修改" } }));
  expect(screen.getByAltText("第 1 页")).toBe(image);
  await act(async () => { await flushNotes(); });
  expect(quickNotesApi.save).toHaveBeenCalledWith(expect.objectContaining({
    bodyMarkdown: original.replace("待修改", "已修改"),
  }));
  expect(getImage).toHaveBeenCalledTimes(1);
});

it("continues lists, toggles tasks and inserts a whole page link with a single undo step", async () => {
  renderWithProviders(reader("list", 9));
  fireEvent.click(screen.getByTestId("quick-note-toggle"));
  const editor = await screen.findByTestId("quick-note-editor");
  const view = viewFor(editor);
  write(editor, "- [ ] 复习\n- 错题");
  fireEvent.keyDown(editor, { key: "Enter" });
  expect(view.state.doc.toString()).toMatch(/错题\n- $/);
  fireEvent.click(screen.getByRole("checkbox", { name: "切换待办状态" }));
  expect(view.state.doc.toString()).toContain("- [x] 复习");
  const original = view.state.doc.toString();
  act(() => view.dispatch({ selection: { anchor: 6, head: 8 } }));
  await act(async () => { fireEvent.click(screen.getByTestId("quick-note-reference")); });
  expect(editor).toHaveTextContent("复习第 9 页");
  expect(view.state.selection.main.empty).toBe(true);
  act(() => { expect(undo(view)).toBe(true); });
  expect(view.state.doc.toString()).toBe(original);
  act(() => { expect(redo(view)).toBe(true); });
  expect(editor).toHaveTextContent("复习第 9 页");
  expect(view.state.selection.main.empty).toBe(true);
  fireEvent.keyDown(editor, { key: "Backspace" });
  expect(view.state.doc.toString()).toBe(original);
  expect(editor).not.toHaveTextContent(/〔|〕/);
});

it("keeps a delayed excerpt with its original document even after navigation", async () => {
  let resolve!: (note: QuickNote | null) => void;
  vi.mocked(quickNotesApi.get).mockReturnValueOnce(new Promise(done => { resolve = done; }));
  const view = renderWithProviders(reader("a", 16));
  act(() => addQuote.current!("摘录", { pageStart: 15, pageEnd: 16 }));
  view.rerender(reader("b", 2));
  const editor = await screen.findByTestId("quick-note-editor");
  await act(async () => { resolve(null); await flushNotes(); });
  expect(viewFor(editor).state.doc.length).toBe(0);
  expect(quickNotesApi.save).toHaveBeenCalledTimes(1);
  expect(quickNotesApi.save).toHaveBeenCalledWith(expect.objectContaining({
    materialId: "a", refs: [expect.objectContaining({ pageStart: 15, pageEnd: 16, quoteSnapshot: "摘录" })],
  }));
});

it("requires the reader to identify an unknown page", async () => {
  renderWithProviders(reader("c", 16));
  act(() => addQuote.current!("未定位的文本", null));
  const input = await screen.findByRole("spinbutton");
  expect(quickNotesApi.save).not.toHaveBeenCalled();
  fireEvent.change(input, { target: { value: "12" } });
  fireEvent.submit(input.closest("form")!);
  await waitFor(() => expect(screen.getByTestId("quick-note-editor")).toHaveTextContent("未定位的文本"));
  await act(async () => { await flushNotes(); });
  expect(quickNotesApi.save).toHaveBeenCalledWith(expect.objectContaining({
    refs: [expect.objectContaining({ pageStart: 12 })],
  }));
});

it("reads cross-page bounds in document order and only snapshots selected tutor text", () => {
  const { container } = renderWithProviders(<>
    <p data-pdf-text-layer-page="15">上页</p>
    <p data-pdf-text-layer-page="16">下页</p>
    <p data-quick-note-answer="message" data-conversation-id="chat" data-citations="[1]">这是选段。</p>
  </>);
  const [a, b, ai] = container.querySelectorAll("p");
  const sel = window.getSelection()!;
  sel.setBaseAndExtent(b.firstChild!, 2, a.firstChild!, 0);
  expect(selectedPages(sel)).toEqual({ pageStart: 15, pageEnd: 16 });
  expect(selectedAnswer(sel)).toBeNull();
  sel.setBaseAndExtent(ai.firstChild!, 2, ai.firstChild!, 4);
  expect(selectedPages(sel)).toBeNull();
  const saved = selectedAnswer(sel)!;
  expect(saved).toMatchObject({ kind: "tutor", conversationId: "chat", messageId: "message", quoteSnapshot: "选段", citationsJson: "[1]" });
  expect(saved.pageStart).toBeUndefined();
});

it("keeps the source snapshot literal while typesetting equations in the surrounding note", () => {
  const quoteSnapshot = "I_OHmax、Q_{i} 和 [图](https://example.com)\n$y_j$";
  const ref: QuickNoteRef = { id: "src", kind: "quote", quoteSnapshot };
  const body = "正文 $x_i$" + referenceMarkdown(ref, "p1") + "结论 Q_{i}^{2}";
  const { container } = renderWithProviders(<NotePreview body={body} refs={[ref]} onJump={jump} />);
  expect(container.querySelector("blockquote .katex, blockquote a, blockquote img")).toBeNull();
  expect(container.querySelector("blockquote")).toHaveTextContent(quoteSnapshot.replace("\n", " "));
  expect(container.querySelectorAll(".katex")).toHaveLength(2);
  expect(container.querySelector("msubsup")).not.toBeNull();
});

it("keeps quoted markup literal, blocks remote images and unknown links and disables missing pages", () => {
  const ref: QuickNoteRef = { id: "id", kind: "quote", sourceStatus: "missing", quoteSnapshot: "[例](https://example.com) <x> $3\n**字**" };
  const body = referenceMarkdown(ref, "p1") + "\n![img](https://example.com/i) [x](javascript:alert) <script>alert(2)</script>\n\n[x](ks-note-ref:bad)";
  const { container } = renderWithProviders(<NotePreview body={body} refs={[ref]} onJump={jump} />);
  expect(container.querySelector("a, img, script, strong, .katex")).toBeNull();
  expect(container.querySelector("blockquote")).toHaveTextContent("[例](https://example.com) <x> $3 **字**");
  expect(screen.getByRole("button")).toBeDisabled();
});

it("preserves excerpts of recalled answers and distinguishes them from live tutor sources", () => {
  const ref: QuickNoteRef = { id: "gone", kind: "tutor", sourceStatus: "missing", quoteSnapshot: "摘录内容" };
  const body = referenceMarkdown(ref, "AI") + "\n- $x$\n\n$$\ny = 1\n$$\n\n```js\nlet x = 1\n```";
  const { container } = renderWithProviders(<NotePreview body={body} refs={[ref]} onJump={jump} />);
  expect(container.querySelector("blockquote")).toHaveTextContent("摘录内容");
  expect(container.querySelector("li .katex")).toBeInTheDocument();
  expect(container.querySelector(".katex-display")).toBeInTheDocument();
  expect(container.querySelector("pre code")).toHaveTextContent("let x = 1");
  expect(container.querySelector("strong")).toHaveTextContent(/原回答已移除|Original answer removed/);
});

it("rejects empty, over-sized or out-of-page crops before allocating a bitmap", () => {
  const canvas = document.createElement("canvas");
  const rect = { x: 0.5, y: 0, width: 0.6, height: 0.5 };
  expect(() => cropPage(canvas, rect)).toThrow(RangeError);
  expect(() => cropPage(canvas, { ...rect, width: 0 })).toThrow(RangeError);
  canvas.width = 20000;
  expect(() => cropPage(canvas, { ...rect, width: 0.5 })).toThrow(RangeError);
});
