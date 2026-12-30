import { act, cleanup, fireEvent, render, renderHook, screen, waitFor, within } from "@testing-library/react";
import { listen } from "@tauri-apps/api/event";
import { QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes, useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { extractDocCitationIds } from "@/components/docPlugins";
import {
  api,
  type AppSettings,
  type ResolvedChunk,
  type TutorMessage,
  type TutorSendResult,
  type TutorSession,
} from "@/lib/ipc";
import {
  DEFAULT_TUTOR_PANEL_WIDTH,
  TUTOR_PANEL_WIDTH_STORAGE_KEY,
  useTutorDrawerStore,
} from "@/stores/tutorDrawerStore";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";
import { TutorDrawer } from "./TutorDrawer";
import { normalizeTutorCitations } from "./citationNormalize";
import { useDeleteTutorSessionMutation } from "./tutorSessionHelpers";

const eventHandlers = new Map<string, Set<(event: { payload: unknown }) => void>>();

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, cb: (event: { payload: unknown }) => void) => {
    let set = eventHandlers.get(name);
    if (!set) {
      set = new Set();
      eventHandlers.set(name, set);
    }
    set.add(cb);
    return () => {
      set?.delete(cb);
    };
  }),
}));

function emitTauriEvent(name: string, payload: unknown) {
  act(() => {
    for (const cb of eventHandlers.get(name) ?? []) {
      cb({ payload });
    }
  });
}

const SETTINGS_WITH_MAIN: AppSettings = {
  uiLang: "en-US",
  outputLang: null,
  theme: "system",
  roles: {
    main: { providerId: "p1", model: "deepseek-chat" },
  },
};

const SAMPLE_CHUNK: ResolvedChunk = {
  chunkId: "ck_la_04",
  materialId: "m_la",
  materialTitle: "Linear Algebra",
  sectionId: "sec_1",
  sectionTitle: "Eigenvalues",
  pageStart: 12,
  pageEnd: 12,
  bboxJson: null,
  snippet: "An eigenvector v of matrix A satisfies Av = lambda v.",
};

function LocationProbe() {
  const loc = useLocation();
  return <div data-testid="location-probe">{`${loc.pathname}${loc.search}`}</div>;
}

describe("TutorDrawer", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    eventHandlers.clear();
    window.localStorage.removeItem("knowstar.smartSkillMode");
    window.localStorage.removeItem(TUTOR_PANEL_WIDTH_STORAGE_KEY);
    useTutorDrawerStore.setState({
      isOpen: false,
      panelWidth: DEFAULT_TUTOR_PANEL_WIDTH,
      selectedSessionId: null,
      readerContext: null,
      draftPrompt: "",
      smartSkillMode: false,
      context: {
        scopeType: "global",
        scopeId: null,
        materialId: null,
        kpId: null,
        mistakeId: null,
        artifactId: null,
        page: null,
        sectionTitle: null,
        selectionText: null,
        label: null,
      },
    });
  });

  async function openHistory(turns: Array<Partial<TutorMessage>> = []) {
    const session: TutorSession = {
      id: "history", title: "History", scopeType: "material", scopeId: "m_la", materialId: "m_la",
      kpId: null, mistakeId: null, artifactId: null, providerId: null, modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z", updatedAt: "2026-12-03T10:00:00.000Z",
    };
    const other = { ...session, id: "other", title: "Other" };
    const messages = turns.map((turn, i): TutorMessage => ({
      id: "m" + i, sessionId: session.id, role: "user", content: "Question " + i,
      citations: [], citationsJson: null, contextSnippet: null,
      createdAt: session.createdAt, tokenIn: 0, tokenOut: 0, ...turn,
    }));
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockImplementation(async () => [{ ...session }, other]);
    vi.spyOn(api, "tutorSessionGet").mockImplementation(async id => id === session.id
      ? { session: { ...session }, messages: messages.slice() } : { session: other, messages: [] });
    const send = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "stream", userMessageId: "new-question", assistantMessageId: "new-reply",
    });
    const recall = vi.spyOn(api, "tutorTurnRecall").mockResolvedValue({ session, messages: [] });
    useTutorDrawerStore.getState().openTutor({
      scopeType: "material", scopeId: "m_la", materialId: "m_la", page: 9, selectionText: "different text",
    }, { sessionId: session.id });
    renderWithProviders(<TutorDrawer />);
    await screen.findByText("deepseek-chat");
    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    return { input, session, messages, send, recall };
  }

  function enter(input: HTMLElement, content: string) {
    fireEvent.change(input, { target: { value: content } });
    fireEvent.keyDown(input, { key: "Enter" });
  }

  const success = {
    streamId: "stream", sessionId: "history", messageId: "new-reply",
    content: "Reply", citations: [], cancelled: false,
  };

  it("keeps the reader's position during streaming and resumes following only inside the conversation", async () => {
    const { input, send } = await openHistory([{}]);
    enter(input, "Explain slowly");
    await waitFor(() => expect(send).toHaveBeenCalled());
    const viewport = document.querySelector<HTMLElement>("[data-quick-note-tutor-messages]")!;
    Object.defineProperties(viewport, {
      scrollHeight: { value: 900, writable: true }, clientHeight: { value: 300 },
    });
    const emit = (delta: string) => act(() => {
      emitTauriEvent("llm:delta", { ...success, delta, reasoningDelta: null });
    });
    viewport.scrollTop = 560;
    fireEvent.scroll(viewport);
    emit("First part");
    await screen.findByText(/First part/);
    expect(viewport.scrollTop).toBe(560);
    const jump = { name: /回到最新消息|Jump to latest message/ };
    fireEvent.click(screen.getByRole("button", jump));
    expect(viewport.scrollTop).toBe(600);
    expect(screen.queryByRole("button", jump)).toBeNull();
    Object.defineProperty(viewport, "scrollHeight", { value: 1000 });
    emit(" and second part");
    await waitFor(() => expect(viewport.scrollTop).toBe(700));
  });

  it("typesets the learner's question and draft without altering recalled text or loading attachments", async () => {
    const content = "求 $Q_3^{n+1}=\\overline{Q_3^n}$，![remote](https://example.test/q.png)";
    const { input, send } = await openHistory([{ content }]);
    const viewport = document.querySelector<HTMLElement>("[data-quick-note-tutor-messages]")!;
    expect(viewport.querySelectorAll("msubsup")).toHaveLength(2);
    expect(viewport.querySelector("mover")).not.toBeNull();
    expect(viewport.querySelector('img[src*="example.test"],.katex-error')).toBeNull();
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(input).toHaveValue(content);
    const composer = input.closest(".ks-composer")!;
    await waitFor(() => expect(composer.querySelectorAll("msubsup")).toHaveLength(2));
    expect(composer.querySelector("img,.katex-error")).toBeNull();
    expect(send).not.toHaveBeenCalled();
  });

  it("browses questions with arrows without rewriting messages, reusing old excerpts or stealing editing keys", async () => {
    const { input, send, recall } = await openHistory([
      { content: "第一问", contextSnippet: "旧资料" },
      { role: "assistant", content: "第一答" },
      { content: "/quiz 第二问" },
      { role: "assistant", content: "第二答" },
    ]);
    const up = () => fireEvent.keyDown(input, { key: "ArrowUp" });
    const down = () => fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "ArrowUp", isComposing: true });
    expect(input).toHaveValue("");
    up();
    expect(input).toHaveValue("/quiz 第二问");
    expect(screen.queryByRole("listbox")).toBeNull();
    up();
    expect(input).toHaveValue("第一问");
    down();
    expect(input).toHaveValue("/quiz 第二问");
    down();
    expect(input).toHaveValue("");
    fireEvent.change(input, { target: { value: "我的草稿\n第二行" } });
    up();
    expect(input).toHaveValue("我的草稿\n第二行");
    fireEvent.change(input, { target: { value: "" } });
    up();
    up();
    fireEvent.change(input, { target: { value: "第一问补充" } });
    down();
    expect(input).toHaveValue("第一问补充");
    expect(send).not.toHaveBeenCalled();
    expect(recall).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
    expect(send.mock.calls[0][0].contextSnippet).toContain("different text");
    expect(send.mock.calls[0][0].replaceFromMessageId).toBeUndefined();
  });

  it("shows actual source coverage even before acknowledgement, and ignores progress from other turns", async () => {
    const { input, send } = await openHistory();
    const step = (progress: object, messageId = "new-reply") => emitTauriEvent("llm:delta", {
      streamId: "stream", sessionId: "history", messageId, delta: "", reasoningDelta: null, progress,
    });
    send.mockImplementationOnce(async () => {
      step({ phase: "gatheringContext" });
      return { streamId: "stream", userMessageId: "new-question", assistantMessageId: "new-reply" };
    });
    enter(input, "/quiz 特征值");
    await waitFor(() => expect(screen.getByTestId("tutor-progress")).toHaveTextContent("整理学习上下文"));
    act(() => step({ phase: "generating", sourceCount: 3, contextTrimmed: true }));
    const progress = screen.getByTestId("tutor-progress");
    expect(progress).toHaveTextContent("3 段资料");
    expect(progress).toHaveTextContent("已截短");
    act(() => step({ phase: "checkingCitations" }, "other"));
    expect(progress).not.toHaveTextContent("核对引用");
    act(() => step({ phase: "checkingCitations" }));
    expect(progress).toHaveTextContent("核对引用");
    expect(screen.getByText("部分上下文已截短")).toBeVisible();
    act(() => emitTauriEvent("llm:done", success));
    expect(screen.queryByTestId("tutor-progress")).toBeNull();
    expect(await screen.findByText("Reply")).toBeVisible();
    expect(screen.getByText("部分上下文已截短")).toHaveAttribute("title", expect.stringContaining("缩小"));
    act(() => step({ phase: "selectingSkills" }));
    expect(screen.queryByTestId("tutor-progress")).toBeNull();
    enter(input, "只看第一章");
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
    expect(screen.queryByText("部分上下文已截短")).toBeNull();
  });

  it("rejects stale text, errors and terminal events that do not match the acknowledged turn", async () => {
    const { input, send } = await openHistory();
    enter(input, "Show me the proof");
    await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
    enter(input, "Next step");
    emitTauriEvent("llm:delta", { ...success, messageId: "older", delta: "Wrong answer", reasoningDelta: null });
    expect(screen.queryByText("Wrong answer")).toBeNull();
    emitTauriEvent("llm:error", { ...success, sessionId: "other", code: "ERROR", message: "Other session" });
    emitTauriEvent("llm:done", { ...success, messageId: "older" });
    expect(screen.getByTestId("tutor-progress")).toBeVisible();
    expect(send).toHaveBeenCalledTimes(1);
    emitTauriEvent("llm:done", success);
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
  });

  it("queues follow-ups in order, preserves their context and only advances on the matching reply", async () => {
    const { input, send } = await openHistory();
    send.mockResolvedValueOnce({ streamId: "stream", userMessageId: "new-question", assistantMessageId: "new-reply" })
      .mockResolvedValueOnce({ streamId: "s2", userMessageId: "q2", assistantMessageId: "a2" });
    enter(input, "Explain the proof");
    await screen.findByTestId("tutor-stop-btn");
    enter(input, "Give a counterexample");
    expect(input).toHaveValue("");
    act(() => {
      const { context } = useTutorDrawerStore.getState();
      useTutorDrawerStore.setState({
        context: { ...context, page: 17, selectionText: "new selection" }, smartSkillMode: true,
      });
    });
    fireEvent.change(input, { target: { value: "Now quiz me" } });
    fireEvent.click(screen.getByTestId("tutor-enqueue"));
    fireEvent.change(input, { target: { value: "Still writing" } });
    expect(send).toHaveBeenCalledTimes(1);
    expect(screen.getAllByTestId("tutor-queued-item")).toHaveLength(2);
    emitTauriEvent("llm:done", { ...success, streamId: "unrelated" });
    expect(send).toHaveBeenCalledTimes(1);
    emitTauriEvent("llm:done", success);
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
    expect(send.mock.calls[1][0]).toMatchObject({
      sessionId: "history", content: "Give a counterexample", contextSnippet: expect.stringContaining("different text"),
      providerId: "p1", modelId: "deepseek-chat", smartSkillMode: false,
    });
    emitTauriEvent("llm:done", success);
    expect(send).toHaveBeenCalledTimes(2);
    emitTauriEvent("llm:done", { ...success, streamId: "s2", messageId: "a2" });
    await waitFor(() => expect(send).toHaveBeenCalledTimes(3));
    expect(send.mock.calls[2][0]).toMatchObject({
      content: "Now quiz me", contextSnippet: expect.stringContaining("new selection"), smartSkillMode: true,
    });
    expect(screen.queryByTestId("tutor-queued-item")).toBeNull();
    expect(input).toHaveValue("Still writing");
  });

  it("keeps a rejected follow-up only in the queue and sends it once after explicit resume", async () => {
    const { input, send } = await openHistory();
    enter(input, "First");
    await screen.findByTestId("tutor-stop-btn");
    enter(input, "My follow-up");
    send.mockRejectedValueOnce({ code: "tutor_session_busy", message: "Busy" });
    emitTauriEvent("llm:done", success);
    const resume = await screen.findByTestId("tutor-queue-resume");
    expect(send).toHaveBeenCalledTimes(2);
    expect(screen.getAllByText("My follow-up")).toHaveLength(1);
    expect(screen.queryByRole("button", { name: /重试|Retry/ })).toBeNull();
    expect(screen.getByRole("alert")).toBeVisible();
    fireEvent.click(resume);
    await waitFor(() => expect(send).toHaveBeenCalledTimes(3));
    expect(send.mock.calls[2][0]).toEqual(send.mock.calls[1][0]);
    await waitFor(() => expect(screen.queryByTestId("tutor-queued-item")).toBeNull());
  });

  it("holds later questions when the drawer closes or an empty answer arrives", async () => {
    const { input, send } = await openHistory();
    enter(input, "First");
    await screen.findByTestId("tutor-stop-btn");
    enter(input, "Second");
    enter(input, "Third");
    act(() => useTutorDrawerStore.getState().closeTutor());
    emitTauriEvent("llm:done", success);
    act(() => useTutorDrawerStore.getState().toggleTutor());
    const resume = await screen.findByTestId("tutor-queue-resume");
    expect(send).toHaveBeenCalledTimes(1);
    fireEvent.click(resume);
    await waitFor(() => expect(screen.getAllByTestId("tutor-queued-item")).toHaveLength(1));
    emitTauriEvent("llm:done", { ...success, content: " " });
    await screen.findByTestId("tutor-queue-resume");
    expect(send).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId("tutor-queued-item")).toHaveTextContent("Third");
  });

  it("advances once when the queued reply beats its IPC acknowledgement", async () => {
    const { input, send } = await openHistory();
    enter(input, "First");
    await screen.findByTestId("tutor-stop-btn");
    enter(input, "Second");
    enter(input, "Third");
    send.mockImplementationOnce(async () => {
      emitTauriEvent("llm:done", { ...success, streamId: "s2", messageId: "other" });
      emitTauriEvent("llm:done", { ...success, streamId: "s2", messageId: "a2" });
      return { streamId: "s2", userMessageId: "q2", assistantMessageId: "a2" };
    });
    emitTauriEvent("llm:done", success);
    await waitFor(() => expect(send).toHaveBeenCalledTimes(3));
    expect(send.mock.calls.map(([input]) => input.content)).toEqual(["First", "Second", "Third"]);
    expect(screen.queryByTestId("tutor-queued-item")).toBeNull();
  });

  it("gives the slash menu priority over Escape, then stops and holds unsent questions", async () => {
    const { input, send } = await openHistory();
    const cancel = vi.spyOn(api, "tutorCancel").mockResolvedValue();
    enter(input, "First");
    await screen.findByTestId("tutor-stop-btn");
    enter(input, "Later");
    fireEvent.change(input, { target: { value: "/model" } });
    fireEvent.keyDown(input, { key: "Escape" });
    expect(cancel).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() => expect(cancel).toHaveBeenCalledWith("stream"));
    emitTauriEvent("llm:done", { ...success, cancelled: true });
    expect(useTutorDrawerStore.getState().isOpen).toBe(true);
    expect(send).toHaveBeenCalledTimes(1);
    expect(input).toHaveValue("/model");
    fireEvent.click(screen.getByTestId("tutor-queue-remove"));
    expect(screen.queryByTestId("tutor-queued-item")).toBeNull();
  });

  it("pauses on an error and lets the learner edit and explicitly resume a queued question", async () => {
    const { input, send } = await openHistory();
    enter(input, "First");
    await screen.findByTestId("tutor-stop-btn");
    enter(input, "Unsent");
    fireEvent.change(input, { target: { value: "Separate draft" } });
    emitTauriEvent("llm:error", { ...success, code: "network_error", message: "Network lost" });
    expect(send).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("tutor-queue-edit"));
    const editor = screen.getByTestId("tutor-queue-editor");
    enter(editor, "Revised");
    expect(input).toHaveValue("Separate draft");
    expect(send).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("tutor-queue-resume"));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
    expect(send.mock.calls[1][0].content).toBe("Revised");
    expect(input).toHaveValue("Separate draft");
  });

  it("recalls an uncommitted send failure locally, leaving the draft editable", async () => {
    const { input, send, recall } = await openHistory();
    send.mockRejectedValueOnce({ code: "invalid_input", message: "Bad model" });
    fireEvent.change(input, { target: { value: "Question before validation" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await screen.findByRole("button", { name: /重试|Retry/ });
    fireEvent.click(screen.getByRole("button", { name: /撤回|Recall/ }));
    expect(recall).not.toHaveBeenCalled();
    expect(screen.queryByTestId("tutor-turn-user")).toBeNull();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(input).toHaveValue("Question before validation");
    fireEvent.change(input, { target: { value: "Corrected question" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
    expect(send.mock.calls[1][0]).not.toHaveProperty("replaceFromMessageId");
  });

  it("keeps a repeatedly rejected edit recoverable and unlocks the composer", async () => {
    const { input, send } = await openHistory();
    send.mockRejectedValue({ code: "invalid_input", message: "Invalid configuration" });
    fireEvent.change(input, { target: { value: "First attempt" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await screen.findByRole("button", { name: /重试|Retry/ });
    fireEvent.click(screen.getByRole("button", { name: /编辑问题|Edit question/ }));
    const editor = screen.getByRole("textbox", { name: /编辑问题|Edit question/ });
    fireEvent.change(editor, { target: { value: "Corrected attempt" } });
    fireEvent.keyDown(editor, { key: "Enter" });
    await screen.findByText("Corrected attempt");
    const retry = await screen.findByRole("button", { name: /重试|Retry/ });
    await waitFor(() => expect(retry).toBeEnabled());
    expect(screen.getByTestId("tutor-send-btn")).toBeEnabled();
  });

  it("copies message source text and acknowledges success", async () => {
    await openHistory([{}]);
    const clipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      fireEvent.click(await screen.findByRole("button", { name: /复制|Copy/ }));
      await screen.findByRole("button", { name: /已复制|Copied/ });
      expect(writeText).toHaveBeenCalledWith("Question 0");
    } finally {
      if (clipboard) Object.defineProperty(navigator, "clipboard", clipboard);
      else Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it("retries a failed persisted question with the real question ID, ignoring a removed placeholder", async () => {
    const { input, send } = await openHistory();
    fireEvent.change(input, { target: { value: "Try again" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(input).toHaveValue(""));
    emitTauriEvent("llm:error", {
      streamId: "stream", sessionId: "history", messageId: "new-reply",
      code: "network_error", message: "Offline",
    });
    fireEvent.change(input, { target: { value: "Other unsent draft" } });
    fireEvent.click(await screen.findByRole("button", { name: /重试|Retry/ }));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(2));
    expect(send.mock.calls[1][0]).toMatchObject({
      content: "Try again", replaceFromMessageId: "new-question", expectedLastMessageId: "new-question",
      contextSnippet: send.mock.calls[0][0].contextSnippet,
    });
    expect(input).toHaveValue("Other unsent draft");
  });

  it("recalls a reloaded stopped question and sends with its original page and snippet", async () => {
    const { input, send, recall } = await openHistory([
      { finishReason: "stopped", contextSnippet: "original selection", targetPage: 4 },
    ]);
    await screen.findByText(/已停止生成|Generation stopped/);
    fireEvent.change(input, { target: { value: "unsaved" } });
    fireEvent.click(screen.getByRole("button", { name: /撤回|Recall/ }));
    expect(recall).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(input).toHaveValue("Question 0"));
    expect(recall).toHaveBeenCalledWith("history", "m0", "m0");
    expect(screen.queryByTestId("tutor-turn-user")).toBeNull();
    fireEvent.change(input, { target: { value: "More detail please" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(send).toHaveBeenCalledWith(expect.objectContaining({
      content: "More detail please", targetPage: 4, contextSnippet: "original selection",
    })));
    expect(send.mock.calls[0][0].readerPage).toBeUndefined();
  });

  it.each([
    ["第 40 页 · CMOS\nselected text", 40],
    ["p. 16", 16],
    ["original selection\np. 14", undefined],
    [null, undefined],
  ] as const)("preserves the original reader page on retry for %s", async (contextSnippet, page) => {
    const { send } = await openHistory([{ contextSnippet, finishReason: "failed" }]);
    fireEvent.click(await screen.findByRole("button", { name: /重试|Retry/ }));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
    expect(send.mock.calls[0][0].readerPage).toBe(page);
    expect(send.mock.calls[0][0].targetPage).toBeUndefined();
  });

  it("leaves page summary mode when changing a previous summary to a study command", async () => {
    const { send } = await openHistory([{ targetPage: 6, contextSnippet: "Page 6", finishReason: "failed" }]);
    fireEvent.click(await screen.findByRole("button", { name: /编辑问题|Edit question/ }));
    enter(screen.getByRole("textbox", { name: /编辑问题|Edit question/ }), "/quiz SVD");
    await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
    expect(send.mock.calls[0][0]).toMatchObject({
      replaceFromMessageId: "m0", expectedLastMessageId: "m0", content: "/quiz SVD", contextSnippet: "Page 6",
    });
    expect(send.mock.calls[0][0].targetPage).toBeUndefined();
  });

  it("confirms edits to prior history, keeps failed edits and does not merge a new selection", async () => {
    const { send, recall } = await openHistory([
      {}, { role: "assistant", content: "First reply" }, { finishReason: "failed" },
    ]);
    fireEvent.click((await screen.findAllByRole("button", { name: /撤回|Recall/ }))[0]);
    fireEvent.click(screen.getByTestId("confirm-modal-cancel"));
    expect(recall).not.toHaveBeenCalled();
    fireEvent.click(screen.getAllByRole("button", { name: /编辑问题|Edit question/ })[0]);
    const editor = screen.getByRole("textbox", { name: /编辑问题|Edit question/ });
    fireEvent.change(editor, { target: { value: "Edited first question" } });
    fireEvent.keyDown(editor, { key: "Enter" });
    expect(send).not.toHaveBeenCalled();
    send.mockRejectedValueOnce({ code: "tutor_history_changed", message: "Changed" });
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    expect(await screen.findByRole("alert")).toHaveTextContent(/会话内容有更新|conversation has changed/);
    expect(send).toHaveBeenCalledWith(expect.objectContaining({
      content: "Edited first question", replaceFromMessageId: "m0", expectedLastMessageId: "m2",
      contextSnippet: null,
    }));
    expect(editor).toHaveValue("Edited first question");
    expect(screen.getByText("First reply")).toBeInTheDocument();
  });

  it("tags selectable answers and regenerates without appending a duplicate user question", async () => {
    const { send, messages } = await openHistory([
      { targetPage: 3 }, { role: "assistant", content: "My reply", citations: [SAMPLE_CHUNK] },
    ]);
    const answer = (await screen.findByText("My reply")).closest("[data-quick-note-answer]");
    expect(answer).toHaveAttribute("data-quick-note-answer", "m1");
    expect(answer).toHaveAttribute("data-conversation-id", "history");
    expect(answer).toHaveAttribute("data-citations", JSON.stringify([SAMPLE_CHUNK]));
    fireEvent.click(screen.getByRole("button", { name: /重新生成|Regenerate/ }));
    expect(send).not.toHaveBeenCalled();
    messages.length = 0;
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(send).toHaveBeenCalledWith(expect.objectContaining({
      content: "Question 0", replaceFromMessageId: "m0", expectedLastMessageId: "m1", targetPage: 3,
    })));
    await waitFor(() => expect(screen.queryByText("My reply")).toBeNull());
    expect(screen.getAllByTestId("tutor-turn-user")).toHaveLength(1);
  });

  it("never fills a newer session with the result of a late recall", async () => {
    const { session, input, recall, send } = await openHistory([
      { finishReason: "failed", targetPage: 16, contextSnippet: "Original excerpt" },
    ]);
    let finish!: () => void;
    recall.mockImplementation(() => new Promise(resolve => {
      finish = () => resolve({ session, messages: [] });
    }));
    fireEvent.click(await screen.findByRole("button", { name: /撤回|Recall/ }));
    fireEvent.change(screen.getByTestId("tutor-session-select"), { target: { value: "other" } });
    fireEvent.change(input, { target: { value: "Only in other session" } });
    await act(async () => finish());
    expect(input).toHaveValue("Only in other session");
    expect(screen.queryByText("Question 0")).toBeNull();
    expect(screen.getByTestId("tutor-send-btn")).toBeEnabled();
    fireEvent.change(screen.getByTestId("tutor-session-select"), { target: { value: "history" } });
    expect(input).toHaveValue("Question 0");
    fireEvent.change(input, { target: { value: "Edited question" } });
    act(() => useTutorDrawerStore.getState().closeTutor());
    act(() => useTutorDrawerStore.getState().toggleTutor());
    expect(screen.getByRole("textbox")).toHaveValue("Edited question");
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(send).toHaveBeenCalledWith(expect.objectContaining({
      sessionId: "history", targetPage: 16, contextSnippet: "Original excerpt", content: "Edited question",
    })));
  });

  it("renames the selected conversation using trimmed, nonempty text", async () => {
    const { session } = await openHistory();
    const rename = vi.spyOn(api, "tutorSessionRename").mockImplementation(async (_, title) => {
      session.title = title;
      return { ...session };
    });
    fireEvent.click(screen.getByRole("button", { name: /重命名会话|Rename conversation/ }));
    const field = screen.getByRole("textbox", { name: /重命名会话|Rename conversation/ });
    fireEvent.change(field, { target: { value: "  " } });
    const save = screen.getByRole("button", { name: /^(保存|Save)$/ });
    expect(save).toBeDisabled();
    fireEvent.change(field, { target: { value: "  New title " } });
    fireEvent.click(save);
    await waitFor(() => expect(rename).toHaveBeenCalledWith("history", "New title"));
    expect(await screen.findByRole("option", { name: "New title" })).toBeInTheDocument();
  });

  it("clears a deleted conversation in the other pane without resetting a newer selection", async () => {
    const client = createTestQueryClient();
    const clearDrawer = vi.fn();
    const clearPlayground = vi.fn();
    let completeDelete!: () => void;
    const pending = new Promise<void>((resolve) => {
      completeDelete = resolve;
    });
    vi.spyOn(api, "tutorSessionDelete").mockReturnValue(pending);
    const { result, rerender } = renderHook(
      (activeSessionId: string) => {
        const drawer = useDeleteTutorSessionMutation({ activeSessionId, onDeletedActive: clearDrawer });
        useDeleteTutorSessionMutation({ activeSessionId: "old", onDeletedActive: clearPlayground });
        return drawer;
      },
      {
        initialProps: "old",
        wrapper: ({ children }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>,
      },
    );
    act(() => result.current.mutate("old"));
    await waitFor(() => expect(api.tutorSessionDelete).toHaveBeenCalledWith("old"));
    rerender("new");
    completeDelete();
    await waitFor(() => expect(clearPlayground).toHaveBeenCalledWith("old"));
    expect(clearDrawer).not.toHaveBeenCalled();
  });

  it("keeps the visible and accessible width in sync without overwriting the saved width", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    useTutorDrawerStore.getState().setPanelWidth(640);
    useTutorDrawerStore.getState().openTutor({ scopeType: "global" });
    const { rerender } = renderWithProviders(<TutorDrawer maxWidth={356} />);
    const handle = await screen.findByTestId("tutor-drawer-resize-handle");
    expect(handle).toHaveAttribute("aria-valuenow", "356");
    expect(handle).toHaveAttribute("aria-valuemax", "356");
    expect(screen.getByTestId("tutor-drawer").style.width).toBe("356px");
    expect(useTutorDrawerStore.getState().panelWidth).toBe(640);
    rerender(<TutorDrawer maxWidth={640} />);
    expect(screen.getByTestId("tutor-drawer").style.width).toBe("640px");
    rerender(<TutorDrawer maxWidth={356} />);
    fireEvent.pointerDown(handle, { clientX: 604 });
    fireEvent.pointerMove(window, { clientX: 620 });
    expect(useTutorDrawerStore.getState().panelWidth).toBe(340);
    act(() => useTutorDrawerStore.getState().closeTutor());
    expect(document.body.style.cursor).not.toBe("col-resize");
    fireEvent.pointerMove(window, { clientX: 650 });
    expect(useTutorDrawerStore.getState().panelWidth).toBe(340);
  });

  it("previews selected equations as math, excludes links and media and submits the unchanged excerpt", async () => {
    const { input, send } = await openHistory([{}]);
    const selectionText = "Find $x^2$.\n\n![photo](./private.png) [test](https://example.org)";
    act(() => {
      const store = useTutorDrawerStore.getState();
      store.setContext({ ...store.context, page: null, selectionText });
    });
    const quote = screen.getByTestId("tutor-context-snippet");
    expect(quote.querySelector(".katex")).not.toBeNull();
    expect(quote.querySelector("a, img")).toBeNull();
    const toggle = within(quote).getByRole("button", { name: /已引用选中片段|Selected text/ });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    enter(input, "/hint next");
    await waitFor(() => expect(send).toHaveBeenCalledWith(expect.objectContaining({ contextSnippet: selectionText })));
  });

  it("defers a suggested question until the session list resolves and protects a prior draft and excerpt", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const scope = { scopeType: "material", scopeId: "m1", materialId: "m1", artifactId: "a" } as const;
    const saved = { ...scope, id: "prior", title: "First" } as TutorSession;
    let finish!: (sessions: TutorSession[]) => void;
    vi.spyOn(api, "tutorSessionList").mockImplementation(() => new Promise(done => { finish = done; }));
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session: saved, messages: [] });
    const send = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "stream", userMessageId: "q", assistantMessageId: "a",
    });
    const suggest = (selectionText: string, draftPrompt: string) => {
      useTutorDrawerStore.getState().openTutor({ ...scope, selectionText }, { draftPrompt });
    };
    suggest("First question", "/hint First hint");
    renderWithProviders(<TutorDrawer />);
    await screen.findByText("deepseek-chat");
    await act(async () => finish([saved]));
    const field = screen.getByRole("textbox");
    await waitFor(() => expect(field).toHaveValue("/hint First hint"));
    fireEvent.change(field, { target: { value: "Existing draft" } });
    act(() => suggest("Second question", "/check New response"));
    fireEvent.click(await screen.findByRole("button", { name: "保留草稿" }));
    expect(field).toHaveValue("Existing draft");
    expect(screen.getByTestId("tutor-context-snippet")).toHaveTextContent("First question");
    act(() => suggest("Second question", "/check New response"));
    fireEvent.click(await screen.findByRole("button", { name: "替换草稿" }));
    expect(field).toHaveValue("/check New response");
    expect(screen.getByText("找出第一处错误，给出验证方法")).toBeInTheDocument();
    expect(send).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(send).toHaveBeenCalledWith(expect.objectContaining({
      content: "/check New response", sessionId: "prior", contextSnippet: "Second question",
    })));
  });

  it("restores a new unsent question after switching learning scopes and closing the drawer", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    const { openTutor, closeTutor } = useTutorDrawerStore.getState();
    const course = { scopeType: "course", scopeId: "a" } as const;
    openTutor(course);
    renderWithProviders(<TutorDrawer />);
    await screen.findByText("deepseek-chat");
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "work in progress" } });
    act(() => closeTutor());
    act(() => openTutor({ scopeType: "course", scopeId: "b" }));
    expect(screen.getByRole("textbox")).toHaveValue("");
    act(() => openTutor(course));
    expect(screen.getByRole("textbox")).toHaveValue("work in progress");
  });

  it("locks the first send, keeps newer edits and ignores stale session creation after a scope change", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    const send = vi.spyOn(api, "tutorSend");
    let resolve!: (value: TutorSession) => void;
    const create = vi.spyOn(api, "tutorSessionCreate")
      .mockImplementationOnce(() => new Promise<TutorSession>((done) => { resolve = done; }))
      .mockRejectedValueOnce(new Error("Could not create a session"));
    useTutorDrawerStore.getState().openTutor({ scopeType: "course", scopeId: "a" });
    renderWithProviders(<TutorDrawer />);
    await screen.findByText("deepseek-chat");
    const input = screen.getByRole("textbox");
    fireEvent.change(input, { target: { value: "first" } });
    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.change(input, { target: { value: "second" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(create).toHaveBeenCalledTimes(1);
    expect(input).toHaveValue("second");
    act(() => useTutorDrawerStore.getState().openTutor({ scopeType: "course", scopeId: "b" }));
    await act(async () => resolve({ id: "old" } as TutorSession));
    expect(send).not.toHaveBeenCalled();
    expect(useTutorDrawerStore.getState().selectedSessionId).toBeNull();
    const next = screen.getByRole("textbox");
    expect(next).toHaveValue("");
    fireEvent.change(next, { target: { value: "retry me" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(screen.getByTestId("tutor-send-btn")).toBeEnabled());
    expect(next).toHaveValue("retry me");
  });

  it("does not move pending suggestions or a previous selection to a different scope or page", () => {
    const store = useTutorDrawerStore.getState();
    const first = { scopeType: "material", scopeId: "m", materialId: "m", page: 1 } as const;
    store.openTutor({ ...first, selectionText: "prior selection" });
    store.openTutor({ ...first, selectionText: "selected problem" }, { draftPrompt: "/check solution" });
    store.closeTutor();
    const other = { ...first, scopeId: "other", materialId: "other" };
    store.setReaderContext(other);
    store.toggleTutor();
    expect(useTutorDrawerStore.getState()).toMatchObject({
      context: other, draftPrompt: "", beforePrompt: undefined,
    });
    store.openTutor({ ...other, selectionText: "example" }, { draftPrompt: "/hint example" });
    store.setReaderContext({ ...other, page: 3 });
    expect(useTutorDrawerStore.getState()).toMatchObject({
      context: { ...other, page: 3, selectionText: null }, draftPrompt: "", beforePrompt: undefined,
    });
  });

  it("keeps an explicit excerpt until the reader moves, even across a re-open or an outline refresh", () => {
    const store = useTutorDrawerStore.getState();
    const page = { scopeType: "material", scopeId: "m1", materialId: "m1", page: 2 } as const;
    store.setReaderContext(page);
    store.openTutor({ ...page, selectionText: "Selected text" });
    store.closeTutor();
    store.toggleTutor();
    expect(useTutorDrawerStore.getState().context.selectionText).toBe("Selected text");
    store.openTutor({ ...page, page: 4, selectionText: "Annotation from page 4" });
    store.setReaderContext({ ...page, sectionTitle: "Updated outline" });
    expect(useTutorDrawerStore.getState().context).toMatchObject({
      page: 4, selectionText: "Annotation from page 4",
    });
    store.setReaderContext({ ...page, page: 3 });
    expect(useTutorDrawerStore.getState().context).toMatchObject({ page: 3, selectionText: null });
  });

  it("sends the page captured at submit even if the reader moves during session creation", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    const scope = { scopeType: "material", scopeId: "m_la", materialId: "m_la" } as const;
    const session = { ...scope, id: "first", title: "Linear Algebra" } as TutorSession;
    let resolve!: (session: TutorSession) => void;
    vi.spyOn(api, "tutorSessionCreate").mockImplementation(() => new Promise(done => { resolve = done; }));
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    const send = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "stream", userMessageId: "user", assistantMessageId: "assistant",
    });
    const store = useTutorDrawerStore.getState();
    store.openTutor({ ...scope, page: 14, sectionTitle: "Vectors" });
    renderWithProviders(<TutorDrawer />);
    await screen.findByText("deepseek-chat");
    fireEvent.click(screen.getByRole("button", { name: /Summarize the key ideas on this page|总结这一页/ }));
    act(() => store.setReaderContext({ ...scope, page: 15, sectionTitle: "Matrices" }));
    await act(async () => resolve(session));
    expect(send).toHaveBeenCalledWith(expect.objectContaining({
      sessionId: "first", targetPage: 14, contextSnippet: expect.stringContaining("14 页 · Vectors"),
    }));
    expect(screen.getByText(/15 页/)).toBeInTheDocument();
  });

  it("keeps the selected session when a refresh puts a newer session first", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const session = { id: "first", title: "First", scopeType: "global" } as TutorSession;
    const newer = { ...session, id: "second", title: "Second" };
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    const qc = createTestQueryClient();
    useTutorDrawerStore.getState().openTutor({ scopeType: "global" });
    render(<QueryClientProvider client={qc}><MemoryRouter><TutorDrawer /></MemoryRouter></QueryClientProvider>);
    await screen.findByText("First");
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "for the first session" } });
    act(() => qc.setQueryData(["tutorSessions", "global", null], [newer, session]));
    await screen.findByText("Second");
    expect(screen.getByTestId("tutor-session-select")).toHaveValue("first");
    expect(screen.getByRole("textbox")).toHaveValue("for the first session");
  });

  it("can choose a model without a default, keeping the override local to the created chat", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue({ ...SETTINGS_WITH_MAIN, roles: {} });
    vi.spyOn(api, "providersList").mockResolvedValue([{
      id: "desktop", name: "Local", kind: "local", baseUrl: "http://localhost", hasKey: false,
      models: [{ id: "local-model", caps: { vision: false, json: false, tools: true, reasoning: false } }],
    }]);
    const session = { id: "drawer-choice", title: "New chat", scopeType: "global" } as TutorSession;
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    vi.spyOn(api, "tutorSessionCreate").mockResolvedValue(session);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    const send = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "stream-drawer", userMessageId: "user", assistantMessageId: "assistant",
    });
    useTutorDrawerStore.getState().openTutor({ scopeType: "global" });
    renderWithProviders(<TutorDrawer />);
    const field = await screen.findByRole("textbox");
    fireEvent.change(field, { target: { value: "/model" } });
    fireEvent.keyDown(field, { key: "Enter" });
    fireEvent.click(await screen.findByRole("option", { name: /local-model/ }));
    expect(screen.getByTestId("tutor-model-trigger")).toHaveTextContent("local-model");
    fireEvent.change(field, { target: { value: "Can you explain this?" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(send).toHaveBeenCalledWith(expect.objectContaining({
      providerId: "desktop", modelId: "local-model", sessionId: "drawer-choice",
    })));
    expect(screen.getByTestId("tutor-model-trigger")).toHaveTextContent("local-model");
    fireEvent.change(screen.getByTestId("tutor-session-select"), { target: { value: "" } });
    expect(screen.getByTestId("tutor-model-trigger")).not.toHaveTextContent("local-model");
    localStorage.removeItem("knowstar.tutorModel.drawer-choice");
  });

  it("limits retrieval to the reader page only for the explicit page summary action", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    const session = { id: "summary", scopeType: "material", scopeId: "m_la", materialId: "m_la" } as TutorSession;
    vi.spyOn(api, "tutorSessionCreate").mockResolvedValue(session);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    const send = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_summary",
      userMessageId: "user",
      assistantMessageId: "assistant",
    });
    useTutorDrawerStore.getState().openTutor({
      scopeType: "material",
      scopeId: "m_la",
      materialId: "m_la",
      page: 12,
      selectionText: "previous highlight",
    });
    renderWithProviders(<TutorDrawer />);
    await screen.findByText("deepseek-chat");
    fireEvent.click(await screen.findByRole("button", { name: /Summarize the key ideas on this page|总结这一页/ }));
    await waitFor(() => expect(send).toHaveBeenCalledTimes(1));
    expect(send.mock.calls[0][0]).toMatchObject({
      targetPage: 12,
      materialId: "m_la",
      contextSnippet: expect.stringContaining("12"),
    });
    expect(send.mock.calls[0][0].contextSnippet).not.toContain("previous highlight");
  });

  it("opens with material context, auto-creates session, streams normalized citations, and navigates to reader on citation click", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);

    const createdSession: TutorSession = {
      id: "sess_1",
      title: "Linear Algebra",
      scopeType: "material",
      scopeId: "m_la",
      materialId: "m_la",
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    const createSpy = vi.spyOn(api, "tutorSessionCreate").mockResolvedValue(createdSession);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({
      session: createdSession,
      messages: [],
    });
    const sendSpy = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_1",
      userMessageId: "u_1",
      assistantMessageId: "a_1",
    });
    vi.spyOn(api, "chunksResolve").mockResolvedValue([SAMPLE_CHUNK]);

    useTutorDrawerStore.getState().openTutor({
      scopeType: "material",
      scopeId: "m_la",
      materialId: "m_la",
      page: 12,
      sectionTitle: "Eigenvalues",
      selectionText: "Av = lambda v",
      label: "Linear Algebra",
    });

    renderWithProviders(
      <>
        <LocationProbe />
        <TutorDrawer />
      </>,
      {
        route: "/courses/c1",
        path: "/courses/:courseId",
        extraRoutes: [
          <Route key="reader" path="/reader/:materialId" element={<LocationProbe />} />,
        ],
      },
    );

    expect(await screen.findByTestId("tutor-drawer")).toBeInTheDocument();
    expect(screen.getByTestId("tutor-context-snippet")).toHaveTextContent("Av = lambda v");

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");
    fireEvent.change(input, { target: { value: "Why does Av = lambda v matter?" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() => expect(createSpy).toHaveBeenCalledTimes(1));
    expect(createSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        scopeType: "material",
        scopeId: "m_la",
        materialId: "m_la",
      }),
    );

    await waitFor(() => expect(sendSpy).toHaveBeenCalledTimes(1));
    expect(sendSpy.mock.calls[0][0]).not.toHaveProperty("targetPage");
    expect(sendSpy.mock.calls[0][0]).toHaveProperty("readerPage", 12);
    expect(sendSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        sessionId: "sess_1",
        content: "Why does Av = lambda v matter?",
        contextSnippet: expect.stringContaining("Av = lambda v"),
        materialId: "m_la",
      }),
    );

    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "st_1",
        sessionId: "sess_1",
        messageId: "a_1",
        delta: "Eigenvectors scale cleanly ",
        reasoningDelta: null,
      });
      emitTauriEvent("llm:delta", {
        streamId: "st_1",
        sessionId: "sess_1",
        messageId: "a_1",
        delta: "[cite:ck_la_04|p.12].",
        reasoningDelta: null,
      });
    });

    await waitFor(() =>
      expect(screen.getByText(/Eigenvectors scale cleanly/)).toBeInTheDocument(),
    );

    act(() => {
      emitTauriEvent("llm:done", {
        streamId: "st_1",
        sessionId: "sess_1",
        messageId: "a_1",
        content: "Eigenvectors scale cleanly [[cite:ck_la_04|p.12]].",
        citations: [SAMPLE_CHUNK],
        usage: { promptTokens: 80, completionTokens: 20 },
        cancelled: false,
      });
    });

    const citeList = await screen.findByTestId("tutor-citation-list");
    expect(citeList).toHaveTextContent("Linear Algebra");

    const triggers = screen.getAllByTestId("citation-link-trigger");
    fireEvent.click(triggers[0]);

    await waitFor(() =>
      expect(screen.getByTestId("location-probe")).toHaveTextContent(
        "/reader/m_la?page=12&chunkId=ck_la_04",
      ),
    );
    expect(useTutorDrawerStore.getState().isOpen).toBe(false);
  });

  it("cancels active stream on Stop, ignores late deltas, and closes on Escape", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const session: TutorSession = {
      id: "sess_cancel",
      title: "Cancel Test",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_cancel",
      userMessageId: "u_c",
      assistantMessageId: "a_c",
    });
    const cancelSpy = vi.spyOn(api, "tutorCancel").mockResolvedValue();

    useTutorDrawerStore.getState().openTutor({ scopeType: "global" }, { sessionId: "sess_cancel" });

    renderWithProviders(<TutorDrawer />, {
      route: "/",
      path: "/",
    });

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");
    fireEvent.change(input, { target: { value: "Stream then stop" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    const stopBtn = await screen.findByTestId("tutor-stop-btn");
    fireEvent.click(stopBtn);

    await waitFor(() => expect(cancelSpy).toHaveBeenCalledWith("st_cancel"));

    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "st_cancel",
        sessionId: "sess_cancel",
        messageId: "a_c",
        delta: "Zombie delta",
        reasoningDelta: null,
      });
    });
    await new Promise((r) => setTimeout(r, 70));
    expect(screen.queryByText(/Zombie delta/)).toBeNull();

    fireEvent.keyDown(window, { key: "Escape" });
    expect(useTutorDrawerStore.getState().isOpen).toBe(false);
  });

  it("normalizes nested 4-space lists and currency $ while preserving multi-line $$ math and indented code blocks", () => {
    expect(
      normalizeTutorCitations("- Item 1\n    - Nested [cite:c1|p.1] and [[cite:c2|p.2]]"),
    ).toBe("- Item 1\n    - Nested [[cite:c1|p.1]] and [[cite:c2|p.2]]");

    expect(
      normalizeTutorCitations("- Item 1\n\n    code [cite:c_code]\n\nAfter [cite:c3]."),
    ).toBe("- Item 1\n\n    code [cite:c_code]\n\nAfter [[cite:c3]].");

    expect(
      normalizeTutorCitations("$$\nx + [cite:c1]\n+ [[cite:c2|p.2]]\n$$\nAfter [cite:c3]."),
    ).toBe("$$\nx + [cite:c1]\n+ [[cite:c2|p.2]]\n$$\nAfter [[cite:c3]].");

    expect(normalizeTutorCitations("It costs $50 and see [cite:c1|p.1].")).toBe(
      "It costs $50 and see [[cite:c1|p.1]].",
    );
    expect(normalizeTutorCitations("[[cite:c1|p.1]")).toBe("[[cite:c1|p.1]");
  });

  it("buffers and replays fast llm:delta/done/error emitted before tutorSend resolves", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const session: TutorSession = {
      id: "sess_fast",
      title: "Fast Race",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    vi.spyOn(api, "chunksResolve").mockResolvedValue([SAMPLE_CHUNK]);

    vi.spyOn(api, "tutorSend")
      .mockImplementationOnce(async () => {
        emitTauriEvent("llm:delta", {
          streamId: "st_fast_1",
          sessionId: "sess_fast",
          messageId: "a_fast_1",
          delta: "Instant reply [[cite:ck_la_04|p.12]].",
          reasoningDelta: null,
        });
        emitTauriEvent("llm:done", {
          streamId: "st_fast_1",
          sessionId: "sess_fast",
          messageId: "a_fast_1",
          content: "Instant reply [[cite:ck_la_04|p.12]].",
          citations: [SAMPLE_CHUNK],
          usage: { promptTokens: 12, completionTokens: 8 },
          cancelled: false,
        });
        return {
          streamId: "st_fast_1",
          userMessageId: "u_fast_1",
          assistantMessageId: "a_fast_1",
        };
      })
      .mockImplementationOnce(async () => {
        emitTauriEvent("llm:error", {
          streamId: "st_fast_2",
          sessionId: "sess_fast",
          messageId: "a_fast_2",
          code: "network_error",
          message: "Immediate connection refused",
        });
        return {
          streamId: "st_fast_2",
          userMessageId: "u_fast_2",
          assistantMessageId: "a_fast_2",
        };
      });

    useTutorDrawerStore.getState().openTutor({ scopeType: "global" }, { sessionId: "sess_fast" });
    renderWithProviders(<TutorDrawer />, { route: "/", path: "/" });

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");
    fireEvent.change(input, { target: { value: "Fast question" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() => expect(screen.getByText(/Instant reply/)).toBeInTheDocument());
    expect(screen.getByTestId("tutor-citation-list")).toHaveTextContent("Linear Algebra");
    expect(screen.queryByTestId("tutor-stop-btn")).not.toBeInTheDocument();
    expect(screen.getByTestId("tutor-send-btn")).toBeInTheDocument();

    // Fast error before tutorSend resolves also exits streaming cleanly
    fireEvent.change(input, { target: { value: "Fast error question" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() =>
      expect(screen.getByText(/Immediate connection refused/)).toBeInTheDocument(),
    );
    expect(screen.queryByTestId("tutor-stop-btn")).not.toBeInTheDocument();
    expect(screen.getByTestId("tutor-send-btn")).toBeInTheDocument();
  });

  it("preserves cancelled llm:done citations and avoids stray placeholder on pre-delta cancel", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const session: TutorSession = {
      id: "sess_cancel_cite",
      title: "Cancel Cite Test",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({
      session,
      messages: [
        {
          id: "u_pre",
          sessionId: "sess_cancel_cite",
          role: "user",
          content: "Pre-delta cancel turn",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 0,
          tokenOut: 0,
          createdAt: "2026-12-03T10:00:00.000Z",
        },
        {
          id: "a_pre",
          sessionId: "sess_cancel_cite",
          role: "assistant",
          content: "",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 0,
          tokenOut: 0,
          createdAt: "2026-12-03T10:00:01.000Z",
        },
      ],
    });
    vi.spyOn(api, "tutorSend")
      .mockResolvedValueOnce({
        streamId: "st_cc_1",
        userMessageId: "u_cc_1",
        assistantMessageId: "a_cc_1",
      })
      .mockResolvedValueOnce({
        streamId: "st_cc_2",
        userMessageId: "u_pre",
        assistantMessageId: "a_pre",
      });
    vi.spyOn(api, "tutorCancel").mockResolvedValue();
    vi.spyOn(api, "chunksResolve").mockResolvedValue([SAMPLE_CHUNK]);

    useTutorDrawerStore
      .getState()
      .openTutor({ scopeType: "global" }, { sessionId: "sess_cancel_cite" });
    renderWithProviders(<TutorDrawer />, { route: "/", path: "/" });

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");
    fireEvent.change(input, { target: { value: "Partial then cancel" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() => expect(screen.getByTestId("tutor-stop-btn")).toBeInTheDocument());
    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "st_cc_1",
        sessionId: "sess_cancel_cite",
        messageId: "a_cc_1",
        delta: "Partial [cite:ck_la_04|p.12]",
        reasoningDelta: null,
      });
    });
    await waitFor(() =>
      expect(screen.getAllByText(/Partial/).length).toBeGreaterThanOrEqual(2),
    );

    fireEvent.click(screen.getByTestId("tutor-stop-btn"));
    await waitFor(() => expect(screen.getByTestId("tutor-send-btn")).toBeInTheDocument());

    // Late delta must still be ignored, while terminal cancelled llm:done delivers citations
    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "st_cc_1",
        sessionId: "sess_cancel_cite",
        messageId: "a_cc_1",
        delta: " should_not_appear",
        reasoningDelta: null,
      });
      emitTauriEvent("llm:done", {
        streamId: "st_cc_1",
        sessionId: "sess_cancel_cite",
        messageId: "a_cc_1",
        content: "Partial [[cite:ck_la_04|p.12]]",
        citations: [SAMPLE_CHUNK],
        usage: { promptTokens: 20, completionTokens: 5 },
        cancelled: true,
      });
    });

    await waitFor(() =>
      expect(screen.getByTestId("tutor-citation-list")).toHaveTextContent("Linear Algebra"),
    );
    expect(screen.queryByText(/should_not_appear/)).toBeNull();

    // Pre-delta cancel even with empty placeholder in session messages must not leave "…" bubble
    fireEvent.change(input, { target: { value: "Pre-delta cancel turn" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    const stopBtn2 = await screen.findByTestId("tutor-stop-btn");
    fireEvent.click(stopBtn2);
    await waitFor(() => expect(screen.getByTestId("tutor-send-btn")).toBeInTheDocument());
    expect(screen.queryByText("…")).toBeNull();
  });

  it("isolates active stream on scope switch and filters entity-bound sibling sessions from broad course scope", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const mistakeSession: TutorSession = {
      id: "sess_mistake",
      title: "Mistake Diagnosis",
      scopeType: "course",
      scopeId: "cA",
      materialId: null,
      kpId: "kp1",
      mistakeId: "ms1",
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:05:00.000Z",
      updatedAt: "2026-12-03T10:05:00.000Z",
    };
    const courseASession: TutorSession = {
      id: "sess_cA",
      title: "Course A General",
      scopeType: "course",
      scopeId: "cA",
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };

    vi.spyOn(api, "tutorSessionList").mockImplementation(async (params) => {
      if (params?.scopeId === "cA") return [mistakeSession, courseASession];
      return [];
    });
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({
      session: courseASession,
      messages: [],
    });
    vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_course_A",
      userMessageId: "u_cA",
      assistantMessageId: "a_cA",
    });
    const cancelSpy = vi.spyOn(api, "tutorCancel").mockResolvedValue();

    useTutorDrawerStore.getState().openTutor({
      scopeType: "course",
      scopeId: "cA",
      label: "Course A",
    });
    renderWithProviders(<TutorDrawer />, { route: "/", path: "/" });

    // Broad Course A scope must select courseASession, NOT mistakeSession
    const select = (await screen.findByTestId("tutor-session-select")) as HTMLSelectElement;
    await waitFor(() => expect(select.value).toBe("sess_cA"));
    expect(screen.queryByRole("option", { name: "Mistake Diagnosis" })).toBeNull();

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");
    fireEvent.change(input, { target: { value: "Course A question" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(screen.getByTestId("tutor-stop-btn")).toBeInTheDocument());

    // Close and open on Course B while streaming
    act(() => {
      useTutorDrawerStore.getState().closeTutor();
      useTutorDrawerStore.getState().openTutor({
        scopeType: "course",
        scopeId: "cB",
        label: "Course B",
      });
    });

    await waitFor(() => expect(cancelSpy).toHaveBeenCalledWith("st_course_A"));
    expect(screen.queryByTestId("tutor-stop-btn")).not.toBeInTheDocument();
    expect(screen.getByTestId("tutor-send-btn")).toBeInTheDocument();
  });

  it("matches Rust citation parity for malformed prefix, loose nested list, and multiline $$ with trailing prose", () => {
    const malformed = "See [[cite:c1|p.1] and [cite:c2|p.2] and [[cite:c3|p.3]]";
    const malformedNorm = normalizeTutorCitations(malformed);
    expect(malformedNorm).toBe("See [[cite:c1|p.1] and [[cite:c2|p.2]] and [[cite:c3|p.3]]");
    expect(extractDocCitationIds(malformedNorm)).toEqual(["c2", "c3"]);

    const looseNested =
      "- Item 1\n\n    - Loose nested [cite:c1|p.1] and [[cite:c2|p.2]]\n\nOutside paragraph.\n\n    - Code [cite:c3]";
    const looseNorm = normalizeTutorCitations(looseNested);
    expect(looseNorm).toBe(
      "- Item 1\n\n    - Loose nested [[cite:c1|p.1]] and [[cite:c2|p.2]]\n\nOutside paragraph.\n\n    - Code [cite:c3]",
    );
    expect(extractDocCitationIds(looseNorm)).toEqual(["c1", "c2"]);

    const trailingMath = "$$\nx + [cite:c1]\n$$ See [cite:c2|p.2].";
    const trailingNorm = normalizeTutorCitations(trailingMath);
    expect(trailingNorm).toBe(trailingMath);
    expect(extractDocCitationIds(trailingNorm)).toEqual([]);
  });

  it("preserves first user message without duplicates when cancelled while tutorSend is in-flight and a second message is sent", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const session: TutorSession = {
      id: "sess_inflight",
      title: "Inflight Cancel",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    const dbMessages: TutorMessage[] = [];
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockImplementation(async () => ({
      session,
      messages: [...dbMessages],
    }));

    let resolveFirstSend!: (ack: TutorSendResult) => void;
    const firstSendPromise = new Promise<TutorSendResult>((resolve) => {
      resolveFirstSend = resolve;
    });

    vi.spyOn(api, "tutorSend")
      .mockImplementationOnce(() => firstSendPromise)
      .mockImplementationOnce(async (input) => {
        dbMessages.push({
          id: "u_2",
          sessionId: session.id,
          role: "user",
          content: input.content,
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 0,
          tokenOut: 0,
          createdAt: "2026-12-03T10:00:02.000Z",
        });
        return {
          streamId: "st_2",
          userMessageId: "u_2",
          assistantMessageId: "a_2",
        };
      });
    const cancelSpy = vi.spyOn(api, "tutorCancel").mockResolvedValue();

    useTutorDrawerStore.getState().openTutor({ scopeType: "global" }, { sessionId: "sess_inflight" });
    renderWithProviders(<TutorDrawer />, { route: "/", path: "/" });

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");

    fireEvent.change(input, { target: { value: "First inflight question" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    const stopBtn = await screen.findByTestId("tutor-stop-btn");
    fireEvent.click(stopBtn);
    expect(screen.getByTestId("tutor-send-btn")).toBeInTheDocument();

    // Backend finishes persisting user message and returns stream ack after Stop was clicked
    await act(async () => {
      dbMessages.push({
        id: "u_1",
        sessionId: session.id,
        role: "user",
        content: "First inflight question",
        citations: [],
        citationsJson: null,
        contextSnippet: null,
        tokenIn: 0,
        tokenOut: 0,
        createdAt: "2026-12-03T10:00:01.000Z",
      });
      resolveFirstSend({
        streamId: "st_1",
        userMessageId: "u_1",
        assistantMessageId: "a_1",
      });
    });

    await waitFor(() => expect(cancelSpy).toHaveBeenCalledWith("st_1"));

    // Send 2nd message; 1st user message must remain visible and appear exactly once
    fireEvent.change(input, { target: { value: "Second question" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() => expect(screen.getByTestId("tutor-stop-btn")).toBeInTheDocument());
    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "st_2",
        sessionId: "sess_inflight",
        messageId: "a_2",
        delta: "Answer to second question.",
        reasoningDelta: null,
      });
      emitTauriEvent("llm:done", {
        streamId: "st_2",
        sessionId: "sess_inflight",
        messageId: "a_2",
        content: "Answer to second question.",
        citations: [],
        usage: { promptTokens: 10, completionTokens: 5 },
        cancelled: false,
      });
    });

    await waitFor(() =>
      expect(screen.getByText(/Answer to second question\./)).toBeInTheDocument(),
    );
    expect(screen.getAllByText("First inflight question")).toHaveLength(1);
    expect(screen.getAllByText("Second question")).toHaveLength(1);
  });

  it("does not duplicate user message on refetch after cancelling an in-flight tutorSend", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const session: TutorSession = {
      id: "sess_dup",
      title: "Duplicate Check",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    const dbMessages: TutorMessage[] = [];
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    const getSpy = vi.spyOn(api, "tutorSessionGet").mockImplementation(async () => ({
      session,
      messages: [...dbMessages],
    }));

    let resolveSend!: (ack: TutorSendResult) => void;
    vi.spyOn(api, "tutorSend").mockImplementationOnce(
      () =>
        new Promise<TutorSendResult>((resolve) => {
          resolveSend = resolve;
        }),
    );
    const cancelSpy = vi.spyOn(api, "tutorCancel").mockResolvedValue();

    const qc = createTestQueryClient();
    useTutorDrawerStore.getState().openTutor({ scopeType: "global" }, { sessionId: "sess_dup" });
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/"]}>
          <Routes>
            <Route path="/" element={<TutorDrawer />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");

    fireEvent.change(input, { target: { value: "Inflight question" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    const stopBtn = await screen.findByTestId("tutor-stop-btn");
    fireEvent.click(stopBtn);

    await act(async () => {
      dbMessages.push({
        id: "u_dup_1",
        sessionId: "sess_dup",
        role: "user",
        content: "Inflight question",
        citations: [],
        citationsJson: null,
        contextSnippet: null,
        tokenIn: 0,
        tokenOut: 0,
        createdAt: "2026-12-03T10:00:01.000Z",
      });
      resolveSend({
        streamId: "st_dup",
        userMessageId: "u_dup_1",
        assistantMessageId: "a_dup_1",
      });
    });

    await waitFor(() => expect(cancelSpy).toHaveBeenCalledWith("st_dup"));
    await waitFor(() => expect(getSpy.mock.calls.length).toBeGreaterThanOrEqual(2));

    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["tutorSession", "sess_dup"] });
    });

    expect(input).toHaveValue("");
    expect(screen.getAllByText("Inflight question")).toHaveLength(1);
    expect(screen.queryByText("…")).toBeNull();
  });

  it("toggles smartSkillMode in TutorDrawer and displays auto-selected-skills-badge on llm:done", async () => {
    window.localStorage.removeItem("knowstar.smartSkillMode");
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const session: TutorSession = {
      id: "sess_smart",
      title: "Smart Chat",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    const sendSpy = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_smart",
      userMessageId: "u_smart",
      assistantMessageId: "a_smart",
    });

    useTutorDrawerStore.getState().openTutor({ scopeType: "global" }, { sessionId: "sess_smart" });
    renderWithProviders(<TutorDrawer />);

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    expect(screen.queryByTestId("smart-skill-toggle")).toBeNull();
    expect(screen.queryByTestId("smart-skill-chip")).toBeNull();
    fireEvent.change(input, { target: { value: "/smart" } });
    fireEvent.click(await screen.findByTestId("smart-skill-toggle"));
    expect(screen.getByTestId("smart-skill-chip")).toBeInTheDocument();
    expect(input).toHaveValue("");
    await screen.findByText("deepseek-chat");
    fireEvent.change(input, { target: { value: "Summarize using smart skills" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() =>
      expect(sendSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          sessionId: "sess_smart",
          smartSkillMode: true,
        }),
      ),
    );

    act(() => {
      emitTauriEvent("llm:done", {
        streamId: "st_smart",
        sessionId: "sess_smart",
        messageId: "a_smart",
        content: "Here is your smart summary.",
        citations: [],
        usage: { promptTokens: 12, completionTokens: 8 },
        cancelled: false,
        autoSelectedSkillIds: ["custom.cornell-notes"],
      });
    });

    const badge = await screen.findByTestId("auto-selected-skills-badge");
    expect(badge).toHaveTextContent("custom.cornell-notes");
  });

  it("renders auto-selected-skills-badge on reloaded historical assistant messages even when smartSkillMode is off", async () => {
    window.localStorage.removeItem("knowstar.smartSkillMode");
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const list = vi.spyOn(api, "skillList").mockResolvedValue([{
      id: "community.brainstorming", source: "community", version: "1", stage: "any", scope: ["course"],
      name: { "zh-CN": "发散思考", "en-US": "Brainstorming" }, description: {},
      enabled: false, params: {}, outputType: "document",
    }]);
    const session: TutorSession = {
      id: "sess_reload_smart",
      title: "Reloaded Smart Session",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({
      session,
      messages: [
        {
          id: "u_hist_1",
          sessionId: session.id,
          role: "user",
          content: "Help plan my study session",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 0,
          tokenOut: 0,
          createdAt: "2026-12-03T10:00:00.000Z",
        },
        {
          id: "a_hist_1",
          sessionId: session.id,
          role: "assistant",
          content: "Let us focus on the main concept.",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 10,
          tokenOut: 12,
          createdAt: "2026-12-03T10:00:01.000Z",
          autoSelectedSkillIds: ["community.brainstorming", "custom.missing"],
        },
      ],
    });
    const sendSpy = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_follow",
      userMessageId: "u_follow",
      assistantMessageId: "a_follow",
    });

    useTutorDrawerStore.getState().openTutor({ scopeType: "global" }, { sessionId: session.id });
    renderWithProviders(<TutorDrawer />);

    expect(screen.queryByTestId("smart-skill-toggle")).toBeNull();
    expect(screen.queryByTestId("smart-skill-chip")).toBeNull();

    const badge = await screen.findByTestId("auto-selected-skills-badge");
    await waitFor(() => expect(badge).toHaveTextContent("发散思考"));
    expect(badge).toHaveTextContent("custom.missing");
    expect(badge).toHaveAttribute("title", "community.brainstorming, custom.missing");
    expect(list).toHaveBeenCalledTimes(1);

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");
    fireEvent.change(input, { target: { value: "Follow-up without smart mode" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() =>
      expect(sendSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          sessionId: session.id,
          smartSkillMode: false,
        }),
      ),
    );
  });

  it("registers listenLlmEvents once without rebinding across async listen delay, flushes first delta at 0ms, and batches subsequent deltas at ~16ms", async () => {
    vi.mocked(listen).mockImplementation(
      (async (name: string, cb: (event: { payload: unknown }) => void) => {
        await new Promise((r) => setTimeout(r, 12));
        let set = eventHandlers.get(name);
        if (!set) {
          set = new Set();
          eventHandlers.set(name, set);
        }
        set.add(cb);
        return () => {
          set?.delete(cb);
        };
      }) as unknown as typeof listen,
    );

    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const session: TutorSession = {
      id: "sess_norebind",
      title: "No Rebind Stream",
      scopeType: "global",
      scopeId: null,
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_norebind",
      userMessageId: "u_nr",
      assistantMessageId: "a_nr",
    });

    useTutorDrawerStore
      .getState()
      .openTutor({ scopeType: "global" }, { sessionId: session.id });
    renderWithProviders(<TutorDrawer />);

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");
    await waitFor(() => expect(eventHandlers.get("llm:delta")?.size).toBe(1));
    const initialListenCallCount = vi.mocked(listen).mock.calls.length;
    expect(initialListenCallCount).toBe(3);

    fireEvent.change(input, { target: { value: "Check stream listener stability" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await screen.findByTestId("tutor-stop-btn");

    // 1st delta must flush synchronously at 0ms inside act
    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "st_norebind",
        sessionId: "sess_norebind",
        messageId: "a_nr",
        delta: "FirstToken ",
        reasoningDelta: null,
      });
    });
    expect(screen.getByText("FirstToken")).toBeInTheDocument();

    // Subsequent high-frequency deltas batch at ~16ms without dropping any packet or rebinding listeners
    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "st_norebind",
        sessionId: "sess_norebind",
        messageId: "a_nr",
        delta: "Second ",
        reasoningDelta: null,
      });
      emitTauriEvent("llm:delta", {
        streamId: "st_norebind",
        sessionId: "sess_norebind",
        messageId: "a_nr",
        delta: "Third ",
        reasoningDelta: null,
      });
    });
    await waitFor(() =>
      expect(screen.getByText("FirstToken Second Third")).toBeInTheDocument(),
    );

    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "st_norebind",
        sessionId: "sess_norebind",
        messageId: "a_nr",
        delta: "Fourth.",
        reasoningDelta: null,
      });
    });
    await waitFor(() =>
      expect(screen.getByText("FirstToken Second Third Fourth.")).toBeInTheDocument(),
    );
    expect(vi.mocked(listen).mock.calls.length).toBe(initialListenCallCount);
  });

  it("clears residual addonSkillIds when TutorDrawer scope context switches", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "skillList").mockResolvedValue([
      {
        id: "community.obsidian-markdown",
        version: "1.0.0",
        source: "community",
        stage: "any",
        scope: ["course"],
        name: { "zh-CN": "Obsidian 笔记", "en-US": "Obsidian Notes" },
        description: { "zh-CN": "desc", "en-US": "desc" },
        params: {},
        enabled: true,
        outputType: "document",
      },
    ]);
    const sessionB: TutorSession = {
      id: "sess_cB_clean",
      title: "Course B",
      scopeType: "course",
      scopeId: "cB",
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    vi.spyOn(api, "tutorSessionList").mockImplementation(async (params) =>
      params?.scopeId === "cB" ? [sessionB] : [],
    );
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session: sessionB, messages: [] });
    const sendSpy = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_cB",
      userMessageId: "u_cB",
      assistantMessageId: "a_cB",
    });

    useTutorDrawerStore.getState().openTutor({
      scopeType: "course",
      scopeId: "cA",
      label: "Course A",
    });
    renderWithProviders(<TutorDrawer />);

    const composer = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    fireEvent.change(composer, { target: { value: "/obsidian" } });
    fireEvent.click(await screen.findByTestId("tutor-skill-community.obsidian-markdown"));
    expect(screen.getByTestId("skill-addon-chip-community.obsidian-markdown")).toBeInTheDocument();
    expect(composer).toHaveValue("");

    // Switch drawer context to Course B
    act(() => {
      useTutorDrawerStore.getState().openTutor({
        scopeType: "course",
        scopeId: "cB",
        label: "Course B",
      });
    });

    const input = await screen.findByPlaceholderText(/Ask the AI assistant|结合当前学习内容/);
    await screen.findByText("deepseek-chat");
    fireEvent.change(input, { target: { value: "Hello Course B" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() => expect(sendSpy).toHaveBeenCalledTimes(1));
    expect(sendSpy.mock.calls[0]?.[0]?.addonSkillIds).toBeUndefined();
  });

  it("hydrates pre-mount smartSkillMode, syncs reactively via useTutorDrawerStore without CustomEvent, and invalidates homeDashboardSummary on save-to-note", async () => {
    window.localStorage.setItem("knowstar.smartSkillMode", "true");
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const session: TutorSession = {
      id: "sess_sync_note",
      title: "Sync & Note",
      scopeType: "course",
      scopeId: "c1",
      materialId: null,
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({
      session,
      messages: [
        {
          id: "u_n1",
          sessionId: session.id,
          role: "user",
          content: "Explain SVD",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 0,
          tokenOut: 0,
          createdAt: "2026-12-03T10:00:00.000Z",
        },
        {
          id: "a_n1",
          sessionId: session.id,
          role: "assistant",
          content: "SVD factors any matrix into U Sigma V^T.",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 10,
          tokenOut: 12,
          createdAt: "2026-12-03T10:00:01.000Z",
        },
      ],
    });
    vi.spyOn(api, "tutorSaveToNote").mockResolvedValue({
      summary: {
        id: "art_note_1",
        courseId: "c1",
        materialId: null,
        planId: null,
        taskId: null,
        skillId: "tutor.note",
        stage: "learn",
        outputType: "markdown",
        title: "SVD Tutor Note",
        outLang: "en-US",
        detailTier: "standard",
        createdAt: 1000,
        updatedAt: 1000,
      },
      contentMd: "# SVD Tutor Note",
      sectionIds: [],
      citations: {},
      metadataJson: "{}",
    });

    const qc = createTestQueryClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");
    const dispatchSpy = vi.spyOn(window, "dispatchEvent");

    useTutorDrawerStore.getState().openTutor(
      { scopeType: "course", scopeId: "c1", label: "Linear Algebra" },
      { sessionId: session.id },
    );

    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/"]}>
          <Routes>
            <Route path="/" element={<TutorDrawer />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const chip = await screen.findByTestId("smart-skill-chip");
    expect(chip).toBeVisible();
    expect(useTutorDrawerStore.getState().smartSkillMode).toBe(true);

    // Toggling inside TutorDrawer updates store & localStorage without firing any CustomEvent
    dispatchSpy.mockClear();
    fireEvent.click(chip);
    expect(screen.queryByTestId("smart-skill-chip")).toBeNull();
    expect(useTutorDrawerStore.getState().smartSkillMode).toBe(false);
    expect(window.localStorage.getItem("knowstar.smartSkillMode")).toBe("false");
    expect(
      dispatchSpy.mock.calls.some(
        ([ev]) => ev instanceof CustomEvent && ev.type === "knowstar:smart-skill-mode",
      ),
    ).toBe(false);

    // Store mutation from sibling surface (e.g. PlaygroundPage) updates TutorDrawer immediately
    act(() => {
      useTutorDrawerStore.getState().setSmartSkillMode(true);
    });
    expect(screen.getByTestId("smart-skill-chip")).toBeVisible();

    // Cross-window StorageEvent hydrates store reactively
    act(() => {
      window.localStorage.setItem("knowstar.smartSkillMode", "false");
      window.dispatchEvent(
        new StorageEvent("storage", { key: "knowstar.smartSkillMode", newValue: "false" }),
      );
    });
    expect(screen.queryByTestId("smart-skill-chip")).toBeNull();

    // Saving a tutor session as a note refreshes artifacts and the home dashboard.
    const saveBtn = await screen.findByTestId("tutor-save-to-note-btn");
    invalidateSpy.mockClear();
    fireEvent.click(saveBtn);

    expect(await screen.findByTestId("tutor-saved-note-banner")).toHaveTextContent(
      "SVD Tutor Note",
    );
    const invalidatedRoots = invalidateSpy.mock.calls.map(
      ([arg]) => (arg as { queryKey?: unknown[] })?.queryKey?.[0],
    );
    expect(invalidatedRoots).toContain("artifacts");
    expect(invalidatedRoots).toContain("homeDashboardSummary");
  });

  it("renders as a docked non-modal right panel without a fixed backdrop and supports resizing with persistence", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);

    useTutorDrawerStore.getState().openTutor({ scopeType: "global" });
    renderWithProviders(<TutorDrawer />, { route: "/", path: "/" });

    const panel = await screen.findByTestId("tutor-drawer");
    expect(panel).toHaveAttribute("role", "complementary");
    expect(panel).not.toHaveAttribute("aria-modal");
    expect(panel).toHaveAttribute("data-docked", "right");
    expect(panel.className).not.toContain("fixed");
    expect(screen.queryByTestId("tutor-drawer-backdrop")).not.toBeInTheDocument();
    expect(panel.style.width).toBe(`${DEFAULT_TUTOR_PANEL_WIDTH}px`);

    const handle = screen.getByTestId("tutor-drawer-resize-handle");
    fireEvent.pointerDown(handle, { clientX: 800 });
    fireEvent.pointerMove(window, { clientX: 720 });
    fireEvent.pointerUp(window);

    expect(useTutorDrawerStore.getState().panelWidth).toBe(480);
    expect(panel.style.width).toBe("480px");
    expect(window.localStorage.getItem(TUTOR_PANEL_WIDTH_STORAGE_KEY)).toBe("480");

    // Keyboard resize + double-click reset back to default width
    fireEvent.keyDown(handle, { key: "ArrowRight" });
    expect(useTutorDrawerStore.getState().panelWidth).toBe(456);
    fireEvent.doubleClick(handle);
    expect(useTutorDrawerStore.getState().panelWidth).toBe(DEFAULT_TUTOR_PANEL_WIDTH);
    expect(panel.style.width).toBe(`${DEFAULT_TUTOR_PANEL_WIDTH}px`);
  });
});
