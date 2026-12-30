import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, Route, Routes } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TutorDrawer } from "@/features/tutor/TutorDrawer";
import { agentApi, type AgentSessionStartInput } from "@/lib/agentIpc";
import {
  api,
  type AppSettings,
  type Course,
  type ResolvedChunk,
  type TutorMessage,
  type TutorSession,
} from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { createTestQueryClient, renderWithProviders } from "@/test/testUtils";
import { PlaygroundPage } from "./PlaygroundPage";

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
  for (const cb of eventHandlers.get(name) ?? []) {
    cb({ payload });
  }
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
  chunkId: "ck_1",
  materialId: "m_1",
  materialTitle: "Linear Algebra",
  sectionId: "sec_1",
  sectionTitle: "Eigenvalues",
  pageStart: 7,
  pageEnd: 7,
  bboxJson: null,
  snippet: "Av = lambda v",
};

function makeSession(id: string, title: string, scopeType: TutorSession["scopeType"] = "global", scopeId: string | null = null): TutorSession {
  return {
    id,
    title,
    scopeType,
    scopeId,
    materialId: null,
    kpId: null,
    mistakeId: null,
    artifactId: null,
    providerId: "p1",
    modelId: "deepseek-chat",
    createdAt: "2026-12-03T10:00:00.000Z",
    updatedAt: "2026-12-03T10:00:00.000Z",
  };
}

function makeMessage(id: string, sessionId: string, role: "user" | "assistant", content: string): TutorMessage {
  return {
    id,
    sessionId,
    role,
    content,
    citations: [],
    citationsJson: null,
    contextSnippet: null,
    tokenIn: 0,
    tokenOut: 0,
    createdAt: "2026-12-03T10:00:01.000Z",
  };
}

describe("PlaygroundPage", () => {
  const caps = { vision: false, json: false, tools: true, reasoning: false };
  function mockModels() {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "providersList").mockResolvedValue([
      { id: "p1", name: "Cloud", kind: "deepseek", baseUrl: "", hasKey: true, models: [{ id: "deepseek-chat", caps }] },
      { id: "offline", name: "Offline", kind: "local", baseUrl: "http://localhost", hasKey: false, models: [{ id: "deepseek-chat", caps }] },
      {
        id: "signed-out", name: "ChatGPT", kind: "chatgpt", hasKey: false, baseUrl: "",
        chatgpt: { connected: false, planEnabled: false, email: null }, models: [{ id: "cached", caps }],
      },
      {
        id: "plan", name: "ChatGPT", kind: "chatgpt", hasKey: true, baseUrl: "",
        chatgpt: { connected: true, planEnabled: true, email: null },
        models: [{ id: "plan-model", displayName: "Plan model", caps }],
      },
    ]);
    return vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "stream", userMessageId: "user", assistantMessageId: "reply",
    });
  }

  it("switches an existing chat via /model and keeps the draft, history and global role", async () => {
    const send = mockModels();
    const updateSettings = vi.spyOn(api, "settingsSet");
    const session = makeSession("model-test", "Study");
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({
      session, messages: [makeMessage("old", session.id, "user", "Earlier message")],
    });
    renderWithProviders(<PlaygroundPage />, { route: "/playground?sessionId=model-test", path: "/playground" });
    const field = await screen.findByPlaceholderText(/Ask something|输入问题/);
    await screen.findByText("Earlier message");
    fireEvent.change(field, { target: { value: "Follow up\n/model" } });
    fireEvent.keyDown(field, { key: "Enter" });
    const menu = await screen.findByRole("dialog");
    const search = within(menu).getByRole("combobox");
    expect(search).toHaveFocus();
    expect(within(menu).queryByText("cached")).toBeNull();
    expect(within(menu).getAllByRole("option")).toHaveLength(3);
    fireEvent.change(search, { target: { value: "offline" } });
    fireEvent.keyDown(search, { key: "Enter" });
    expect(screen.getByTestId("tutor-model-trigger")).toHaveTextContent("Offline · deepseek-chat");
    expect(field).toHaveValue("Follow up\n");
    expect(screen.getByText("Earlier message")).toBeInTheDocument();
    expect(send).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(send).toHaveBeenCalledWith(expect.objectContaining({
      providerId: "offline", modelId: "deepseek-chat", sessionId: session.id, content: "Follow up",
    })));
    expect(updateSettings).not.toHaveBeenCalled();
  });

  it("keeps the model across session creation and reopening, and supports reverting to the role", async () => {
    const send = mockModels();
    const session = makeSession("model-created", "New");
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    vi.spyOn(api, "tutorSessionCreate").mockResolvedValue(session);
    const view = renderWithProviders(<PlaygroundPage />, { route: "/playground", path: "/playground" });
    await screen.findByText("deepseek-chat");
    const trigger = () => screen.getByTestId("tutor-model-trigger");
    fireEvent.click(trigger());
    fireEvent.click(await screen.findByRole("option", { name: /Plan model/ }));
    expect(trigger()).toHaveTextContent("Plan model");
    fireEvent.change(screen.getByPlaceholderText(/Ask something|输入问题/), { target: { value: "Hello" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));
    await waitFor(() => expect(send).toHaveBeenCalledWith(expect.objectContaining({
      sessionId: session.id, providerId: "plan", modelId: "plan-model",
    })));
    view.unmount();
    renderWithProviders(<PlaygroundPage />, { route: "/playground?sessionId=model-created", path: "/playground" });
    await waitFor(() => expect(trigger()).toHaveTextContent("Plan model"));
    fireEvent.click(trigger());
    fireEvent.keyDown(within(screen.getByRole("dialog")).getByRole("combobox"), { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(trigger()).toHaveTextContent("Plan model");
    fireEvent.click(trigger());
    fireEvent.click(screen.getByRole("button", { name: /Use role default|恢复默认模型/ }));
    expect(trigger()).toHaveTextContent("deepseek-chat");
    expect(localStorage.getItem("knowstar.tutorModel.model-created")).toBeNull();
  });

  afterEach(() => {
    localStorage.removeItem("knowstar.tutorModel.model-test");
    localStorage.removeItem("knowstar.tutorModel.model-created");
    cleanup();
    vi.restoreAllMocks();
    eventHandlers.clear();
    window.localStorage.removeItem("knowstar.smartSkillMode");
    useTutorDrawerStore.setState({
      isOpen: false,
      selectedSessionId: null,
      draftPrompt: "",
      smartSkillMode: false,
    });
  });

  it("lists persisted sessions, switches between them, and deletes via ConfirmModal", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const s1 = makeSession("s1", "First Session");
    const s2 = makeSession("s2", "Second Session");
    let currentSessions = [s1, s2];

    vi.spyOn(api, "tutorSessionList").mockImplementation(async () => currentSessions);
    vi.spyOn(api, "tutorSessionGet").mockImplementation(async (id) => {
      if (id === "s1") {
        return {
          session: s1,
          messages: [makeMessage("m1", "s1", "user", "Question from session 1")],
        };
      }
      return {
        session: s2,
        messages: [makeMessage("m2", "s2", "user", "Question from session 2")],
      };
    });
    const deleteSpy = vi.spyOn(api, "tutorSessionDelete").mockImplementation(async (id) => {
      currentSessions = currentSessions.filter((s) => s.id !== id);
    });

    const confirmSpy = vi.spyOn(window, "confirm");

    renderWithProviders(<PlaygroundPage />, {
      route: "/playground?sessionId=s1",
      path: "/playground",
    });

    expect(await screen.findByText("Question from session 1")).toBeInTheDocument();
    expect(screen.getByText("First Session").closest("button")).toHaveAttribute("aria-current", "true");

    const filter = screen.getByRole("searchbox");
    fireEvent.change(filter, { target: { value: "  second " } });
    expect(screen.queryByTestId("playground-session-item-s1")).toBeNull();
    expect(screen.getByText("Question from session 1")).toBeInTheDocument();
    fireEvent.change(filter, { target: { value: "no matching conversation" } });
    expect(screen.queryByTestId("playground-session-item-s2")).toBeNull();
    fireEvent.keyDown(filter, { key: "Escape" });
    expect(filter).toHaveValue("");
    expect(screen.getByText("First Session")).toBeInTheDocument();

    fireEvent.click(screen.getByText("Second Session"));
    expect(await screen.findByText("Question from session 2")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("playground-delete-session-s2"));
    expect(await screen.findByTestId("confirm-modal")).toBeInTheDocument();
    expect(confirmSpy).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(deleteSpy).toHaveBeenCalledWith("s2"));
    await waitFor(() =>
      expect(screen.queryByTestId("playground-session-item-s2")).not.toBeInTheDocument(),
    );
  });

  it("scopes chat to the course, right-aligns questions, batches deltas, cancels on New chat and flushes citations", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);


    const courses: Course[] = [
      {
        id: "c1",
        title: "Linear Algebra",
        description: null,
        isImplicit: false,
        materialCount: 1,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    vi.spyOn(api, "courseList").mockResolvedValue(courses);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);

    const created = makeSession("s_course", "Linear Algebra", "course", "c1");
    const createSpy = vi.spyOn(api, "tutorSessionCreate").mockResolvedValue(created);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session: created, messages: [] });
    vi.spyOn(api, "tutorSend")
      .mockResolvedValueOnce({
        streamId: "stream-pg-1",
        userMessageId: "u1",
        assistantMessageId: "a1",
      })
      .mockResolvedValueOnce({
        streamId: "stream-pg-2",
        userMessageId: "u2",
        assistantMessageId: "a2",
      });
    const cancelSpy = vi.spyOn(api, "tutorCancel").mockResolvedValue();
    vi.spyOn(api, "chunksResolve").mockResolvedValue([SAMPLE_CHUNK]);

    renderWithProviders(<PlaygroundPage />, {
      route: "/playground",
      path: "/playground",
    });

    const scopeSelect = await screen.findByTestId("playground-scope-type");
    fireEvent.change(scopeSelect, { target: { value: "course" } });

    const targetSelect = await screen.findByTestId("playground-scope-target");
    await waitFor(() => expect(targetSelect).toHaveValue("c1"));

    const input = await screen.findByPlaceholderText(/Ask something|输入问题/);
    fireEvent.change(input, { target: { value: "Explain eigenvalues" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() =>
      expect(createSpy).toHaveBeenCalledWith(
        expect.objectContaining({ scopeType: "course", scopeId: "c1" }),
      ),
    );

    const userBubble = await screen.findByText("Explain eigenvalues");
    const row = screen.getByTestId("tutor-turn-user");
    expect(row.firstElementChild).toContainElement(userBubble);
    expect(row.firstElementChild).toHaveClass("ml-auto", "w-fit");

    await waitFor(() => expect(screen.getByTestId("tutor-stop-btn")).toBeInTheDocument());

    const viewport = document.querySelector<HTMLElement>("[data-quick-note-tutor-messages]")!;
    Object.defineProperties(viewport, { scrollHeight: { value: 900 }, clientHeight: { value: 350 } });
    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "stream-pg-1",
        sessionId: "s_course",
        messageId: "a1",
        delta: "Hello ",
        reasoningDelta: null,
      });
      emitTauriEvent("llm:delta", {
        streamId: "stream-pg-1",
        sessionId: "s_course",
        messageId: "a1",
        delta: "batched world",
        reasoningDelta: null,
      });
    });

    await waitFor(() => expect(screen.getByText("Hello batched world")).toBeInTheDocument());
    expect(viewport.scrollTop).toBe(550);

    // New chat mid-stream cancels active stream and rejects late zombie deltas
    fireEvent.click(screen.getByTestId("playground-new-session-btn"));
    await waitFor(() => expect(cancelSpy).toHaveBeenCalledWith("stream-pg-1"));

    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "stream-pg-1",
        sessionId: "s_course",
        messageId: "a1",
        delta: "Zombie token",
        reasoningDelta: null,
      });
    });
    await new Promise((r) => setTimeout(r, 70));
    expect(screen.queryByText(/Zombie token/)).toBeNull();

    // Second turn flushes immediately on llm:done and renders clickable citation
    fireEvent.change(input, { target: { value: "Quick flush" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() => expect(screen.getByTestId("tutor-stop-btn")).toBeInTheDocument());

    act(() => {
      emitTauriEvent("llm:delta", {
        streamId: "stream-pg-2",
        sessionId: "s_course",
        messageId: "a2",
        delta: "Immediate ",
        reasoningDelta: null,
      });
      emitTauriEvent("llm:done", {
        streamId: "stream-pg-2",
        sessionId: "s_course",
        messageId: "a2",
        content: "Immediate final [[cite:ck_1|p.7]].",
        citations: [SAMPLE_CHUNK],
        usage: { promptTokens: 10, completionTokens: 5 },
        cancelled: false,
      });
    });

    expect(screen.getByText(/Immediate final/)).toBeInTheDocument();
    expect(screen.getByTestId("tutor-send-btn")).toBeInTheDocument();
    expect(screen.queryByText(/input 10|输入 10|输出 5 tokens/i)).not.toBeInTheDocument();
    expect(screen.getByTestId("tutor-citation-list")).toHaveTextContent("Linear Algebra");
  });

  it("keeps saved session history visible when switching to an unconfigured role and surfaces session load errors", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    const s1 = makeSession("s1", "Saved Session");
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([s1]);
    vi.spyOn(api, "tutorSessionGet").mockImplementation(async (id) => {
      if (id === "s1") {
        return {
          session: s1,
          messages: [
            makeMessage("m1", "s1", "user", "Saved question"),
            makeMessage("m2", "s1", "assistant", "Saved answer"),
          ],
        };
      }
      throw { code: "tutor_session_not_found", message: "Session not found" };
    });

    renderWithProviders(<PlaygroundPage />, {
      route: "/playground?sessionId=s1",
      path: "/playground",
    });

    expect(await screen.findByText("Saved question")).toBeInTheDocument();
    expect(screen.getByText("Saved answer")).toBeInTheDocument();

    // Switch role to unconfigured "reasoner": history must remain visible while banner appears in composer
    const roleSelect = screen.getByLabelText(/^Role$|^角色$/);
    fireEvent.change(roleSelect, { target: { value: "reasoner" } });

    expect(screen.getByText("Saved question")).toBeInTheDocument();
    expect(screen.getByText("Saved answer")).toBeInTheDocument();
    expect(screen.getByTestId("tutor-no-model-banner")).toBeInTheDocument();
  });

  it("displays an error banner when ?sessionId fails to load", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    vi.spyOn(api, "tutorSessionGet").mockRejectedValue({
      code: "tutor_session_not_found",
      message: "Missing session id",
    });

    renderWithProviders(<PlaygroundPage />, {
      route: "/playground?sessionId=missing_id",
      path: "/playground",
    });

    const banner = await screen.findByTestId("playground-error-banner");
    expect(banner).toBeInTheDocument();
  });

  it("supports smart-skill-toggle in PlaygroundPage and renders auto-selected-skills-badge", async () => {
    window.localStorage.removeItem("knowstar.smartSkillMode");
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "skillList").mockResolvedValue([{
      id: "custom.tutor-helper", source: "custom", version: "1", stage: "tutor", scope: ["course"],
      name: { "en-US": "Tutor Helper" }, description: { "en-US": "Explain examples" },
      enabled: true, params: {}, outputType: "document",
    }]);
    const s1 = makeSession("s_smart_pg", "Smart PG");
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([s1]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session: s1, messages: [] });
    const sendSpy = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_pg_smart",
      userMessageId: "u_pg_smart",
      assistantMessageId: "a_pg_smart",
    });

    renderWithProviders(<PlaygroundPage />, {
      route: "/playground?sessionId=s_smart_pg",
      path: "/playground",
    });

    const textarea = await screen.findByPlaceholderText(/Ask something|输入问题/);
    expect(screen.queryByTestId("smart-skill-toggle")).toBeNull();
    expect(screen.queryByTestId("smart-skill-chip")).toBeNull();
    fireEvent.change(textarea, { target: { value: "/smart" } });
    fireEvent.click(await screen.findByTestId("smart-skill-toggle"));
    expect(screen.getByTestId("smart-skill-chip")).toBeInTheDocument();
    expect(textarea).toHaveValue("");
    fireEvent.change(textarea, { target: { value: "/helper" } });
    fireEvent.click(await screen.findByTestId("tutor-skill-custom.tutor-helper"));
    expect(screen.getByTestId("skill-addon-chip-custom.tutor-helper")).toHaveTextContent("Tutor Helper");
    expect(textarea).toHaveValue("");
    fireEvent.change(textarea, { target: { value: "Explain Bayes rule" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() =>
      expect(sendSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          sessionId: "s_smart_pg",
          smartSkillMode: true,
          addonSkillIds: ["custom.tutor-helper"],
          content: "Explain Bayes rule",
        }),
      ),
    );

    act(() => {
      emitTauriEvent("llm:done", {
        streamId: "st_pg_smart",
        sessionId: "s_smart_pg",
        messageId: "a_pg_smart",
        content: "Bayes rule relates P(A|B) and P(B|A).",
        citations: [],
        usage: { promptTokens: 9, completionTokens: 7 },
        cancelled: false,
        autoSelectedSkillIds: ["community.feynman-explainer"],
      });
    });

    expect(await screen.findByTestId("auto-selected-skills-badge")).toHaveTextContent(
      "community.feynman-explainer",
    );
  });

  it("displays true scope for non-draft sessions (kp) and clears addonSkillIds on scope switch", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "skillList").mockResolvedValue([
      {
        id: "community.obsidian-markdown",
        version: "1.0.0",
        source: "community",
        stage: "any",
        scope: ["material", "course"],
        name: { "zh-CN": "Obsidian", "en-US": "Obsidian" },
        description: { "zh-CN": "d", "en-US": "d" },
        params: {},
        enabled: true,
        outputType: "document",
      },
    ]);
    const kpSession = makeSession(
      "s_kp",
      "QEC Discussion",
      "kp",
      "kp_42",
    );
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([kpSession]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session: kpSession, messages: [] });
    vi.spyOn(api, "courseList").mockResolvedValue([
      {
        id: "c1",
        title: "Linear Algebra",
        description: null,
        isImplicit: false,
        materialCount: 1,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ]);
    const createdGlobal = makeSession("s_new_global", "Global Chat", "global", null);
    vi.spyOn(api, "tutorSessionCreate").mockResolvedValue(createdGlobal);
    const sendSpy = vi.spyOn(api, "tutorSend").mockResolvedValue({
      streamId: "st_pg_scope",
      userMessageId: "u_pg_s",
      assistantMessageId: "a_pg_s",
    });

    renderWithProviders(<PlaygroundPage />, {
      route: "/playground?sessionId=s_kp",
      path: "/playground",
    });

    const scopeSelect = (await screen.findByTestId("playground-scope-type")) as HTMLSelectElement;
    await waitFor(() => expect(scopeSelect.value).toBe("kp"));
    expect(await screen.findByTestId("playground-session-scope-detail")).toHaveTextContent(
      "QEC Discussion",
    );

    // Select an addon skill on kp session, then switch scope to global
    const composer = await screen.findByPlaceholderText(/Ask something|输入问题/);
    fireEvent.change(composer, { target: { value: "/obsidian" } });
    fireEvent.click(await screen.findByTestId("tutor-skill-community.obsidian-markdown"));
    expect(screen.getByTestId("skill-addon-chip-community.obsidian-markdown")).toBeInTheDocument();
    expect(composer).toHaveValue("");

    fireEvent.change(scopeSelect, { target: { value: "global" } });
    await waitFor(() => expect(scopeSelect.value).toBe("global"));

    const textarea = await screen.findByPlaceholderText(/Ask something|输入问题/);
    fireEvent.change(textarea, { target: { value: "Fresh global question" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    await waitFor(() => expect(sendSpy).toHaveBeenCalledTimes(1));
    expect(sendSpy.mock.calls[0]?.[0]?.addonSkillIds).toBeUndefined();
  });

  it("renders AI Learning Coaches launcher strip, launches specialized coaches with current scope, and jumps to context route", async () => {
    mockModels();
    const listKps = vi.spyOn(api, "knowledgePointsList").mockResolvedValue([{
      id: "kp-coach", courseId: "c_coach", materialId: null, sectionId: null,
      title: "Spin states", summary: "Compare two states", tags: [], chunkIds: [], prereqIds: [],
      difficulty: 2, importance: 3, createdAt: 0, updatedAt: 0,
    }]);
    const listMistakes = vi.spyOn(api, "mistakesList").mockResolvedValue([{
      id: "mistake-coach", courseId: "c_coach", questionId: null, attemptId: null,
      kpId: "kp-coach", status: "open", errorType: "concept", errorReason: null, diagnosis: null,
      stem: "Which spin is allowed?", sourceImagePath: null, notes: null,
      variantQuestionIds: [], variantCount: 0, createdAt: 0, updatedAt: 0,
    }]);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    vi.spyOn(api, "courseList").mockResolvedValue([
      {
        id: "c_coach",
        title: "Quantum Mechanics",
        description: null,
        isImplicit: false,
        materialCount: 2,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ]);

    const startCalls: AgentSessionStartInput[] = [];
    vi.spyOn(agentApi, "sessionStart").mockImplementation(async (input) => {
      startCalls.push(input);
      return {
        session: {
          id: `sess-${input.agentId}`,
          title: `Coach ${input.agentId}`,
          scopeType: "course",
          scopeId: input.scopeId ?? null,
          materialId: null,
          kpId: null,
          mistakeId: null,
          artifactId: null,
          providerId: "p1",
          modelId: "deepseek-chat",
          createdAt: "2026-12-13T10:00:00.000Z",
          updatedAt: "2026-12-13T10:00:00.000Z",
        },
        agentId: input.agentId,
        agentName: input.agentId,
        messages: [],
        phase: "opening",
        phaseTitle: "Opening",
        hintLevel: 0,
        maxHintLevel: 4,
        turnCount: 0,
        completed: false,
        revealUnlocked: false,
        canUnlockReveal: false,
        toolEvents: [],
        summary: null,
        mistakeId: null,
        flawedRule: null,
        invariantRule: null,
        mistakeResolved: false,
        verifiedByAttemptId: null,
        defenseMode: false,
      };
    });

    renderWithProviders(<PlaygroundPage />, {
      route: "/playground",
      path: "/playground",
      extraRoutes: [
        <Route
          key="course-dest"
          path="/courses/:courseId"
          element={<div data-testid="coach-course-destination">Course Context Open</div>}
        />,
      ],
    });

    const coaches = await screen.findByTestId("playground-coaches-strip");
    expect(coaches).toBeVisible();
    expect(coaches).not.toHaveClass("ks-glass-chrome");
    expect(screen.getByTestId("playground-coach-socratic-coach")).not.toHaveClass("ks-glass-pill");
    const prompt = await screen.findByText(/Try asking|可以试着问/);
    expect(prompt.closest(".ks-glass-chrome, .ks-glass-surface")).toBeNull();
    const history = screen.getByRole("complementary");
    expect(history).not.toHaveClass("ks-glass-chrome");
    expect(within(history).getByTestId("playground-new-session-btn")).toBeEnabled();

    // Select a course scope so coaches inherit course context
    fireEvent.change(screen.getByTestId("playground-scope-type"), { target: { value: "course" } });
    await waitFor(() =>
      expect(screen.getByTestId("playground-scope-target")).toHaveValue("c_coach"),
    );

    // An explicit model applies to specialist sessions, without changing global settings.
    fireEvent.click(screen.getByTestId("tutor-model-trigger"));
    const search = within(await screen.findByRole("dialog")).getByRole("combobox");
    fireEvent.change(search, { target: { value: "offline" } });
    fireEvent.keyDown(search, { key: "Enter" });
    fireEvent.click(screen.getByTestId("playground-coach-socratic-coach"));
    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    await waitFor(() => expect(startCalls).toHaveLength(1));
    expect(startCalls[0]).toMatchObject({
      agentId: "socratic-coach",
      scopeKind: "course",
      scopeId: "c_coach",
      providerId: "offline",
      modelId: "deepseek-chat",
    });
    fireEvent.click(screen.getByTestId("agent-modal-close"));
    await waitFor(() =>
      expect(screen.queryByTestId("specialized-agent-modal")).not.toBeInTheDocument(),
    );

    // Launch Feynman Examiner & Misconception Diagnostician
    fireEvent.click(screen.getByTestId("playground-coach-feynman-examiner"));
    expect(await screen.findByText("Spin states")).toBeVisible();
    expect(startCalls).toHaveLength(1);
    expect(listKps).toHaveBeenCalledWith({ courseId: "c_coach" });
    const topicSearch = within(screen.getByTestId("coach-target-picker")).getByRole("searchbox");
    fireEvent.keyDown(topicSearch, { key: "Enter", isComposing: true });
    expect(topicSearch).toBeInTheDocument();
    // A browser can apply the original Enter to the newly focused coach textarea.
    expect(fireEvent.keyDown(topicSearch, { key: "Enter" })).toBe(false);
    await waitFor(() => expect(startCalls).toHaveLength(2));
    expect(startCalls[1]).toMatchObject({ agentId: "feynman-examiner", kpId: "kp-coach", providerId: "offline" });
    fireEvent.click(screen.getByTestId("agent-modal-close"));

    fireEvent.click(screen.getByTestId("playground-coach-misconception-diagnostician"));
    const mistake = await screen.findByText("Which spin is allowed?");
    expect(startCalls).toHaveLength(2);
    expect(listMistakes).toHaveBeenCalledWith({ courseId: "c_coach" });
    const mistakeSearch = within(screen.getByTestId("coach-target-picker")).getByRole("searchbox");
    fireEvent.keyDown(mistakeSearch, { key: "ArrowDown" });
    expect(mistake.closest("button")).toHaveFocus();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    expect(mistakeSearch).toHaveFocus();
    fireEvent.click(mistake);
    await waitFor(() => expect(startCalls).toHaveLength(3));
    expect(startCalls[2]).toMatchObject({ agentId: "misconception-diagnostician", mistakeId: "mistake-coach" });
    fireEvent.click(screen.getByTestId("agent-modal-close"));

    // Context jump navigates directly to selected course
    fireEvent.click(screen.getByTestId("playground-coaches-context-jump"));
    expect(await screen.findByTestId("coach-course-destination")).toBeInTheDocument();
  });

  it("synchronizes smartSkillMode bidirectionally between PlaygroundPage and TutorDrawer in real time without CustomEvent polling and invalidates 6-stage caches after agent turn", async () => {
    window.localStorage.setItem("knowstar.smartSkillMode", "true");
    vi.spyOn(api, "settingsGet").mockResolvedValue(SETTINGS_WITH_MAIN);
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([]);
    vi.spyOn(agentApi, "sessionStart").mockImplementation(async (input) => ({
      session: makeSession(`agent_${input.agentId}`, "Socratic Turn"),
      agentId: input.agentId,
      agentName: input.agentId,
      messages: [],
      phase: "opening",
      phaseTitle: "Opening",
      hintLevel: 0,
      maxHintLevel: 4,
      turnCount: 1,
      completed: true,
      revealUnlocked: false,
      canUnlockReveal: false,
      toolEvents: [
        {
          toolName: "create_gap_flashcards",
          summary: "Created 1 flashcard",
          isError: false,
        },
      ],
      summary: "Session complete",
      mistakeId: null,
      flawedRule: null,
      invariantRule: null,
      mistakeResolved: false,
      verifiedByAttemptId: null,
      defenseMode: false,
    }));

    useTutorDrawerStore.getState().openTutor({ scopeType: "global" });

    const qc = createTestQueryClient();
    const invalidateSpy = vi.spyOn(qc, "invalidateQueries");
    const dispatchSpy = vi.spyOn(window, "dispatchEvent");

    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/playground"]}>
          <Routes>
            <Route
              path="/playground"
              element={
                <>
                  <PlaygroundPage />
                  <TutorDrawer />
                </>
              }
            />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );

    const drawer = await screen.findByTestId("tutor-drawer");
    await screen.findByPlaceholderText(/Ask something|输入问题/);
    await within(drawer).findByText("deepseek-chat");
    // Pre-mount localStorage value ("true") hydrated immediately on both surfaces.
    expect(await screen.findAllByTestId("smart-skill-chip")).toHaveLength(2);

    // Toggle off in TutorDrawer while PlaygroundPage stays mounted -> instant sync, zero CustomEvent.
    dispatchSpy.mockClear();
    fireEvent.click(within(drawer).getByTestId("smart-skill-chip"));
    expect(screen.queryAllByTestId("smart-skill-chip")).toHaveLength(0);
    expect(window.localStorage.getItem("knowstar.smartSkillMode")).toBe("false");

    // Toggle on in PlaygroundPage while TutorDrawer stays open -> instant sync, zero CustomEvent.
    const composer = screen.getByPlaceholderText(/Ask something|输入问题/);
    fireEvent.change(composer, { target: { value: "/smart" } });
    fireEvent.click(await screen.findByTestId("smart-skill-toggle"));
    expect(screen.getAllByTestId("smart-skill-chip")).toHaveLength(2);
    expect(within(drawer).getByTestId("smart-skill-chip")).toBeVisible();
    expect(window.localStorage.getItem("knowstar.smartSkillMode")).toBe("true");
    expect(
      dispatchSpy.mock.calls.some(
        ([ev]) => ev instanceof CustomEvent && ev.type === "knowstar:smart-skill-mode",
      ),
    ).toBe(false);

    // Launching & completing specialized agent invalidates questions, planSchedule, homeDashboardSummary, agentMemories
    invalidateSpy.mockClear();
    fireEvent.click(screen.getByTestId("playground-coach-socratic-coach"));
    expect(await screen.findByTestId("agent-completed-banner")).toBeInTheDocument();

    const invalidatedRoots = invalidateSpy.mock.calls.map(
      ([arg]) => (arg as { queryKey?: unknown[] })?.queryKey?.[0],
    );
    expect(invalidatedRoots).toEqual(
      expect.arrayContaining([
        "knowledgeGraph",
        "knowledgePoints",
        "mistakes",
        "questions",
        "flashcards",
        "reviewDueCards",
        "prereqCheck",
        "todayTasks",
        "planSchedule",
        "homeDashboardSummary",
        "agentMemories",
      ]),
    );
  });
});
