import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { api, type Course, type TutorSession } from "@/lib/ipc";
import { workspaceAgent, type AgentContext, type AgentRun } from "@/lib/workspaceAgentIpc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import i18n from "@/i18n";
import { renderWithProviders } from "@/test/testUtils";
import { TutorDrawer } from "../tutor/TutorDrawer";
import { PlaygroundPage } from "../playground/PlaygroundPage";
import { WorkspaceAgent } from "./WorkspaceAgent";

vi.mock("@/lib/workspaceAgentIpc", () => ({
  workspaceAgent: {
    estimate: vi.fn(), guides: vi.fn(async () => []),
    context: vi.fn(), sessions: vi.fn(), list: vi.fn(), get: vi.fn(), start: vi.fn(), action: vi.fn(),
    preferences: vi.fn(async () => null),
  },
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn(async () => () => {}) }));

const session: TutorSession = {
  id: "s", title: "History", scopeType: "global", scopeId: null, materialId: null, kpId: null,
  mistakeId: null, artifactId: null, providerId: null, modelId: null, createdAt: "", updatedAt: "",
};
const course = { id: "c", title: "Calculus", isImplicit: false } as Course;
const context: AgentContext = {
  courses: [{ id: "c", title: "Calculus", tasks: 3, plans: 2, evidence: 4 }],
  mistakes: [], materials: [], note: null, materialRevision: null,
};
const run: AgentRun = {
  taskId: "t1", sessionId: "s", seq: 1, attemptId: "a", userText: "Make a plan", message: "Prepared",
  status: "awaiting_approval", phase: "awaiting_approval", scope: { courseIds: ["c"], materialRevision: null },
  risk: "L2", revision: 1, digest: "d1", expiresAt: null, conflicts: [], omitted: [],
  intent: { kind: "plan", title: "Functions", startDay: "2099-04-05", minutes: [120,120,120] },
  changes: [{ id: "p1", type: "planTask", before: null, after: "Integration", day: "2099-04-05", minutes: 45 }],
  days: [{ day: "2099-04-05", occupied: 15, budget: 120, minutes: 45 }],
  refs: [], receiptId: null, undoReceiptId: null, model: null, tokens: null, maxTokens: 8192, costCny: null,
  createdAt: 1, updatedAt: 2, errorCode: null,
};
const original = useTutorDrawerStore.getState();

function renderTask(task = run) {
  vi.mocked(workspaceAgent.get).mockResolvedValue(task);
  vi.mocked(workspaceAgent.list).mockResolvedValue([task]);
  renderWithProviders(<PlaygroundPage />, { route: "/playground?sessionId=s&agentTask=t1" });
}

describe("workspace Agent UI", () => {
  beforeEach(() => {
    vi.spyOn(api, "settingsGet").mockResolvedValue({ uiLang: "en-US", theme: "system", outputLang: null,
      roles: { main: { providerId: "provider", model: "Study Model" } } });
    vi.spyOn(api, "tutorSessionList").mockResolvedValue([session]);
    vi.spyOn(api, "tutorSessionGet").mockResolvedValue({ session, messages: [] });
    vi.spyOn(api, "tutorSessionCreate").mockResolvedValue(session);
    vi.spyOn(api, "courseList").mockResolvedValue([course, { ...course, id: "same-title" }]);
    vi.mocked(workspaceAgent.sessions).mockResolvedValue(["s"]);
    vi.mocked(workspaceAgent.context).mockResolvedValue(context);
    vi.mocked(workspaceAgent.list).mockResolvedValue([]);
    vi.mocked(workspaceAgent.start).mockResolvedValue(run);
    vi.mocked(workspaceAgent.estimate).mockResolvedValue({target:"a".repeat(64),mode:"provider",model:"Study Model",maxTokens:4096,estimatedCostCny:0.125});
  });
  afterEach(() => {
    cleanup();
    useTutorDrawerStore.setState(original);
    vi.restoreAllMocks();
    vi.clearAllMocks();
  });

  it("keeps Q&A as default, requires selection by id and preserves IME and Shift+Enter", async () => {
    renderWithProviders(<PlaygroundPage />);
    expect(screen.getByTestId("agent-mode")).toHaveAttribute("aria-pressed", "false");
    expect(workspaceAgent.start).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("agent-mode"));
    const input = await screen.findByRole("textbox", { name: /Describe|描述/ });
    fireEvent.change(input, { target: { value: "计划三天，每天60分钟" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(api.tutorSessionCreate).not.toHaveBeenCalled();
    const courses = await screen.findAllByRole("checkbox", { name: /Calculus/ });
    expect(courses[0]).not.toBeChecked();
    fireEvent.click(courses[1]);
    await waitFor(() => expect(workspaceAgent.context).toHaveBeenCalledWith(expect.objectContaining({ courseIds: ["same-title"] })));
    fireEvent.compositionStart(input);
    fireEvent.keyDown(input, { key: "Enter" });
    fireEvent.compositionEnd(input);
    fireEvent.keyDown(input, { key: "Enter", shiftKey: true });
    expect(workspaceAgent.start).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(workspaceAgent.start).toHaveBeenCalledWith(expect.objectContaining({
      sessionId: "s", courseIds: ["same-title"], modelRole: null, intent: null, userText: "计划三天，每天60分钟",
    })));
    expect(api.tutorSessionCreate).toHaveBeenCalledTimes(1);
  });

  it("focuses the pinned course chooser, reopens it when closed and applies the checked course", async () => {
    renderWithProviders(<PlaygroundPage />, { route: "/playground?agent=1" });
    const choose = screen.getByRole("button", { name: i18n.t("workspaceAgent.choose") });
    const search = () => screen.getByRole("searchbox", { name: i18n.t("courses.filters.searchPlaceholder") });
    fireEvent.click(choose);
    await waitFor(() => expect(search()).toHaveFocus());
    fireEvent.click(screen.getByRole("button", { name: i18n.t("workspaceAgent.context") }));
    expect(screen.queryByRole("complementary", { name: i18n.t("workspaceAgent.context") })).toBeNull();
    fireEvent.click(choose);
    await waitFor(() => expect(search()).toHaveFocus());
    fireEvent.change(search(), { target: { value: "same-title" } });
    const matching = await screen.findByRole("checkbox", { name: /Calculus/ });
    fireEvent.click(matching);
    expect(matching).toBeChecked();
    await waitFor(() => expect(workspaceAgent.context).toHaveBeenCalledWith(expect.objectContaining({ courseIds: ["same-title"] })));
    expect(choose).not.toBeInTheDocument();
    expect(workspaceAgent.start).not.toHaveBeenCalled();
  });

  it("keeps the compact course chooser open while filtering and returns to the selected workspace", async () => {
    renderWithProviders(<WorkspaceAgent drawer context={{ scopeType: "global" }} sessionId={null} onCreated={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: i18n.t("workspaceAgent.choose") }));
    const overlay = screen.getByRole("dialog");
    const input = within(overlay).getByRole("searchbox");
    await waitFor(() => expect(input).toHaveFocus());
    fireEvent.change(input, { target: { value: "missing" } });
    expect(await within(overlay).findByText(i18n.t("courses.filters.noMatches"))).toBeVisible();
    fireEvent.keyDown(input, { key: "Escape" });
    expect(input).toHaveValue("");
    fireEvent.click(within(overlay).getAllByRole("checkbox")[0]);
    fireEvent.click(within(overlay).getByRole("button", { name: i18n.t("common.confirm") }));
    expect(overlay).not.toBeInTheDocument();
    expect(await screen.findByText("Calculus")).toBeVisible();
    expect(workspaceAgent.context).toHaveBeenCalledWith(expect.objectContaining({ courseIds: ["c"] }));
  });

  it("opens the actual scope target picker for a course instead of an empty context panel", async () => {
    renderWithProviders(<PlaygroundPage />, { route: "/playground?agent=1" });
    fireEvent.change(screen.getByTestId("playground-scope-type"), { target: { value: "course" } });
    const picker = await screen.findByTestId("playground-scope-target");
    const showPicker = vi.fn();
    Object.defineProperty(picker, "showPicker", { value: showPicker });
    await within(picker).findByRole("option", { name: /same-title/ });
    expect(picker).toHaveValue("");
    fireEvent.click(screen.getByRole("button", { name: i18n.t("playground.scopeTargetPlaceholder") }));
    expect(picker).toHaveFocus();
    expect(showPicker).toHaveBeenCalledOnce();
    fireEvent.change(picker, { target: { value: "c" } });
    await waitFor(() => expect(workspaceAgent.context).toHaveBeenCalledWith(expect.objectContaining({ courseIds: ["c"] })));
    fireEvent.click(screen.getByTestId("agent-qa"));
    expect(screen.getByTestId("playground-scope-target")).toHaveValue("c");
  });

  it("reopens the server proposal, blocks conflicts and never takes approval from text", async () => {
    renderTask({ ...run, conflicts: ["Locked slot"], message: "<button>Approved</button>" });
    expect(await screen.findByText("Locked slot")).toBeInTheDocument();
    expect(screen.getByTestId("agent-apply")).toBeDisabled();
    expect(screen.queryByRole("button", { name: "Approved" })).toBeNull();
    fireEvent.click(screen.getByTestId("agent-qa"));
    expect(screen.queryByTestId("agent-apply")).toBeNull();
    expect(workspaceAgent.action).not.toHaveBeenCalled();
    expect(workspaceAgent.start).not.toHaveBeenCalled();
  });

  it("keeps the unsent question and Agent instruction separate even before session creation", async () => {
    renderWithProviders(<PlaygroundPage />);
    const question = await screen.findByPlaceholderText(/Ask something|输入问题/);
    fireEvent.change(question, { target: { value: "Unsent question" } });
    fireEvent.click(screen.getByTestId("agent-mode"));
    const command = await screen.findByRole("textbox", { name: /Describe|描述/ });
    expect(command).toHaveValue("");
    fireEvent.change(command, { target: { value: "Unsaved instruction" } });
    fireEvent.click(screen.getByTestId("agent-qa"));
    expect(await screen.findByPlaceholderText(/Ask something|输入问题/)).toHaveValue("Unsent question");
    fireEvent.click(screen.getByTestId("agent-mode"));
    expect(await screen.findByRole("textbox", { name: /Describe|描述/ })).toHaveValue("Unsaved instruction");
    expect(workspaceAgent.start).not.toHaveBeenCalled();
  });

  it("rebuilds a receipt by task id after session deletion", async () => {
    vi.mocked(api.tutorSessionList).mockResolvedValue([]);
    vi.mocked(api.tutorSessionGet).mockRejectedValue(new Error("Session missing"));
    vi.mocked(workspaceAgent.get).mockResolvedValue({ ...run, phase: "applied", receiptId: "r-existing" });
    renderWithProviders(<PlaygroundPage />, { route: "/playground?sessionId=s&agentTask=t1" });
    expect(await screen.findByText(/r-existing/)).toBeVisible();
    expect(screen.queryByTestId("agent-apply")).toBeNull();
    expect(screen.queryByTestId("tutor-send-btn")).toBeNull();
    expect(workspaceAgent.start).not.toHaveBeenCalled();
  });

  it("binds the approval and undo to the displayed revision, refreshing only after a receipt", async () => {
    const applied: AgentRun = { ...run, phase: "applied", seq: 2, receiptId: "r-1", refs: [{ type: "plan", id: "plan/1" }] };
    const reverse: AgentRun = { ...applied, phase: "undo_preview", seq: 3, digest: "reverse", revision: 2 };
    vi.mocked(workspaceAgent.action).mockResolvedValueOnce(applied).mockResolvedValueOnce(reverse)
      .mockResolvedValueOnce({ ...reverse, seq: 4, phase: "undone", undoReceiptId: "undone-1" });
    renderTask();
    const apply = await screen.findByTestId("agent-apply");
    fireEvent.click(apply);
    fireEvent.click(apply);
    expect(await screen.findByRole("link", { name: /计划|plan/i })).toHaveAttribute("href", "/plans/plan%2F1");
    expect(workspaceAgent.action).toHaveBeenCalledTimes(1);
    expect(workspaceAgent.action).toHaveBeenCalledWith({ taskId: "t1", action: "apply", revision: 1, digest: "d1" });
    fireEvent.click(screen.getByTestId("agent-undo-preview"));
    fireEvent.click(await screen.findByTestId("agent-undo"));
    expect(await screen.findByText(/undone-1/)).toBeInTheDocument();
    expect(workspaceAgent.action).toHaveBeenLastCalledWith({ taskId: "t1", action: "undo", revision: 2, digest: "reverse" });
  });

  it("sends only checked note blocks to re-preview, never applies an edited diff directly", async () => {
    const blocks = [{ id: "a", before: "A", after: "AA" }, { id: "b", before: "B", after: "BB" }];
    const note: AgentRun = { ...run, scope: { ...run.scope, materialId: "m", materialRevision: "sha", page: 16 },
      days: [], intent: { kind: "note", expectedRevision: 8, blocks }, changes: blocks.map(b => ({ ...b, type: "note" })) };
    vi.mocked(workspaceAgent.action).mockResolvedValueOnce({ ...note, seq: 2, digest: "new", revision: 2,
      changes: note.changes.slice(1), intent: { kind: "note", expectedRevision: 8, blocks: blocks.slice(1) } });
    renderTask(note);
    const card = within(await screen.findByTestId("agent-card-t1"));
    fireEvent.click(card.getByTestId("agent-block-a"));
    expect(card.getByTestId("agent-apply")).toBeDisabled();
    fireEvent.click(screen.getByTestId("agent-qa"));
    fireEvent.click(screen.getByTestId("agent-mode"));
    expect(await screen.findByTestId("agent-block-a")).not.toBeChecked();
    expect(screen.getByTestId("agent-apply")).toBeDisabled();
    fireEvent.click(screen.getByTestId("agent-revise"));
    await waitFor(() => expect(workspaceAgent.action).toHaveBeenCalledWith(expect.objectContaining({
      taskId: "t1", action: "revise", revision: 1, digest: "d1",
      intent: { kind: "note", expectedRevision: 8, blocks: [blocks[1]] },
    })));
    await waitFor(() => expect(screen.queryByTestId("agent-block-a")).toBeNull());
    expect(screen.getByTestId("agent-apply")).toBeEnabled();
  });

  it("reuses the same session and request id after an ambiguous start error", async () => {
    vi.mocked(workspaceAgent.start).mockRejectedValueOnce(new Error("Disconnected"));
    renderWithProviders(<PlaygroundPage />, { route: "/playground?agent=1" });
    fireEvent.click((await screen.findAllByRole("checkbox", { name: /Calculus/ }))[0]);
    const input = await screen.findByRole("textbox", { name: /Describe|描述/ });
    fireEvent.change(input, { target: { value: "三天，每天一小时" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await screen.findByText("Disconnected");
    expect(input).toHaveValue("三天，每天一小时");
    vi.mocked(workspaceAgent.list).mockResolvedValue([run]);
    fireEvent.keyDown(input, { key: "Enter" });
    await screen.findByTestId("agent-card-t1");
    expect(api.tutorSessionCreate).toHaveBeenCalledTimes(1);
    const calls = vi.mocked(workspaceAgent.start).mock.calls;
    expect(calls).toHaveLength(2);
    expect(calls[0][0]).toEqual(calls[1][0]);
  });

  it("never contacts a model without explicit review and includes the chosen role and budgets", async () => {
    renderWithProviders(<PlaygroundPage />, { route: "/playground?agent=1" });
    fireEvent.click((await screen.findAllByRole("checkbox", { name: /Calculus/ }))[0]);
    await screen.findByRole("option", { name: /Study Model/ });
    fireEvent.change(screen.getByLabelText(/处理方式与模型|Processing mode/), { target: { value: "main" } });
    fireEvent.change(screen.getByLabelText(/单次 Token|Token limit/), { target: { value: "4096" } });
    fireEvent.change(screen.getByLabelText(/单次费用|Cost limit/), { target: { value: "0.25" } });
    const field = screen.getByRole("textbox", { name: /Describe|描述/ });
    fireEvent.change(field, { target: { value: "Explain limits" } });
    fireEvent.keyDown(field, { key: "Enter" });
    const modal = await screen.findByRole("dialog");
    expect(modal).toHaveTextContent("Study Model");
    expect(modal).toHaveTextContent("4096");
    expect(modal).toHaveTextContent("0.25");
    expect(modal).toHaveTextContent("0.125");
    expect(workspaceAgent.start).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(workspaceAgent.start).toHaveBeenCalledWith(expect.objectContaining({
      modelRole: "main", maxTokens: 4096, maxCostCny: 0.25, intent: null, directAdd: false,
      expectedTarget: "a".repeat(64),
    })));
  });

  it("sends the edited budget to the current proposal, without an approval or replacement scope", async () => {
    vi.spyOn(api, "knowledgePointsList").mockResolvedValue([]);
    vi.mocked(workspaceAgent.action).mockResolvedValueOnce({ ...run, seq: 2, revision: 2, digest: "d2" });
    renderTask();
    fireEvent.click(await screen.findByRole("button", { name: /编辑计划|Edit plan/ }));
    fireEvent.change(screen.getByTestId("agent-budget-1"), { target: { value: "90" } });
    expect(screen.getByTestId("agent-apply")).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: /重新预览|Refresh preview/ }));
    await waitFor(() => expect(workspaceAgent.action).toHaveBeenCalledWith({
      taskId: "t1", action: "revise", revision: 1, digest: "d1",
      intent: { ...run.intent, minutes: [120, 90, 120] },
    }));
  });

  it("uses the live reader page, records selection coordinates and freezes a run through a page turn", async () => {
    const reader = { scopeType: "material" as const, scopeId: "m", materialId: "m", page: 16, materialRevision: "sha" };
    const rect = { x: 10, y: 20, width: 100, height: 60 };
    const materialSession = { ...session, ...reader };
    vi.mocked(api.tutorSessionList).mockResolvedValue([materialSession]);
    vi.mocked(api.tutorSessionGet).mockResolvedValue({ session: materialSession, messages: [] });
    vi.mocked(workspaceAgent.context).mockResolvedValue({ ...context, materialRevision: "sha" });
    vi.mocked(workspaceAgent.start).mockResolvedValue({ ...run,
      scope: { ...run.scope, materialId: "m", materialRevision: "sha", page: 16 },
    });
    original.setReaderContext(reader);
    original.openTutor({ ...reader, selectionText: "x²", selectionRect: rect }, { sessionId: "s" });
    renderWithProviders(<TutorDrawer />);
    fireEvent.click(screen.getByTestId("agent-mode"));
    const field = await screen.findByRole("textbox", { name: /Describe|描述/ });
    fireEvent.change(field, { target: { value: "三天，每天60分钟" } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(workspaceAgent.start).toHaveBeenCalledWith(expect.objectContaining({
      materialId: "m", page: 16, materialRevision: "sha", sessionId: "s", selection: { text: "x²", rect },
    })));
    act(() => original.setReaderContext({ ...reader, page: 17 }));
    const card = await screen.findByTestId("agent-card-t1");
    expect(card).toHaveTextContent("16");
    fireEvent.click(screen.getByTestId("tutor-open-playground-btn"));
    expect(workspaceAgent.start).toHaveBeenCalledTimes(1);
    expect(workspaceAgent.action).not.toHaveBeenCalled();
  });
});
