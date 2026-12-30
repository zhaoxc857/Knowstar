import { EditorView } from "@codemirror/view";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, type Material } from "@/lib/ipc";
import { quickNotesApi, type QuickNote, type QuickNoteSummary } from "@/lib/quickNotesIpc";
import { renderWithProviders } from "@/test/testUtils";
import { NotesPage } from "./NotesPage";

const note: QuickNote = {
  id: "note-1", materialId: "lecture", materialTitleSnapshot: "第一讲",
  courseId: "math", courseTitle: "高等数学", sourceStatus: "available",
  title: "复习提纲", bodyMarkdown: "导数的几何意义", refs: [],
  revision: 7, createdAt: 1, updatedAt: 2, deletedAt: null,
};

function summary(item: QuickNote): QuickNoteSummary {
  return { ...item, excerpt: item.bodyMarkdown };
}

function openNotes(selected = false) {
  return renderWithProviders(<NotesPage />, { route: selected ? "/notes?material=lecture" : "/notes" });
}

describe("My Notes", () => {
  beforeEach(() => {
    vi.spyOn(api, "appInfo").mockResolvedValue({ version: "test", dataDir: "notes-test" });
    vi.spyOn(api, "courseList").mockResolvedValue([]);
    vi.spyOn(api, "materialList").mockResolvedValue([]);
    vi.spyOn(quickNotesApi, "list").mockResolvedValue([summary(note)]);
    vi.spyOn(quickNotesApi, "get").mockResolvedValue(note);
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("submits trimmed Chinese searches with the course and material filters, clearing a stale material when the course changes", async () => {
    const course = { description: null, isImplicit: false, materialCount: 1, createdAt: 1, updatedAt: 2 };
    vi.mocked(api.courseList).mockResolvedValue([
      { ...course, id: "math", title: "高等数学" },
      { ...course, id: "physics", title: "大学物理" },
      { ...course, id: "implicit", title: "隐式课程", isImplicit: true },
    ]);
    const lecture: Material = {
      id: "lecture", title: "第一讲", courseId: "math", kind: "pdf", pageCount: 10,
      parseStatus: "ready", filePath: "lecture.pdf", sha256: "hash", lang: null,
      warnings: [], visionUsed: false, visionSkippedReason: null, createdAt: 1, updatedAt: 2,
    };
    vi.mocked(api.materialList).mockResolvedValue([lecture, { ...lecture, id: "lab", title: "实验课", courseId: "physics" }]);
    vi.mocked(quickNotesApi.list).mockImplementation(async input => input?.courseId === "physics" ? [] : [summary(note)]);
    openNotes();
    const courses = screen.getByRole("combobox", { name: "全部课程" });
    const materials = screen.getByRole("combobox", { name: "全部资料" });
    await within(materials).findByRole("option", { name: "实验课" });
    expect(within(courses).queryByText("隐式课程")).not.toBeInTheDocument();
    fireEvent.change(courses, { target: { value: "math" } });
    expect(within(materials).queryByText("实验课")).not.toBeInTheDocument();
    fireEvent.change(materials, { target: { value: "lecture" } });
    const search = screen.getByRole("searchbox");
    fireEvent.change(search, { target: { value: "导" } });
    fireEvent.change(search, { target: { value: "  导数  " } });
    await waitFor(() => expect(quickNotesApi.list).toHaveBeenLastCalledWith(expect.objectContaining({
      query: "导数", courseId: "math", materialId: "lecture", deleted: false, offset: 0,
    })));
    expect(quickNotesApi.list).not.toHaveBeenCalledWith(expect.objectContaining({ query: "导" }));
    expect(await screen.findByText("复习提纲")).toBeInTheDocument();
    fireEvent.change(courses, { target: { value: "physics" } });
    expect(materials).toHaveValue("");
    expect(await screen.findByText("暂无笔记")).toBeInTheDocument();
    expect(quickNotesApi.list).toHaveBeenLastCalledWith(expect.objectContaining({
      query: "导数", courseId: "physics", materialId: undefined, offset: 0,
    }));
  });

  it("opens a paper from the board, keeps its color and returns to the filtered board without saving an edit", async () => {
    const save = vi.spyOn(quickNotesApi, "save");
    openNotes();
    const search = screen.getByRole("searchbox");
    fireEvent.change(search, { target: { value: "导数" } });
    await waitFor(() => expect(quickNotesApi.list).toHaveBeenCalledWith(expect.objectContaining({ query: "导数" })));
    const paper = await screen.findByRole("button", { name: /复习提纲/ });
    expect(paper).toHaveAttribute("data-paper", "yellow");
    fireEvent.click(paper);
    expect(await screen.findByTestId("quick-note-editor")).toHaveTextContent("导数的几何意义");
    fireEvent.click(await screen.findByTestId("quick-note-paper-mint"));
    expect(screen.getByRole("button", { name: /复习提纲/ })).toHaveAttribute("aria-current", "true");
    fireEvent.click(screen.getByRole("button", { name: "返回便签列表" }));
    expect(await screen.findByRole("button", { name: /复习提纲/ })).toHaveAttribute("data-paper", "mint");
    expect(search).toHaveValue("导数");
    expect(screen.queryByRole("textbox", { name: "笔记正文" })).toBeNull();
    expect(save).not.toHaveBeenCalled();
  });

  it("shares the detail background opacity with the board without saving or remounting the editor", async () => {
    const save = vi.spyOn(quickNotesApi, "save");
    openNotes(true);
    const editor = await screen.findByTestId("quick-note-editor");
    fireEvent.click(screen.getByTestId("quick-note-paper-custom"));
    fireEvent.change(screen.getByTestId("quick-note-paper-opacity"), { target: { value: "36" } });
    fireEvent.click(screen.getByTestId("quick-note-paper-done"));
    expect(screen.getByTestId("quick-note-editor")).toBe(editor);
    fireEvent.click(screen.getByRole("button", { name: "返回便签列表" }));
    const card = await screen.findByRole("button", { name: /复习提纲/ });
    expect(card.style.getPropertyValue("--paper-opacity")).toBe("36%");
    expect(card.style.opacity).toBe("");
    fireEvent.click(card);
    fireEvent.click(await screen.findByTestId("quick-note-paper-custom"));
    fireEvent.change(screen.getByTestId("quick-note-paper-opacity"), { target: { value: "100" } });
    expect(save).not.toHaveBeenCalled();
  });

  it("shows readable source labels even when the excerpt ends inside a reference", async () => {
    vi.mocked(quickNotesApi.list).mockResolvedValue([{
      ...summary(note), excerpt: "**复习**\n\n![第 4 页](ks-note-ref:3fea-2)\n\n> [AI 助教回答](ks-no",
    }]);
    openNotes();
    const row = await screen.findByRole("button", { name: /复习提纲/ });
    expect(row).toHaveTextContent("复习 第 4 页 AI 助教回答");
    expect(row).not.toHaveTextContent("ks-no");
  });

  it("requires confirmation before deletion, then restores the read-only trash entry with its latest revision", async () => {
    let stored = note;
    vi.mocked(quickNotesApi.list).mockImplementation(async input =>
      input?.deleted === !!stored.deletedAt ? [summary(stored)] : []);
    vi.mocked(quickNotesApi.get).mockImplementation(async () => stored);
    vi.spyOn(quickNotesApi, "delete").mockImplementation(async () =>
      stored = { ...stored, deletedAt: 10, revision: 8 });
    vi.spyOn(quickNotesApi, "restore").mockImplementation(async () =>
      stored = { ...stored, deletedAt: null, revision: 9 });
    openNotes();
    fireEvent.click(await screen.findByRole("button", { name: /复习提纲/ }));
    const remove = await screen.findByRole("button", { name: "删除" });
    expect(quickNotesApi.get).toHaveBeenCalledWith("lecture");
    fireEvent.click(remove);
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "取消" }));
    expect(quickNotesApi.delete).not.toHaveBeenCalled();
    fireEvent.click(remove);
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "删除" }));
    await screen.findByText("暂无笔记");
    expect(quickNotesApi.delete).toHaveBeenCalledWith("note-1", 7);
    const trash = screen.getByRole("button", { name: "回收站" });
    fireEvent.click(trash);
    fireEvent.click(await screen.findByRole("button", { name: /复习提纲/ }));
    const restore = await screen.findByRole("button", { name: "恢复笔记" });
    expect(screen.queryByRole("textbox", { name: "笔记正文" })).not.toBeInTheDocument();
    fireEvent.click(restore);
    expect(await screen.findByRole("textbox", { name: "笔记正文" })).toHaveTextContent(note.bodyMarkdown);
    expect(quickNotesApi.restore).toHaveBeenCalledWith("note-1", 8);
    expect(trash).toHaveAttribute("aria-pressed", "false");
    expect(await screen.findByRole("button", { name: /复习提纲/ })).toHaveAttribute("aria-current", "true");
  });

  it("waits for the last edit before exporting from a deep link and only reports a completed export", async () => {
    let finish!: (saved: QuickNote) => void;
    vi.spyOn(quickNotesApi, "save").mockReturnValue(new Promise(resolve => { finish = resolve; }));
    vi.spyOn(quickNotesApi, "export").mockResolvedValueOnce(null).mockResolvedValue("notes/lecture.md");
    openNotes(true);
    const body = await screen.findByRole("textbox", { name: "笔记正文" });
    const view = EditorView.findFromDOM(body)!;
    act(() => view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: "新内容" } }));
    const download = screen.getByRole("button", { name: "导出 Markdown" });
    fireEvent.click(download);
    expect(quickNotesApi.save).toHaveBeenCalledWith(expect.objectContaining({
      materialId: "lecture", expectedRevision: 7, bodyMarkdown: "新内容",
    }));
    expect(quickNotesApi.export).not.toHaveBeenCalled();
    finish({ ...note, bodyMarkdown: "新内容", revision: 8 });
    await waitFor(() => expect(download).toBeEnabled());
    expect(quickNotesApi.export).toHaveBeenCalledWith("note-1");
    expect(screen.queryByText(/已导出到/)).not.toBeInTheDocument();
    fireEvent.click(download);
    expect(await screen.findByText("已导出到 notes/lecture.md")).toBeInTheDocument();
    expect(quickNotesApi.export).toHaveBeenCalledTimes(2);
  });
});
