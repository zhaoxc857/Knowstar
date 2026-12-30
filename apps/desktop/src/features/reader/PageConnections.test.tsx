import { EditorView } from "@codemirror/view";
import { cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ReaderQuickNotes } from "@/features/quickNotes/ReaderQuickNotes";
import { useQuickNoteWindow } from "@/features/quickNotes/quickNoteWindow";
import { flushNotes } from "@/features/quickNotes/noteSession";
import { figureApi, type PageLink } from "@/lib/figureIpc";
import { api } from "@/lib/ipc";
import { invalidateAfterMistakeMutation, invalidateAfterPracticeAttempt, invalidateAfterQuestionBankMutation } from "@/lib/learningCacheSync";
import { quickNotesApi, type QuickNote } from "@/lib/quickNotesIpc";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";
import { linksOnPage, noteAnchors } from "./PageConnections";

const note: QuickNote = {
  id: "note", materialId: "slides", title: "数电笔记", materialTitleSnapshot: "数电",
  bodyMarkdown: "相邻关系\n\n[第 4 页](ks-note-ref:a)\n[第 2–3 页](ks-note-ref:b)",
  refs: [
    { id: "a", kind: "page", pageStart: 4, sourceMaterialId: "slides" },
    { id: "b", kind: "quote", pageStart: 2, pageEnd: 3, sourceMaterialId: "slides", quoteSnapshot: "两侧相邻" },
    { id: "c", kind: "quote", pageStart: 3, sourceMaterialId: "slides", quoteSnapshot: "已剪切" },
    { id: "d", kind: "page", pageStart: 3, sourceMaterialId: "other" },
    { id: "e", kind: "page", pageStart: 3, sourceMaterialId: "slides", sourceStatus: "changed" },
  ],
  revision: 3, courseId: null, courseTitle: null, sourceStatus: "available", createdAt: 1, updatedAt: 2, deletedAt: null,
};
const mistake: PageLink = { kind: "mistake", id: "a", page: 3, end: 4, title: "判断相邻", detail: "错误原因" };
const card: PageLink = { kind: "card", id: "a", page: 3, end: 3, title: "什么是无关项", detail: "无关项的定义" };

afterEach(async () => {
  cleanup();
  await flushNotes();
  useQuickNoteWindow.setState(useQuickNoteWindow.getInitialState());
  vi.restoreAllMocks();
});

it("filters removed or stale references, keeps new ones, and merges overlapping mistake links by kind and id", () => {
  const bodyMarkdown = note.bodyMarkdown + "[外部](ks-note-ref:d)[旧](ks-note-ref:e)![图](ks-note-ref:f)";
  const data = { note, bodyMarkdown, pending: [{ id: "f", kind: "image" as const, pageStart: 3, sourceMaterialId: "slides" }] };
  const links = [...noteAnchors(data, "slides"), mistake, card, { ...mistake, end: 5 }];
  expect(linksOnPage(links, 3).map(item => item.title)).toEqual(["两侧相邻", "", "判断相邻", "什么是无关项"]);
  expect(linksOnPage(links, 4).map(item => item.kind)).toEqual(["note", "mistake"]);
  expect(linksOnPage(links, 6)).toHaveLength(0);
  expect(noteAnchors({ ...data, note: { ...note, sourceStatus: "changed" } }, "slides")).toHaveLength(0);
  expect(noteAnchors({ ...data, note: { ...note, deletedAt: 2 } }, "slides")).toHaveLength(0);
  expect(noteAnchors({ ...data, bodyMarkdown: bodyMarkdown + "[撤销剪切](ks-note-ref:c)" }, "slides"))
    .toContainEqual(expect.objectContaining({ id: "c", title: "已剪切" }));
});

it("refreshes related mistakes without reloading ordinary flashcard collections", async () => {
  const qc = createTestQueryClient();
  const links = ["flashcards", "pageLinks", "slides", "sha"];
  const collection = ["flashcards", { courseId: "c" }];
  qc.setQueryData(collection, []);
  for (const invalidate of [invalidateAfterMistakeMutation, invalidateAfterPracticeAttempt, invalidateAfterQuestionBankMutation]) {
    qc.setQueryData(links, [mistake]);
    await invalidate(qc);
    expect(qc.getQueryState(links)?.isInvalidated).toBe(true);
    expect(qc.getQueryState(collection)?.isInvalidated).toBe(false);
  }
  qc.clear();
});

function reader(page: number) {
  return <main data-quick-note-workspace>
    <ReaderQuickNotes reader={{ materialId: "slides", page, pageCount: 8, title: "数电", slides: false, jump: vi.fn() }}
      sourceHash="sha" region={{ current: null }} addQuote={null} canCapture={false} />
  </main>;
}

it("opens only the active file on demand, follows page changes and selects the exact saved passage without editing", async () => {
  vi.spyOn(api, "appInfo").mockResolvedValue({ dataDir: "test" } as Awaited<ReturnType<typeof api.appInfo>>);
  vi.spyOn(quickNotesApi, "get").mockResolvedValue(note);
  vi.spyOn(quickNotesApi, "save");
  vi.spyOn(figureApi, "links").mockResolvedValue([mistake, card]);
  const view = renderWithProviders(reader(3));
  expect(quickNotesApi.get).not.toHaveBeenCalled();
  expect(figureApi.links).not.toHaveBeenCalled();
  const button = screen.getByTestId("reader-page-links");
  fireEvent.click(button);
  fireEvent.click(await screen.findByText(card.title));
  expect(screen.getByText(card.detail)).toBeVisible();
  expect(button).toHaveTextContent("3");
  view.rerender(reader(4));
  expect(screen.queryByText(card.title)).toBeNull();
  expect(screen.queryByText("两侧相邻")).toBeNull();
  expect(button).toHaveTextContent("2");
  expect(figureApi.links).toHaveBeenCalledOnce();
  expect(figureApi.links).toHaveBeenCalledWith("slides", "sha");
  fireEvent.keyDown(screen.getByRole("dialog"), { key: "Escape" });
  expect(button).toHaveFocus();
  view.rerender(reader(2));
  fireEvent.click(button);
  fireEvent.click(await screen.findByText("两侧相邻"));
  const editor = await screen.findByTestId("quick-note-editor");
  await waitFor(() => {
    const state = EditorView.findFromDOM(editor)!.state;
    expect(state.sliceDoc(state.selection.main.from, state.selection.main.to)).toContain("第 2–3 页");
  });
  expect(quickNotesApi.get).toHaveBeenCalledOnce();
  expect(quickNotesApi.save).not.toHaveBeenCalled();
});
