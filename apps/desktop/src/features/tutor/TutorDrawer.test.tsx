import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { Route, useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  api,
  type AppSettings,
  type ResolvedChunk,
  type TutorSession,
} from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { TutorDrawer } from "./TutorDrawer";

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
    vi.restoreAllMocks();
    eventHandlers.clear();
    useTutorDrawerStore.setState({
      isOpen: false,
      selectedSessionId: null,
      draftPrompt: "",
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
});
