import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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
          content: "Help scope my research question",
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
          content: "Let us narrow down the core hypothesis.",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 10,
          tokenOut: 12,
          createdAt: "2026-12-03T10:00:01.000Z",
          autoSelectedSkillIds: ["community.brainstorming"],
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
    expect(badge).toHaveTextContent("community.brainstorming");

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const composer = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    const input = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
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

    // Saving Tutor session to note invalidates artifacts, researchArtifacts, AND homeDashboardSummary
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
    expect(invalidatedRoots).toContain("researchArtifacts");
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

  it("isolates shared-paper sessions, new chat paperProjectId, AgentMemoryModal scope, and save-to-note across A -> B -> A project switches", async () => {
    const { agentApi } = await import("@/lib/agentIpc");
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    vi.spyOn(api, "providersList").mockResolvedValue([]);
    vi.spyOn(api, "researchProjectList").mockResolvedValue([]);
    const memoryListSpy = vi.spyOn(agentApi, "agentMemoriesList").mockResolvedValue([]);

    const sessA: TutorSession = {
      id: "sess_proj_A",
      title: "Project A Discussion",
      scopeType: "paper",
      scopeId: "paper_P",
      paperProjectId: "proj_A",
      materialId: "m_paper_P",
      kpId: null,
      mistakeId: null,
      artifactId: null,
      providerId: null,
      modelId: null,
      createdAt: "2026-12-03T10:00:00.000Z",
      updatedAt: "2026-12-03T10:00:00.000Z",
    };
    const sessB: TutorSession = {
      ...sessA,
      id: "sess_proj_B",
      title: "Project B Discussion",
      paperProjectId: "proj_B",
    };
    const sessLib: TutorSession = {
      ...sessA,
      id: "sess_lib",
      title: "Unbound Library Discussion",
      paperProjectId: null,
    };
    const createdSessB2: TutorSession = {
      ...sessB,
      id: "sess_proj_B_new",
      title: "Project B New Chat",
    };

    const messagesBySession: Record<string, TutorMessage[]> = {
      sess_proj_A: [
        {
          id: "u_a1",
          sessionId: "sess_proj_A",
          role: "user",
          content: "Summarize under Project A",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 0,
          tokenOut: 0,
          createdAt: "2026-12-03T10:00:00.000Z",
        },
        {
          id: "a_a1",
          sessionId: "sess_proj_A",
          role: "assistant",
          content: "Project A synthesis using ONLY_A hypothesis and GLOBAL rule.",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 10,
          tokenOut: 14,
          createdAt: "2026-12-03T10:00:01.000Z",
        },
      ],
      sess_proj_B: [
        {
          id: "u_b1",
          sessionId: "sess_proj_B",
          role: "user",
          content: "Summarize under Project B",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 0,
          tokenOut: 0,
          createdAt: "2026-12-03T10:00:00.000Z",
        },
        {
          id: "a_b1",
          sessionId: "sess_proj_B",
          role: "assistant",
          content: "Project B synthesis using ONLY_B hypothesis and GLOBAL rule.",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 10,
          tokenOut: 14,
          createdAt: "2026-12-03T10:00:01.000Z",
        },
      ],
      sess_lib: [
        {
          id: "a_lib1",
          sessionId: "sess_lib",
          role: "assistant",
          content: "Library synthesis using GLOBAL rule only.",
          citations: [],
          citationsJson: null,
          contextSnippet: null,
          tokenIn: 10,
          tokenOut: 10,
          createdAt: "2026-12-03T10:00:01.000Z",
        },
      ],
      sess_proj_B_new: [],
    };

    const allSessions: TutorSession[] = [sessA, sessB, sessLib];
    vi.spyOn(api, "tutorSessionList").mockImplementation(async () => [...allSessions]);
    vi.spyOn(api, "tutorSessionGet").mockImplementation(async (id: string) => {
      const found = [...allSessions, createdSessB2].find((s) => s.id === id) ?? sessA;
      return { session: found, messages: messagesBySession[id] ?? [] };
    });
    const createSpy = vi.spyOn(api, "tutorSessionCreate").mockImplementation(async () => {
      allSessions.unshift(createdSessB2);
      return createdSessB2;
    });
    const sendSpy = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_b_new",
      userMessageId: "u_b2",
      assistantMessageId: "a_b2",
    } as TutorSendResult);
    const saveNoteSpy = vi.spyOn(api, "tutorSaveToNote").mockResolvedValue({
      summary: {
        id: "art_proj_A_note",
        courseId: "__research_library__",
        materialId: "m_paper_P",
        planId: null,
        taskId: null,
        skillId: "tutor.note",
        stage: "research",
        outputType: "markdown",
        title: "Shared Paper P Note (Project A)",
        outLang: "en-US",
        detailTier: "standard",
        createdAt: 1000,
        updatedAt: 1000,
      },
      contentMd: "# Project A Note",
      sectionIds: [],
      citations: {},
      metadataJson: JSON.stringify({ paperId: "paper_P", researchProjectId: "proj_A" }),
    });

    // 1. Open shared paper P in Project A -> selects sessA, hides sessB & sessLib
    useTutorDrawerStore.getState().openTutor({
      scopeType: "paper",
      scopeId: "paper_P",
      paperProjectId: "proj_A",
      materialId: "m_paper_P",
      label: "Shared Paper P",
    });
    renderWithProviders(<TutorDrawer />);

    expect(await screen.findByText(/ONLY_A hypothesis/)).toBeInTheDocument();
    expect(screen.queryByText(/ONLY_B hypothesis/)).not.toBeInTheDocument();
    const selectA = screen.getByTestId("tutor-session-select") as HTMLSelectElement;
    expect(selectA.value).toBe("sess_proj_A");
    const optionTextsA = Array.from(selectA.options).map((o) => o.textContent);
    expect(optionTextsA).toContain("Project A Discussion");
    expect(optionTextsA).not.toContain("Project B Discussion");
    expect(optionTextsA).not.toContain("Unbound Library Discussion");

    // AgentMemoryModal defaults to research_project = proj_A
    memoryListSpy.mockClear();
    fireEvent.click(screen.getByTestId("tutor-memory-trigger-btn"));
    await waitFor(() =>
      expect(memoryListSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          scopeKind: "research_project",
          scopeId: "proj_A",
          includeGlobal: true,
        }),
      ),
    );
    fireEvent.keyDown(window, { key: "Escape" });

    // 2. Switch shared paper P to Project B -> selects sessB, hides sessA & sessLib
    act(() => {
      useTutorDrawerStore.getState().openTutor({
        scopeType: "paper",
        scopeId: "paper_P",
        paperProjectId: "proj_B",
        materialId: "m_paper_P",
        label: "Shared Paper P",
      });
    });

    expect(await screen.findByText(/ONLY_B hypothesis/)).toBeInTheDocument();
    expect(screen.queryByText(/ONLY_A hypothesis/)).not.toBeInTheDocument();
    const selectB = screen.getByTestId("tutor-session-select") as HTMLSelectElement;
    expect(selectB.value).toBe("sess_proj_B");
    const optionTextsB = Array.from(selectB.options).map((o) => o.textContent);
    expect(optionTextsB).toContain("Project B Discussion");
    expect(optionTextsB).not.toContain("Project A Discussion");
    expect(optionTextsB).not.toContain("Unbound Library Discussion");

    // AgentMemoryModal re-keys to research_project = proj_B
    memoryListSpy.mockClear();
    fireEvent.click(screen.getByTestId("tutor-memory-trigger-btn"));
    await waitFor(() =>
      expect(memoryListSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          scopeKind: "research_project",
          scopeId: "proj_B",
          includeGlobal: true,
        }),
      ),
    );
    fireEvent.keyDown(window, { key: "Escape" });

    // Starting a new session in Project B binds paperProjectId: "proj_B"
    fireEvent.click(screen.getByTestId("tutor-new-session-btn"));
    const composerB = await screen.findByPlaceholderText(/Ask the AI tutor|结合当前学习内容/);
    fireEvent.change(composerB, { target: { value: "New question in Project B" } });
    await waitFor(() => expect(screen.getByTestId("tutor-send-btn")).not.toBeDisabled());
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() => expect(createSpy).toHaveBeenCalledTimes(1));
    expect(createSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        scopeType: "paper",
        scopeId: "paper_P",
        paperProjectId: "proj_B",
        materialId: "m_paper_P",
      }),
    );
    await waitFor(() => expect(sendSpy).toHaveBeenCalledTimes(1));

    // 3. Switch back to Project A (A -> B -> A) -> restores sessA and saves note bound to sessA
    act(() => {
      useTutorDrawerStore.getState().openTutor({
        scopeType: "paper",
        scopeId: "paper_P",
        paperProjectId: "proj_A",
        materialId: "m_paper_P",
        label: "Shared Paper P",
      });
    });

    expect(await screen.findByText(/ONLY_A hypothesis/)).toBeInTheDocument();
    expect(screen.queryByText(/ONLY_B hypothesis/)).not.toBeInTheDocument();
    expect((screen.getByTestId("tutor-session-select") as HTMLSelectElement).value).toBe(
      "sess_proj_A",
    );

    const saveBtn = await screen.findByTestId("tutor-save-to-note-btn");
    fireEvent.click(saveBtn);
    await waitFor(() =>
      expect(saveNoteSpy).toHaveBeenCalledWith({
        sessionId: "sess_proj_A",
        messageIds: null,
      }),
    );
    expect(await screen.findByTestId("tutor-saved-note-banner")).toHaveTextContent(
      "Shared Paper P Note (Project A)",
    );

    // 4. Unbound library context (paperProjectId: null) isolates sessLib and defaults memory scope to global
    act(() => {
      useTutorDrawerStore.getState().openTutor({
        scopeType: "paper",
        scopeId: "paper_P",
        paperProjectId: null,
        materialId: "m_paper_P",
        label: "Shared Paper P",
      });
    });

    expect(await screen.findByText(/Library synthesis using GLOBAL rule only/)).toBeInTheDocument();
    const selectLib = screen.getByTestId("tutor-session-select") as HTMLSelectElement;
    expect(selectLib.value).toBe("sess_lib");
    const optionTextsLib = Array.from(selectLib.options).map((o) => o.textContent);
    expect(optionTextsLib).toContain("Unbound Library Discussion");
    expect(optionTextsLib).not.toContain("Project A Discussion");
    expect(optionTextsLib).not.toContain("Project B Discussion");

    memoryListSpy.mockClear();
    fireEvent.click(screen.getByTestId("tutor-memory-trigger-btn"));
    await waitFor(() =>
      expect(memoryListSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          scopeKind: "global",
          scopeId: null,
          includeGlobal: false,
        }),
      ),
    );
  });
});
