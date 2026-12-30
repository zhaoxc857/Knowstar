import { EditorView } from "@codemirror/view";
import { createElement } from "react";
import { act, cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api } from "@/lib/ipc";
import { quickNotesApi, type QuickNote, type QuickNoteSaveInput } from "@/lib/quickNotesIpc";
import { renderWithProviders } from "@/test/testUtils";
import { NotesPage } from "./NotesPage";
import { NoteSession } from "./noteSession";

function saved(input: QuickNoteSaveInput): QuickNote {
  return {
    ...input, id: "id-" + input.materialId, revision: input.expectedRevision + 1, refs: input.refs ?? [],
    materialTitleSnapshot: "Lecture", courseId: null, courseTitle: null, sourceStatus: "available",
    createdAt: 1, updatedAt: 2, deletedAt: null,
  };
}

describe("quick note sessions", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.spyOn(api, "appInfo").mockResolvedValue({ dataDir: "sandbox" } as Awaited<ReturnType<typeof api.appInfo>>);
    vi.spyOn(quickNotesApi, "get").mockResolvedValue(null);
    vi.spyOn(quickNotesApi, "save").mockImplementation(async input => saved(input));
  });
  afterEach(() => {
    cleanup();
    localStorage.clear();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("reuses an edit occurrence across autosaves but renews it after five minutes without edits", async () => {
    const session = new NoteSession("m");
    await session.load("Title");
    for (const bodyMarkdown of ["One", "Two", "Three"]) {
      session.edit({ bodyMarkdown });
      await vi.advanceTimersByTimeAsync(bodyMarkdown === "Two" ? 300_000 : 510);
    }
    const ids = vi.mocked(quickNotesApi.save).mock.calls.map(([input]) => input.editId);
    expect(ids[0]).toEqual(expect.any(String));
    expect(ids[1]).toEqual(ids[0]);
    expect(ids[2]).not.toEqual(ids[0]);
  });

  it("does not create empty notes, debounces per material and flushes sustained typing", async () => {
    const a = new NoteSession("a"), b = new NoteSession("b");
    await Promise.all([a.load("A"), b.load("B")]);
    a.edit({ bodyMarkdown: " " });
    await vi.advanceTimersByTimeAsync(510);
    expect(quickNotesApi.save).not.toHaveBeenCalled();
    a.edit({ bodyMarkdown: "甲" });
    b.edit({ bodyMarkdown: "乙" });
    await a.flush();
    expect(quickNotesApi.save).toHaveBeenCalledTimes(1);
    expect(quickNotesApi.save).toHaveBeenCalledWith(expect.objectContaining({ materialId: "a", bodyMarkdown: "甲" }));
    for (let i = 0; i < 8; i++) {
      b.edit({ bodyMarkdown: "乙" + i });
      await vi.advanceTimersByTimeAsync(400);
    }
    expect(quickNotesApi.save).toHaveBeenCalledTimes(2);
    expect(quickNotesApi.save).toHaveBeenLastCalledWith(expect.objectContaining({ materialId: "b", bodyMarkdown: "乙7" }));
  });

  it("refreshes a clean note after an Agent write and never replaces typing during a refresh", async () => {
    const session = new NoteSession("m");
    await session.load("Notes");
    const savedNote = saved({ materialId: "m", expectedRevision: 0, title: "Notes", bodyMarkdown: "New version" });
    vi.mocked(quickNotesApi.get).mockResolvedValue(savedNote);
    await session.refreshAfterAgent();
    expect(session.state.getState()).toMatchObject({ status: "saved", bodyMarkdown: "New version" });
    const refresh = session.refreshAfterAgent();
    session.edit({ bodyMarkdown: "Typing" });
    await refresh;
    expect(session.state.getState()).toMatchObject({ status: "dirty", bodyMarkdown: "Typing" });
    await session.refreshAfterAgent();
    expect(session.state.getState().bodyMarkdown).toBe("Typing");
  });

  it("serializes writes without overwriting newer text or losing a new reference", async () => {
    const a = new NoteSession("a");
    await a.load("A");
    let finish!: (note: QuickNote) => void;
    vi.mocked(quickNotesApi.save).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }));
    a.edit({ bodyMarkdown: "1" });
    const saving = a.flush();
    a.edit({ bodyMarkdown: "2" }, { id: "ref", kind: "page", pageStart: 16 });
    finish(saved(vi.mocked(quickNotesApi.save).mock.calls[0][0]));
    expect(await saving).toBe(true);
    expect(quickNotesApi.save).toHaveBeenLastCalledWith(expect.objectContaining({
      expectedRevision: 1, bodyMarkdown: "2", refs: [expect.objectContaining({ pageStart: 16 })],
    }));
    expect(a.state.getState()).toMatchObject({ bodyMarkdown: "2", status: "saved" });
  });

  it("keeps failed edits on reload and detects a stale revision without overwriting it", async () => {
    const a = new NoteSession("a");
    await a.load("Lecture");
    a.edit({ bodyMarkdown: "我的草稿" });
    vi.mocked(quickNotesApi.save).mockRejectedValueOnce(new Error("disk full"));
    expect(await a.flush()).toBe(false);
    const reopened = new NoteSession("a");
    await reopened.load("Lecture");
    expect(reopened.state.getState()).toMatchObject({ bodyMarkdown: "我的草稿", status: "error" });
    vi.mocked(quickNotesApi.save).mockRejectedValueOnce({ code: "conflict" });
    expect(await reopened.flush()).toBe(false);
    expect(reopened.state.getState().status).toBe("conflict");
    vi.mocked(quickNotesApi.get).mockResolvedValue(saved({ materialId: "a", expectedRevision: 0, title: "A", bodyMarkdown: "其他窗口" }));
    await reopened.loadLatest();
    expect(reopened.state.getState()).toMatchObject({ bodyMarkdown: "其他窗口", backups: [{ bodyMarkdown: "我的草稿" }] });
  });

  it("keeps the original draft revision across edits, blur and another reload", async () => {
    const draft = { materialId: "a", expectedRevision: 1, title: "旧标题", bodyMarkdown: "草稿", refs: [] };
    localStorage.setItem("knowstar.quickNote:sandbox:a", JSON.stringify(draft));
    vi.mocked(quickNotesApi.get).mockResolvedValue(saved({ ...draft, bodyMarkdown: "新版" }));
    const first = new NoteSession("a");
    await first.load("A");
    expect(first.state.getState().status).toBe("conflict");
    first.edit({ bodyMarkdown: "草稿续写" });
    expect(await first.flush()).toBe(false);
    const second = new NoteSession("a");
    await second.load("A");
    expect(second.state.getState()).toMatchObject({ status: "conflict", bodyMarkdown: "草稿续写" });
    expect(await second.flush()).toBe(false);
    expect(quickNotesApi.save).not.toHaveBeenCalled();
    await Promise.all([second.loadLatest(), second.loadLatest()]);
    expect(second.state.getState()).toMatchObject({
      bodyMarkdown: "新版", backups: [{ bodyMarkdown: "草稿续写", expectedRevision: 1 }],
    });
    second.edit({ bodyMarkdown: "已合并" });
    expect(await second.flush()).toBe(true);
    expect(quickNotesApi.save).toHaveBeenCalledWith(expect.objectContaining({ expectedRevision: 2 }));
  });

  it("keeps a failing window's recovery copy when another window finishes its write", async () => {
    const a = new NoteSession("a"), b = new NoteSession("a");
    await Promise.all([a.load("A"), b.load("A")]);
    let finish!: (note: QuickNote) => void;
    vi.mocked(quickNotesApi.save).mockReturnValueOnce(new Promise(resolve => { finish = resolve; }))
      .mockRejectedValueOnce(new Error("disk full"));
    a.edit({ bodyMarkdown: "已保存" });
    const saving = a.flush();
    b.edit({ bodyMarkdown: "另一窗口" });
    expect(await b.flush()).toBe(false);
    const database = saved(vi.mocked(quickNotesApi.save).mock.calls[0][0]);
    finish(database);
    expect(await saving).toBe(true);
    vi.mocked(quickNotesApi.get).mockResolvedValue(database);
    const reopened = new NoteSession("a");
    await reopened.load("A");
    expect(reopened.state.getState()).toMatchObject({
      status: "conflict", bodyMarkdown: "另一窗口", note: { bodyMarkdown: "已保存" },
    });
  });

  it("forks two edits recovered from the same draft and exposes both after a restart", async () => {
    const draft = { materialId: "a", expectedRevision: 0, title: "A", bodyMarkdown: "草稿", refs: [] };
    localStorage.setItem("knowstar.quickNote:sandbox:a", JSON.stringify(draft));
    const a = new NoteSession("a"), b = new NoteSession("a");
    await Promise.all([a.load("A"), b.load("A")]);
    vi.mocked(quickNotesApi.save).mockRejectedValue(new Error("disk full"));
    a.edit({ bodyMarkdown: "甲" });
    expect(await a.flush()).toBe(false);
    await vi.advanceTimersByTimeAsync(10);
    b.edit({ bodyMarkdown: "乙" });
    expect(await b.flush()).toBe(false);
    const reopened = new NoteSession("a");
    await reopened.load("A");
    expect(reopened.state.getState()).toMatchObject({
      status: "conflict", bodyMarkdown: "乙", backups: [{ bodyMarkdown: "甲" }],
    });
    expect(await reopened.flush()).toBe(false);
  });

  it("never discards conflict text when local backup fails", async () => {
    const a = new NoteSession("a");
    await a.load("A");
    vi.mocked(quickNotesApi.save).mockRejectedValueOnce({ code: "conflict" });
    a.edit({ bodyMarkdown: "不能丢失" });
    await a.flush();
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => { throw new Error("quota"); });
    await a.loadLatest();
    expect(a.state.getState()).toMatchObject({
      status: "conflict", recoveryFailed: true, bodyMarkdown: "不能丢失", backups: [],
    });
  });

  it("lets a deleted note's draft be backed up before restoring and reusing its reference", async () => {
    vi.useRealTimers();
    const ref = { id: "abc", kind: "page", sourceMaterialId: "a", pageStart: 9 };
    const draft = { materialId: "a", expectedRevision: 2, title: "本地", bodyMarkdown: "[页](ks-note-ref:abc)", refs: [ref] };
    localStorage.setItem("knowstar.quickNote:sandbox:a", JSON.stringify(draft));
    const trash = { ...saved({ materialId: "a", expectedRevision: 1, title: "回收站版本", bodyMarkdown: "原文" }), deletedAt: 9 };
    vi.mocked(quickNotesApi.get).mockResolvedValue(trash);
    vi.spyOn(quickNotesApi, "restore").mockResolvedValue({ ...trash, deletedAt: null, revision: 3 });
    vi.spyOn(api, "courseList").mockResolvedValue([]);
    vi.spyOn(api, "materialList").mockResolvedValue([]);
    vi.spyOn(quickNotesApi, "list").mockResolvedValue([]);
    renderWithProviders(createElement(NotesPage), { route: "/notes?material=a" });
    expect(await screen.findByText(draft.bodyMarkdown)).toBeVisible();
    expect(screen.queryByRole("button", { name: "恢复笔记" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "载入最新版本" }));
    const restore = await screen.findByRole("button", { name: "恢复笔记" });
    expect(screen.getByText("原文")).toBeVisible();
    fireEvent.click(screen.getByText("查看冲突前的草稿"));
    expect(screen.getByText(draft.bodyMarkdown)).toBeVisible();
    fireEvent.click(restore);
    const body = await screen.findByRole("textbox", { name: "笔记正文" });
    expect(quickNotesApi.restore).toHaveBeenCalledWith("id-a", 2);
    expect(body).toHaveTextContent("原文");
    expect(quickNotesApi.save).not.toHaveBeenCalled();
    const view = EditorView.findFromDOM(body)!;
    act(() => view.dispatch({ changes: { from: view.state.doc.length, insert: draft.bodyMarkdown } }));
    fireEvent.blur(body);
    expect(quickNotesApi.save).toHaveBeenCalledWith(expect.objectContaining({ expectedRevision: 3, refs: [ref] }));
  });
});
