import { QueryClient } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route } from "react-router";
import { api } from "@/lib/ipc";
import { decodePlanState, type PlanState } from "@/lib/reviewIpc";
import planFixture from "@/lib/review-fixtures/plan.json";
import type {
  ArtifactDetail,
  ArtifactSummary,
  Course,
  KnowledgePointView,
  Material,
  QuestionView,
  SearchHit,
  StudyPlan,
  StudyPlanInput,
} from "@/lib/ipc";
import { PracticePanel } from "@/features/practice/PracticePanel";
import { PreviewPanel } from "@/features/preview/PreviewPanel";
import { renderWithProviders } from "@/test/testUtils";
import { PlanDetailPage } from "./PlanDetailPage";
import { PlansPage } from "./PlansPage";

const SAMPLE_COURSES: Course[] = [
  {
    id: "c1",
    title: "Calculus",
    description: null,
    isImplicit: false,
    materialCount: 1,
    createdAt: 1000,
    updatedAt: 1000,
  },
  {
    id: "c2",
    title: "Linear Algebra",
    description: null,
    isImplicit: false,
    materialCount: 1,
    createdAt: 1000,
    updatedAt: 1000,
  },
];

const SAMPLE_MATERIALS: Material[] = [
  {
    id: "m1",
    courseId: "c1",
    kind: "pdf",
    title: "Integrals.pdf",
    filePath: "/docs/int.pdf",
    sha256: "h1",
    pageCount: 20,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1000,
    updatedAt: 1000,
  },
  {
    id: "m2",
    courseId: "c2",
    kind: "pptx",
    title: "Eigenvalues.pptx",
    filePath: "/docs/eig.pptx",
    sha256: "h2",
    pageCount: 12,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1000,
    updatedAt: 1000,
  },
  {
    id: "m3",
    courseId: "c_implicit",
    kind: "md",
    title: "FormulaSheet.md",
    filePath: "/docs/form.md",
    sha256: "h3",
    pageCount: 2,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1000,
    updatedAt: 1000,
  },
];

const id = (name: string) => screen.getByTestId(name);
const click = (name: string) => fireEvent.click(id(name));
const change = (name: string, value: string) => fireEvent.change(id(name), { target: { value } });

function budget(initial = decodePlanState(planFixture), page = "schedule") {
  const courses = ["digital", "signal", "english"].map((id) => ({
    ...SAMPLE_COURSES[0],
    id,
    title: id.toUpperCase(),
  }));
  const materials = courses.map((course, i) => ({
    ...SAMPLE_MATERIALS[i],
    courseId: course.id,
  }));
  const plan: StudyPlan = {
    id: "term",
    title: "Old plan",
    goal: "Original notes",
    deadline: null,
    courseId: null,
    materialIds: materials.map((m) => m.id),
    createdAt: 1,
    updatedAt: 2,
  };
  vi.spyOn(api, "courseList").mockResolvedValue([...courses, ...SAMPLE_COURSES]);
  vi.spyOn(api, "materialList").mockResolvedValue(materials);
  vi.spyOn(api, "planList").mockResolvedValue([plan]);
  vi.spyOn(api, "planDailyTasksList").mockResolvedValue([]);
  const read = vi.spyOn(api, "reviewPlanState").mockResolvedValue(initial);
  const preview = vi
    .spyOn(api, "reviewPlanPreview")
    .mockImplementation(async (draft) =>
      decodePlanState({ ...planFixture, draft, digest: "preview-only" }),
    );
  const apply = vi.spyOn(api, "reviewPlanApply");
  const save = vi.spyOn(api, "planUpsert");
  const old = vi.spyOn(api, "planGenerateSchedule");
  const view =
    page === "schedule"
      ? renderWithProviders(<PlanDetailPage />, {
          route: "/plans/term?tab=schedule",
          path: "/plans/:planId",
        })
      : renderWithProviders(<PlansPage />, { route: "/plans", path: "/plans" });
  return { read, preview, apply, old, save, view };
}

describe("PlansPage & PlanDetailPage", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
    window.localStorage.removeItem("knowstar.uiStyle.v1");
  });

  it("retries failed requests and offers a way back when a plan no longer exists", async () => {
    let failed = false;
    mockIPC((cmd) => {
      if (cmd === "plan_list" && !failed) {
        failed = true;
        throw new Error("read failed");
      }
      return [];
    });
    renderWithProviders(<PlanDetailPage />, { route: "/plans/gone", path: "/plans/:planId" });
    expect(await screen.findByRole("alert")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "重试" }));
    expect(await screen.findByRole("heading", { level: 1, name: "找不到该学习计划" })).toBeVisible();
    expect(screen.getByRole("link", { name: "返回计划列表" })).toHaveAttribute("href", "/plans");
  });

  it("starts a cross-course budget on an existing plan with no goals, without writing the old form", async () => {
    const empty = decodePlanState({
      ...planFixture,
      tasks: [],
      dayAllocations: [],
      omitted: [],
      modes: [],
      draft: { version: planFixture.version, courses: [], days: [], moves: [] },
    });
    const { read, preview, apply, save } = budget(empty, "edit");
    fireEvent.click(await screen.findByRole("button", { name: /更多操作/ }));
    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    expect(read).not.toHaveBeenCalled();
    click("budget-open");
    await screen.findByTestId("budget-course-digital");
    expect(read).toHaveBeenCalledWith({ planIds: ["term"], courseIds: [] });
    expect(screen.queryByTestId("budget-course-c1")).toBeNull();
    expect(id("budget-preview")).toBeDisabled();
    for (const course of ["digital", "signal", "english"]) {
      click("budget-course-" + course);
      change("budget-exam-" + course, "2031-01-04");
    }
    change("budget-goal-digital", "highScore");
    change("budget-goal-signal", "pass");
    change("budget-hour-digital", "15:30");
    click("budget-add-day");
    change("budget-day-0", "2031-01-02");
    change("budget-total-0", "360");
    change("budget-minute-0-digital", "180");
    change("budget-minute-0-signal", "120");
    change("budget-minute-0-english", "60");
    click("budget-lock-0-english");
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(preview.mock.calls[0][0]).toMatchObject({
      version: planFixture.version,
      courses: [
        {
          planId: "term",
          courseId: "digital",
          goal: "highScore",
          examDay: "2031-01-04",
          examMinute: 930,
        },
        { planId: "term", courseId: "signal", goal: "pass", examDay: "2031-01-04" },
        { planId: "term", courseId: "english", goal: "coverage", examDay: "2031-01-04" },
      ],
      days: [
        {
          day: "2031-01-02",
          totalMinutes: 360,
          allocations: [
            { courseId: "digital", requestedMinutes: 180, lockedMinutes: null },
            { courseId: "signal", requestedMinutes: 120, lockedMinutes: null },
            { courseId: "english", requestedMinutes: null, lockedMinutes: 60 },
          ],
        },
      ],
    });
    expect(screen.getByLabelText("学习目标（可选）")).toHaveValue("Original notes");
    expect(save).not.toHaveBeenCalled();
    expect(apply).not.toHaveBeenCalled();
  });

  it("compares 150/150/60, accounts for committed work, and ignores an obsolete preview", async () => {
    const initial = decodePlanState(planFixture);
    const allocations = initial.draft.days[0].allocations;
    allocations[0].requestedMinutes = 180;
    allocations[1].requestedMinutes = 120;
    const { preview, apply, old } = budget(initial);
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-lock-0-english");
    expect(id("budget-lock-0-english")).toBeChecked();
    let resolve!: (value: PlanState) => void;
    preview.mockImplementationOnce(
      () =>
        new Promise((done) => {
          resolve = done;
        }),
    );
    click("budget-preview");
    await waitFor(() => expect(preview).toHaveBeenCalledOnce());
    change("budget-minute-0-digital", "150");
    change("budget-minute-0-signal", "150");
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(preview.mock.calls[1][0]).toEqual(planFixture.draft);
    expect(id("budget-remaining-0-digital")).toHaveTextContent("130");
    expect(id("budget-omitted")).toHaveTextContent("20");
    await act(async () =>
      resolve(
        decodePlanState({
          ...planFixture,
          omitted: [],
          conflicts: [
            {
              reason: "locked",
              day: "2031-01-02",
              courseId: null,
              shortfallMinutes: 15,
              occurrenceKeys: [],
            },
          ],
        }),
      ),
    );
    expect(screen.queryByTestId("budget-conflicts")).toBeNull();
    change("budget-goal-signal", "coverage");
    expect(screen.queryByTestId("budget-result")).toBeNull();
    preview.mockImplementationOnce(async (draft) =>
      decodePlanState({
        ...planFixture,
        draft,
        conflicts: [
          {
            reason: "locked",
            day: "2031-01-02",
            courseId: "english",
            shortfallMinutes: 15,
            occurrenceKeys: [],
          },
        ],
      }),
    );
    change("budget-total-0", "45");
    click("budget-preview");
    expect(await screen.findByTestId("budget-conflicts")).toHaveTextContent("15");
    expect(screen.queryByTestId("budget-publish")).toBeNull();
    expect(apply).not.toHaveBeenCalled();
    expect(old).not.toHaveBeenCalled();
  });

  it("requires per-task legacy consent and moves only specific unfinished activities", async () => {
    const task = planFixture.tasks[0];
    const initial = decodePlanState({
      ...planFixture,
      tasks: [
        task,
        { ...task, legacy: true, manual: false, taskId: "old", occurrenceKey: "old-key" },
        {
          ...task,
          completed: true,
          legacy: true,
          taskId: "done",
          occurrenceKey: "done-key",
          completedDay: "2031-01-01",
          completedDayEstimated: true,
        },
      ],
    });
    const { preview } = budget(initial);
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-legacy-old");
    expect(id("budget-legacy-old")).not.toBeChecked();
    expect(id("budget-move-1")).toBeDisabled();
    expect(screen.queryByTestId("budget-move-2")).toBeNull();
    expect(screen.queryByTestId("budget-legacy-done")).toBeNull();
    expect(id("budget-task-2")).toHaveTextContent("2031-01-01");
    click("budget-legacy-old");
    expect(id("budget-move-1")).toBeEnabled();
    click("budget-add-day");
    change("budget-day-1", "2031-01-03");
    change("budget-total-1", "120");
    change("budget-move-0", "2031-01-03");
    change("budget-time-0", "09:15");
    change("budget-duration-0", "25");
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(preview.mock.calls[0][0]).toMatchObject({
      confirmedLegacyTaskIds: ["old"],
      moves: [
        { occurrenceKey: task.occurrenceKey, startMinute: 555, minutes: 25, day: "2031-01-03" },
      ],
    });
    change("budget-time-0", "23:50");
    expect(screen.queryByTestId("budget-result")).toBeNull();
    expect(id("budget-preview")).toBeDisabled();
  });

  it("preserves locked minutes and manual moves across opting out and back in", async () => {
    const { preview } = budget();
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-course-digital");
    click("budget-course-english");
    click("budget-course-digital");
    click("budget-preview");
    await screen.findByTestId("budget-result");
    const selected = preview.mock.calls[0][0];
    expect(selected.courses.map((g) => g.courseId)).toEqual(["signal"]);
    expect(selected.days[0].allocations).toEqual([planFixture.draft.days[0].allocations[1]]);
    expect(selected.moves).toEqual([]);
    click("budget-course-digital");
    click("budget-course-english");
    expect(id("budget-lock-0-english")).toBeChecked();
    expect(id("budget-minute-0-english")).toHaveValue(60);
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(preview.mock.calls[1][0].moves).toEqual(planFixture.draft.moves);
    expect(preview.mock.calls[1][0].courses).toContainEqual(planFixture.draft.courses[0]);
  });

  it("invalidates the preview on drag and rejects duplicate or past days and a mismatched response", async () => {
    const { preview } = budget();
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-add-day");
    click("budget-add-day");
    change("budget-total-1", "60");
    change("budget-day-1", "2000-01-01");
    expect(id("budget-preview")).toBeDisabled();
    change("budget-day-1", "2031-01-02");
    expect(id("budget-preview")).toBeDisabled();
    change("budget-day-1", "2031-01-03");
    click("budget-preview");
    await screen.findByTestId("budget-result");
    fireEvent.dragStart(id("budget-task-0"), { dataTransfer: { setData: vi.fn() } });
    fireEvent.drop(id("budget-day-1"));
    expect(screen.queryByTestId("budget-result")).toBeNull();
    expect(id("budget-move-0")).toHaveValue("2031-01-03");
    preview.mockResolvedValueOnce(decodePlanState(planFixture));
    click("budget-preview");
    expect(await screen.findByRole("alert")).toHaveTextContent("草稿");
    expect(screen.queryByTestId("budget-result")).toBeNull();
  });

  it("uses cached names and neutral fallbacks instead of exposing internal references", async () => {
    const hidden = "421cc444-cb2a-4d99-b1d2-a8ba18e926ca";
    const point = "98885bd7-81d7-4838-956c-115d8a13e5b7";
    const key = JSON.stringify(["v1", "digital", "review", point, "1"]);
    const task = {
      ...planFixture.tasks[0],
      kpId: point,
      occurrenceKey: key,
      planIds: ["term", hidden],
    };
    const initial = decodePlanState({
      ...planFixture,
      draft: {
        ...planFixture.draft,
        moves: [],
        courses: planFixture.draft.courses.map((g) => ({ ...g, focusKpIds: [hidden] })),
      },
      tasks: [task],
      omitted: [{ courseId: "digital", kpId: point, minutes: 12, reason: "capacity" }],
    });
    const { view, preview } = budget(initial);
    vi.mocked(api.planDailyTasksList).mockResolvedValue([
      {
        id: "daily-row",
        planId: "term",
        courseId: "digital",
        kpId: point,
        kpTitle: "Karnaugh map",
        stage: "review",
        title: "Map revision",
        occurrenceKey: key,
        scheduledDate: "2031-01-02",
        ord: 0,
        completed: false,
        createdAt: 1,
        updatedAt: 1,
      },
    ]);
    const topics = vi.spyOn(api, "knowledgePointsList");
    preview.mockImplementationOnce(async (draft) =>
      decodePlanState({
        ...initial,
        draft,
        conflicts: [
          {
            day: "2031-01-02",
            courseId: hidden,
            reason: "manual",
            shortfallMinutes: 7,
            occurrenceKeys: [key, hidden],
          },
        ],
      }),
    );
    await screen.findByTestId("schedule-task-daily-row");
    click("budget-open");
    const item = await screen.findByTestId("budget-task-0");
    expect(item).toHaveTextContent("Old plan");
    expect(item).toHaveTextContent("Map revision");
    expect(item).toHaveTextContent("Karnaugh map");
    click("budget-preview");
    const conflicts = await screen.findByTestId("budget-conflicts");
    expect(conflicts).toHaveTextContent("Map revision");
    expect(id("budget-omitted")).toHaveTextContent("Karnaugh map");
    for (const term of [hidden, point, key]) expect(view.container.textContent).not.toContain(term);
    expect(topics).not.toHaveBeenCalled();
  });

  it("explains that changing or skipping a study date preserves published work", async () => {
    const { preview, apply } = budget(
      decodePlanState({ ...planFixture, draft: { ...planFixture.draft, moves: [] } }),
    );
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-day-0");
    expect(screen.getByText(/更改学习日期或跳过当天/)).toHaveTextContent(
      "原日期已发布的预算和任务仍会保留",
    );
    click("budget-add-day");
    change("budget-day-1", "2031-01-03");
    change("budget-total-1", "120");
    fireEvent.click(screen.getAllByRole("button", { name: "本次不调整当天" })[0]);
    change("budget-day-0", "2031-01-01");
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(preview.mock.calls[0][0].days.map((day) => day.day)).toEqual(["2031-01-01"]);
    expect(apply).not.toHaveBeenCalled();
  });

  const otherTask = { ...planFixture.tasks[0], planIds: ["other"], occurrenceKey: "other-key" };
  const sharedState = (version: string) =>
    decodePlanState({
      ...planFixture,
      version,
      tasks: [...planFixture.tasks, otherTask],
      draft: {
        ...planFixture.draft,
        version,
        moves: [
          ...planFixture.draft.moves,
          { ...planFixture.draft.moves[0], occurrenceKey: otherTask.occurrenceKey },
        ],
      },
    });

  it("keeps shared tasks editable but excludes other plans' moves on load and reset", async () => {
    const { preview } = budget(sharedState(planFixture.version));
    fireEvent.click(await screen.findByTestId("budget-open"));
    expect(await screen.findByTestId("budget-move-0")).toBeEnabled();
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(preview.mock.calls[0][0].moves).toEqual(planFixture.draft.moves);
    change("budget-duration-0", "32");
    click("budget-reset");
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(preview.mock.calls[1][0].moves).toEqual(planFixture.draft.moves);
    expect(screen.queryByTestId("budget-move-1")).toBeNull();
  });

  it("does not offer other plans' same-course activities for moves after preview", async () => {
    const { preview } = budget();
    preview.mockImplementationOnce(async (draft) =>
      decodePlanState({ ...planFixture, draft, tasks: [...planFixture.tasks, otherTask] }),
    );
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-preview");
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(id("budget-move-0")).toBeEnabled();
    expect(screen.queryByTestId("budget-move-1")).toBeNull();
  });

  it("does not send other plans' moves back after publishing and rereading the plan", async () => {
    const { read, preview, apply } = budget();
    const saved = sharedState("published");
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-preview");
    click("budget-preview");
    await screen.findByTestId("budget-publish");
    apply.mockResolvedValueOnce(saved);
    read.mockResolvedValue(saved);
    click("budget-publish");
    await screen.findByTestId("budget-published");
    await waitFor(() => expect(id("budget-preview")).toBeEnabled());
    preview.mockImplementationOnce(async (draft) => decodePlanState({ ...saved, draft }));
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(preview.mock.calls[1][0].moves).toEqual(planFixture.draft.moves);
    expect(id("budget-move-0")).toBeEnabled();
    expect(screen.queryByTestId("budget-move-1")).toBeNull();
  });

  it("publishes the visible draft and digest once, then refreshes all plan and home readers", async () => {
    const invalidate = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    const { read, preview, apply, old } = budget();
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-preview");
    expect(screen.queryByTestId("budget-publish")).toBeNull();
    click("budget-preview");
    await screen.findByTestId("budget-publish");
    click("budget-lock-0-english");
    expect(screen.queryByTestId("budget-publish")).toBeNull();
    click("budget-preview");
    await screen.findByTestId("budget-publish");
    const draft = preview.mock.calls[1][0];
    const updated = decodePlanState({
      ...planFixture,
      version: "state-2",
      draft: { ...draft, version: "state-2" },
    });
    let done!: (result: PlanState) => void;
    apply.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          done = resolve;
        }),
    );
    read.mockResolvedValue(updated);
    click("budget-publish");
    expect(id("budget-goal-digital")).toBeDisabled();
    expect(id("budget-open")).toBeDisabled();
    expect(id("plan-generate-schedule-btn")).toBeDisabled();
    expect(screen.queryByTestId("budget-published")).toBeNull();
    click("budget-publish");
    await waitFor(() => expect(apply).toHaveBeenCalledOnce());
    expect(apply).toHaveBeenCalledWith({ draft, digest: "preview-only" });
    await act(async () => done(updated));
    await screen.findByTestId("budget-published");
    await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
    expect(id("budget-lock-0-english")).not.toBeChecked();
    expect(screen.queryByTestId("budget-publish")).toBeNull();
    for (const key of ["planSchedule", "todayTasks", "homeDashboardSummary", "reviewPlanState"]) {
      expect(invalidate).toHaveBeenCalledWith({ queryKey: [key] });
    }
    expect(old).not.toHaveBeenCalled();
  });

  it("holds the draft after an apply conflict or unconfirmed reply and refreshes stale inputs", async () => {
    const { read, apply } = budget();
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-preview");
    change("budget-total-0", "390");
    apply
      .mockImplementationOnce(async ({ draft }) =>
        decodePlanState({
          ...planFixture,
          draft,
          conflicts: [
            {
              day: "2031-01-02",
              courseId: "digital",
              reason: "manual",
              shortfallMinutes: 12,
              occurrenceKeys: [],
            },
          ],
        }),
      )
      .mockResolvedValueOnce(decodePlanState(planFixture))
      .mockRejectedValueOnce({ code: "review_request_conflict", message: "stale snapshot" });
    click("budget-preview");
    fireEvent.click(await screen.findByTestId("budget-publish"));
    expect(await screen.findByTestId("budget-conflicts")).toHaveTextContent("12");
    expect(screen.queryByTestId("budget-publish")).toBeNull();
    expect(id("budget-total-0")).toHaveValue(390);
    click("budget-preview");
    fireEvent.click(await screen.findByTestId("budget-publish"));
    await screen.findByRole("alert");
    expect(screen.queryByTestId("budget-published")).toBeNull();
    expect(screen.queryByTestId("budget-publish")).toBeNull();
    expect(id("budget-total-0")).toHaveValue(390);
    read.mockResolvedValue(
      decodePlanState({
        ...planFixture,
        version: "state-3",
        draft: { ...planFixture.draft, version: "state-3" },
      }),
    );
    click("budget-preview");
    fireEvent.click(await screen.findByTestId("budget-publish"));
    await waitFor(() => expect(id("budget-preview")).toBeDisabled());
    expect(screen.queryByTestId("budget-published")).toBeNull();
    expect(id("budget-total-0")).toHaveValue(390);
    await waitFor(() => expect(id("budget-reset")).toBeEnabled());
    click("budget-reset");
    expect(id("budget-total-0")).toHaveValue(360);
    expect(apply).toHaveBeenCalledTimes(3);
  });

  it("opens the budget editor if the old generator reports managed courses", async () => {
    const { old, read, apply } = budget();
    old.mockRejectedValueOnce({ code: "review_request_conflict", message: "managed" });
    fireEvent.click(await screen.findByTestId("plan-generate-schedule-btn"));
    await screen.findByTestId("budget-preview");
    expect(read).toHaveBeenCalledOnce();
    expect(apply).not.toHaveBeenCalled();
    expect(id("plan-generate-schedule-btn")).toBeDisabled();
  });

  it("drops legacy consent if its original day is removed, including the proposed move", async () => {
    const task = { ...planFixture.tasks[0], legacy: true, manual: false, taskId: "old" };
    const { preview } = budget(
      decodePlanState({
        ...planFixture,
        tasks: [task],
        draft: { ...planFixture.draft, moves: [] },
      }),
    );
    fireEvent.click(await screen.findByTestId("budget-open"));
    await screen.findByTestId("budget-legacy-old");
    click("budget-legacy-old");
    click("budget-add-day");
    change("budget-day-1", "2031-01-03");
    change("budget-total-1", "120");
    change("budget-move-0", "2031-01-03");
    change("budget-day-0", "2031-01-01");
    expect(id("budget-legacy-old")).toBeDisabled();
    expect(id("budget-legacy-old")).not.toBeChecked();
    expect(id("budget-move-0")).toBeDisabled();
    click("budget-preview");
    await screen.findByTestId("budget-result");
    expect(preview.mock.calls[0][0]).toMatchObject({ confirmedLegacyTaskIds: [], moves: [] });
  });

  it("uses the physical task id and invalidates a cross-plan occurrence preview after checkoff", async () => {
    const { old, read } = budget();
    const task = {
      id: "physical",
      planId: "term",
      courseId: "digital",
      kpId: "logic",
      stage: "review" as const,
      title: "Logic",
      minutes: 20,
      locked: true,
      occurrenceKey: "same",
      sourcePlanIds: ["term", "daily"],
      scheduledDate: "2031-01-02",
      ord: 0,
      completed: false,
      createdAt: 1,
      updatedAt: 1,
    };
    vi.mocked(api.planDailyTasksList).mockResolvedValue([task]);
    const toggle = vi
      .spyOn(api, "planDailyTaskUpdateStatus")
      .mockImplementation(async (id, completed) => {
        const done = { ...task, id, completed };
        vi.mocked(api.planDailyTasksList).mockResolvedValue([done]);
        read.mockResolvedValue(
          decodePlanState({
            ...planFixture,
            version: "state-2",
            draft: { ...planFixture.draft, version: "state-2" },
          }),
        );
        return done;
      });
    const row = await screen.findByTestId("schedule-task-physical");
    expect(row).toHaveTextContent("20 分钟");
    expect(row).toHaveTextContent("锁定");
    expect(row).toHaveTextContent("2 份计划");
    click("plan-generate-schedule-btn");
    await screen.findByTestId("budget-preview");
    expect(old).not.toHaveBeenCalled();
    click("budget-preview");
    await screen.findByTestId("budget-publish");
    fireEvent.click(row.querySelector("input")!);
    await waitFor(() => expect(row.querySelector("input")).toBeChecked());
    expect(toggle).toHaveBeenCalledWith("physical", true);
    expect(screen.queryByTestId("budget-publish")).toBeNull();
    expect(id("budget-preview")).toBeDisabled();
  });

  it("creates, edits, and deletes study plans with cross-course M:N materials", async () => {
    let plans: StudyPlan[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "plan_list") return [...plans];
      if (cmd === "course_list") return SAMPLE_COURSES;
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      if (cmd === "plan_upsert") {
        const { input } = args as { input: StudyPlanInput };
        const saved: StudyPlan = {
          id: input.id ?? "p1",
          title: input.title,
          goal: input.goal ?? null,
          deadline: input.deadline ?? null,
          courseId: input.courseId ?? null,
          materialIds: input.materialIds,
          createdAt: 1000,
          updatedAt: 2000,
        };
        if (input.id) {
          plans = plans.map((p) => (p.id === input.id ? saved : p));
        } else {
          plans = [...plans, saved];
        }
        return saved;
      }
      if (cmd === "plan_delete") {
        const { id } = args as { id: string };
        plans = plans.filter((p) => p.id !== id);
        return undefined;
      }
      return undefined;
    });

    renderWithProviders(<PlansPage />, { route: "/plans", path: "/plans" });

    await screen.findByText("还没有学习计划");
    fireEvent.click(screen.getByRole("button", { name: /新建学习计划/ }));
    expect(screen.queryByText("还没有学习计划")).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("计划名称"), { target: { value: "Finals Prep" } });
    fireEvent.change(screen.getByLabelText("学习目标（可选）"), { target: { value: "Score 90+" } });

    // Select materials across Calculus, Linear Algebra, and Standalone
    fireEvent.click(screen.getByLabelText(/Integrals\.pdf/));
    fireEvent.click(screen.getByLabelText(/Eigenvalues\.pptx/));
    fireEvent.click(screen.getByLabelText(/FormulaSheet\.md/));

    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await screen.findByText("Finals Prep");
    expect(screen.getByText("3 份资料")).toBeInTheDocument();

    // Edit plan title
    fireEvent.click(screen.getAllByRole("button", { name: /更多操作/ })[0]);
    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    fireEvent.change(screen.getByLabelText("计划名称"), { target: { value: "Finals Prep v2" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText("Finals Prep v2");

    // Delete plan
    fireEvent.click(screen.getAllByRole("button", { name: /更多操作/ })[0]);
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(screen.queryByText("Finals Prep v2")).not.toBeInTheDocument());
  });

  it("renders PlanDetailPage with linked materials and scoped search jump", async () => {
    const plan: StudyPlan = {
      id: "p1",
      title: "Finals Prep",
      goal: "Cover integrals and eigenvalues",
      deadline: Date.parse("2026-12-20T00:00:00Z"),
      courseId: null,
      materialIds: ["m1", "m2"],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const hit: SearchHit = {
      chunkId: "ck_plan",
      materialId: "m2",
      materialTitle: "Eigenvalues.pptx",
      courseId: "c2",
      sectionId: "s_eig",
      sectionTitle: "Characteristic Polynomial",
      pageStart: 7,
      pageEnd: 7,
      bboxJson: null,
      snippet: "det(A - lambda I) = 0",
      score: 0.95,
    };

    mockIPC((cmd) => {
      if (cmd === "plan_list") return [plan];
      if (cmd === "course_list") return SAMPLE_COURSES;
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      if (cmd === "rag_search") return [hit];
      return undefined;
    });

    renderWithProviders(<PlanDetailPage />, {
      route: "/plans/p1",
      path: "/plans/:planId",
      extraRoutes: [
        <Route key="reader" path="/reader/:materialId" element={<div>Plan Hit Reader</div>} />,
      ],
    });

    await screen.findByText("Finals Prep");
    expect(screen.getByText("Integrals.pdf")).toBeInTheDocument();
    expect(screen.getByText("Eigenvalues.pptx")).toBeInTheDocument();
    expect(screen.queryByText("FormulaSheet.md")).not.toBeInTheDocument();

    fireEvent.change(screen.getByPlaceholderText(/输入关键词/), { target: { value: "det" } });
    fireEvent.submit(screen.getByPlaceholderText(/输入关键词/).closest("form")!);
    const hitEl = await screen.findByText("det(A - lambda I) = 0");
    fireEvent.click(hitEl);
    await screen.findByText("Plan Hit Reader");
  });

  it("displays actionError alert when plan_delete fails", async () => {
    mockIPC((cmd) => {
      if (cmd === "plan_list") {
        return [
          {
            id: "p1",
            title: "Finals Prep",
            goal: null,
            deadline: null,
            courseId: null,
            materialIds: [],
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "course_list") return SAMPLE_COURSES;
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      if (cmd === "plan_delete") {
        throw { code: "plan_not_found", message: "delete blocked" };
      }
      return undefined;
    });

    renderWithProviders(<PlansPage />, { route: "/plans", path: "/plans" });
    await screen.findByText("Finals Prep");

    fireEvent.click(screen.getAllByRole("button", { name: /更多操作/ })[0]);
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    const errEl = await screen.findByTestId("plans-action-error");
    expect(errEl).toHaveTextContent("delete blocked");
  });

  it("clears stale deleted courseId on edit so plan_upsert sends null instead of deleted course ID", async () => {
    let savedInput: StudyPlanInput | null = null;
    const validPlan: StudyPlan = {
      id: "p_valid",
      title: "Valid Plan",
      goal: null,
      deadline: null,
      courseId: "c1",
      materialIds: ["m1"],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const stalePlan: StudyPlan = {
      id: "p_stale",
      title: "Orphaned Plan",
      goal: "Survive course deletion",
      deadline: null,
      courseId: "deleted_course_999",
      materialIds: ["m1"],
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd, args) => {
      if (cmd === "plan_list") return [validPlan, stalePlan];
      if (cmd === "course_list") return SAMPLE_COURSES;
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      if (cmd === "plan_upsert") {
        const { input } = args as { input: StudyPlanInput };
        savedInput = input;
        return {
          ...stalePlan,
          title: input.title,
          courseId: input.courseId ?? null,
          updatedAt: 2000,
        };
      }
      return undefined;
    });

    renderWithProviders(<PlansPage />, { route: "/plans", path: "/plans" });
    await screen.findByText("Orphaned Plan");
    // Wait until coursesQuery resolves and populates courseMap (proven by validPlan's course badge)
    await screen.findByText("所属课程：Calculus");

    fireEvent.click(screen.getAllByRole("button", { name: /更多操作/ })[1]);
    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    const courseSelect = screen.getByLabelText("主关联课程（可选）") as HTMLSelectElement;
    expect(courseSelect.value).toBe("");

    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(savedInput).not.toBeNull());
    expect(savedInput!.id).toBe("p_stale");
    expect(savedInput!.courseId).toBeNull();
  });

  it("preserves plan.courseId when clicking Edit before course_list finishes loading", async () => {
    let resolveCourses!: (courses: Course[]) => void;
    let savedInput: StudyPlanInput | null = null;
    const planWithCourse: StudyPlan = {
      id: "p_race_course",
      title: "Slow Course Plan",
      goal: null,
      deadline: null,
      courseId: "c1",
      materialIds: ["m1"],
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd, args) => {
      if (cmd === "plan_list") return [planWithCourse];
      if (cmd === "course_list") {
        return new Promise<Course[]>((res) => {
          resolveCourses = res;
        });
      }
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      if (cmd === "plan_upsert") {
        savedInput = (args as { input: StudyPlanInput }).input;
        return planWithCourse;
      }
      return undefined;
    });

    renderWithProviders(<PlansPage />, { route: "/plans", path: "/plans" });
    await screen.findByText("Slow Course Plan");

    // Click Edit while course_list is still pending
    fireEvent.click(screen.getAllByRole("button", { name: /更多操作/ })[0]);
    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    const courseSelect = screen.getByLabelText("主关联课程（可选）") as HTMLSelectElement;
    expect(courseSelect.value).toBe("c1");

    // Resolve courses -> select keeps "c1" ("Calculus") instead of clearing to ""
    resolveCourses(SAMPLE_COURSES);
    await waitFor(() =>
      expect(screen.getByRole("option", { name: "Calculus" })).toBeInTheDocument(),
    );
    expect(courseSelect.value).toBe("c1");

    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(savedInput).not.toBeNull());
    expect(savedInput!.courseId).toBe("c1");
  });

  it("generates daily schedule and toggles daily task completion on PlanDetailPage", async () => {
    const plan: StudyPlan = {
      id: "p_sched",
      title: "Math Sprint",
      goal: "Finals",
      deadline: Date.now() + 3 * 86_400_000,
      courseId: "c1",
      materialIds: ["m1"],
      createdAt: 1000,
      updatedAt: 1000,
    };
    let tasks = [
      {
        id: "t1",
        planId: "p_sched",
        planTitle: "Math Sprint",
        courseId: "c1",
        kpId: "kp1",
        kpTitle: "Integrals",
        stage: "preview" as const,
        title: "Preview: Integrals",
        scheduledDate: "2026-12-02",
        ord: 0,
        completed: false,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    let hasGenerated = false;

    mockIPC((cmd, args) => {
      if (cmd === "plan_list") return [plan];
      if (cmd === "course_list") return SAMPLE_COURSES;
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      if (cmd === "plan_daily_tasks_list") return hasGenerated ? tasks : [];
      if (cmd === "plan_generate_schedule") {
        hasGenerated = true;
        return tasks;
      }
      if (cmd === "plan_daily_task_update_status") {
        const { taskId, completed } = args as { taskId: string; completed: boolean };
        tasks = tasks.map((t) => (t.id === taskId ? { ...t, completed } : t));
        return tasks.find((t) => t.id === taskId);
      }
      return undefined;
    });

    renderWithProviders(<PlanDetailPage />, {
      route: "/plans/p_sched?tab=schedule",
      path: "/plans/:planId",
      extraRoutes: [<Route key="plans" path="/plans" element={<PlansPage />} />],
    });

    await screen.findByTestId("plan-schedule-panel");
    fireEvent.click(screen.getByTestId("plan-generate-schedule-btn"));
    const row = await screen.findByTestId("schedule-task-t1");
    const cb = row.querySelector('input[type="checkbox"]') as HTMLInputElement;
    expect(cb.checked).toBe(false);
    fireEvent.click(cb);
    await waitFor(() => {
      expect(
        (screen.getByTestId("schedule-task-t1").querySelector('input[type="checkbox"]') as HTMLInputElement).checked,
      ).toBe(true);
    });
  });

  it("omits courseId when planId is set in PracticePanel and PreviewPanel while preserving non-plan courseId", async () => {
    const crossPlan: StudyPlan = {
      id: "plan_cross",
      title: "Cross-Course Finals",
      goal: null,
      deadline: null,
      courseId: "c1",
      materialIds: ["m1", "m2"],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const kps: KnowledgePointView[] = [
      {
        id: "kp_c1",
        courseId: "c1",
        materialId: "m1",
        sectionId: "s1",
        title: "Riemann Integrals",
        summary: "Definite integrals",
        difficulty: 2,
        importance: 4,
        tags: [],
        chunkIds: [],
        prereqIds: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "kp_c2",
        courseId: "c2",
        materialId: "m2",
        sectionId: "s2",
        title: "Markov Chains",
        summary: "Transition matrix",
        difficulty: 3,
        importance: 5,
        tags: [],
        chunkIds: [],
        prereqIds: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    const questions: QuestionView[] = [
      {
        id: "q_c1",
        courseId: "c1",
        materialId: "m1",
        sectionId: "s1",
        kpId: "kp_c1",
        kpIds: ["kp_c1"],
        source: "ai",
        kind: "single_choice",
        difficulty: "basic",
        stem: "C1 Integral Question",
        options: ["A", "B"],
        answerKey: "A",
        rubric: null,
        explanation: null,
        tags: [],
        sourceTaskId: null,
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "q_c2",
        courseId: "c2",
        materialId: "m2",
        sectionId: "s2",
        kpId: "kp_c2",
        kpIds: ["kp_c2"],
        source: "ai",
        kind: "single_choice",
        difficulty: "basic",
        stem: "C2 Cross-Course Markov Question",
        options: ["A", "B"],
        answerKey: "A",
        rubric: null,
        explanation: null,
        tags: [],
        sourceTaskId: null,
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "q_diag_c2",
        courseId: "c2",
        materialId: "m2",
        sectionId: "s2",
        kpId: "kp_c2",
        kpIds: ["kp_c2"],
        source: "diagnostic",
        kind: "single_choice",
        difficulty: "basic",
        stem: "C2 Diagnostic Question",
        options: ["True", "False"],
        answerKey: "True",
        rubric: null,
        explanation: null,
        tags: [],
        sourceTaskId: null,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    const artPlanNullCourse: ArtifactSummary = {
      id: "art_plan_null_course",
      courseId: null,
      materialId: null,
      planId: "plan_cross",
      taskId: null,
      skillId: "ks.preview.guide",
      stage: "preview",
      outputType: "document",
      title: "Previous Plan Preview Guide",
      outLang: "en-US",
      detailTier: null,
      createdAt: 1000,
      updatedAt: 1000,
    };
    const artDetail: ArtifactDetail = {
      summary: artPlanNullCourse,
      contentMd: "# Cross-Course Preview Body\n\nCovers Markov Chains.",
      sectionIds: [],
      citations: {},
      metadataJson: "{}",
    };

    const questionListCalls: Array<Record<string, unknown>> = [];
    const artifactListCalls: Array<Record<string, unknown>> = [];
    const kpListCalls: Array<Record<string, unknown>> = [];

    mockIPC((cmd, args) => {
      if (cmd === "plan_list") return [crossPlan];
      if (cmd === "course_list") return SAMPLE_COURSES;
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      if (cmd === "knowledge_points_list") {
        const f = args as Record<string, unknown>;
        kpListCalls.push(f);
        return kps.filter((kp) => {
          if (f.courseId && kp.courseId !== f.courseId) return false;
          if (f.materialId && kp.materialId !== f.materialId) return false;
          return true;
        });
      }
      if (cmd === "questions_list") {
        const f = args as Record<string, unknown>;
        questionListCalls.push(f);
        return questions.filter((q) => {
          if (f.courseId && q.courseId !== f.courseId) return false;
          if (f.materialId && q.materialId !== f.materialId) return false;
          if (f.planId && !crossPlan.materialIds.includes(q.materialId ?? "")) return false;
          if (f.source && q.source !== f.source) return false;
          return true;
        });
      }
      if (cmd === "artifacts_list") {
        const f = args as Record<string, unknown>;
        artifactListCalls.push(f);
        return [artPlanNullCourse].filter((a) => {
          if (f.courseId && a.courseId !== f.courseId) return false;
          if (f.planId && a.planId !== f.planId) return false;
          if (f.stage && a.stage !== f.stage) return false;
          return true;
        });
      }
      if (cmd === "artifact_get") return artDetail;
      if (cmd === "preview_prereq_check") {
        return {
          courseId: "c1",
          overallStatus: "ready",
          targetKpCount: 2,
          masteredCount: 2,
          needsReviewCount: 0,
          untestedCount: 0,
          items: [],
        };
      }
      return undefined;
    });

    // 1. Practice tab on PlanDetailPage
    const practiceView = renderWithProviders(<PlanDetailPage />, {
      route: "/plans/plan_cross?tab=practice",
      path: "/plans/:planId",
    });
    expect(await screen.findByText("C1 Integral Question")).toBeInTheDocument();
    expect(screen.getByText("C2 Cross-Course Markov Question")).toBeInTheDocument();
    expect(screen.getByText("C2 Diagnostic Question")).toBeInTheDocument();
    expect(questionListCalls).toContainEqual({
      courseId: null,
      materialId: null,
      planId: "plan_cross",
      kpId: null,
      difficulty: null,
      kind: null,
      source: null,
    });
    expect(kpListCalls).toContainEqual({ courseId: null, materialId: "m1" });
    expect(kpListCalls).toContainEqual({ courseId: null, materialId: "m2" });
    practiceView.unmount();

    // 2. Preview tab on PlanDetailPage
    questionListCalls.length = 0;
    artifactListCalls.length = 0;
    const previewView = renderWithProviders(<PlanDetailPage />, {
      route: "/plans/plan_cross?tab=preview",
      path: "/plans/:planId",
    });
    expect(await screen.findByText("Previous Plan Preview Guide")).toBeInTheDocument();
    expect(await screen.findByText(/Covers Markov Chains\./)).toBeInTheDocument();
    expect(await screen.findByTestId("preview-start-diagnostic-btn")).toBeInTheDocument();
    expect(artifactListCalls).toContainEqual({
      courseId: null,
      materialId: null,
      planId: "plan_cross",
      stage: "preview",
    });
    expect(questionListCalls).toContainEqual({
      courseId: null,
      materialId: null,
      planId: "plan_cross",
      kpId: null,
      difficulty: null,
      kind: null,
      source: "diagnostic",
    });
    previewView.unmount();

    // 3. Plan with empty materials falls back to courseId for KP list, and non-plan preserves courseId
    questionListCalls.length = 0;
    artifactListCalls.length = 0;
    kpListCalls.length = 0;
    const emptyPlanPractice = renderWithProviders(
      <PracticePanel
        scopeKind="plan"
        scopeId="plan_empty"
        planId="plan_empty"
        courseId="c1"
        materialIds={[]}
        materials={[]}
      />,
      { route: "/plans/plan_empty?tab=practice", path: "/plans/:planId" },
    );
    await waitFor(() =>
      expect(kpListCalls).toContainEqual({ courseId: "c1", materialId: null }),
    );
    expect(questionListCalls).toContainEqual({
      courseId: null,
      materialId: null,
      planId: "plan_empty",
      kpId: null,
      difficulty: null,
      kind: null,
      source: null,
    });
    emptyPlanPractice.unmount();

    questionListCalls.length = 0;
    artifactListCalls.length = 0;
    const coursePractice = renderWithProviders(
      <PracticePanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[SAMPLE_MATERIALS[0]]}
      />,
      { route: "/courses/c1?tab=practice", path: "/courses/:courseId" },
    );
    await waitFor(() =>
      expect(questionListCalls).toContainEqual({
        courseId: "c1",
        materialId: null,
        planId: null,
        kpId: null,
        difficulty: null,
        kind: null,
        source: null,
      }),
    );
    coursePractice.unmount();

    const coursePreview = renderWithProviders(
      <PreviewPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[SAMPLE_MATERIALS[0]]}
      />,
      { route: "/courses/c1?tab=preview", path: "/courses/:courseId" },
    );
    await waitFor(() =>
      expect(artifactListCalls).toContainEqual({
        courseId: "c1",
        materialId: null,
        planId: null,
        stage: "preview",
      }),
    );
    coursePreview.unmount();
  });

  it("prefills plan form from quick template pills (+7d / +14d) on EmptyState and saves plan", async () => {
    let plans: StudyPlan[] = [];
    let lastSavedInput: StudyPlanInput | null = null;

    mockIPC((cmd, args) => {
      if (cmd === "plan_list") return [...plans];
      if (cmd === "course_list") return SAMPLE_COURSES;
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      if (cmd === "plan_upsert") {
        const { input } = args as { input: StudyPlanInput };
        lastSavedInput = input;
        const created: StudyPlan = {
          id: "p_tpl",
          title: input.title,
          goal: input.goal ?? null,
          deadline: input.deadline ?? null,
          courseId: input.courseId ?? null,
          materialIds: input.materialIds,
          createdAt: 1000,
          updatedAt: 1000,
        };
        plans = [created];
        return created;
      }
      return undefined;
    });

    const expectedOffsetYmd = (days: number) => {
      const now = new Date();
      const d = new Date(now.getFullYear(), now.getMonth(), now.getDate() + days);
      const yyyy = d.getFullYear();
      const mm = String(d.getMonth() + 1).padStart(2, "0");
      const dd = String(d.getDate()).padStart(2, "0");
      return `${yyyy}-${mm}-${dd}`;
    };

    renderWithProviders(<PlansPage />, { route: "/plans", path: "/plans" });
    await screen.findByText("还没有学习计划");

    fireEvent.click(screen.getByTestId("plan-template-sprint7d"));
    expect(screen.getByTestId("plan-form-card")).toBeInTheDocument();
    expect((screen.getByLabelText("计划名称") as HTMLInputElement).value).toBe(
      "7天考前高频考点冲刺计划",
    );
    expect((screen.getByLabelText("截止日期（可选）") as HTMLInputElement).value).toBe(
      expectedOffsetYmd(7),
    );
    expect((screen.getByLabelText("学习目标（可选）") as HTMLTextAreaElement).value).toContain("7");

    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    fireEvent.click(screen.getByTestId("plan-template-chapter14d"));
    expect((screen.getByLabelText("计划名称") as HTMLInputElement).value).toBe(
      "14天章节循序精学计划",
    );
    expect((screen.getByLabelText("截止日期（可选）") as HTMLInputElement).value).toBe(
      expectedOffsetYmd(14),
    );

    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText("14天章节循序精学计划");
    expect(lastSavedInput).not.toBeNull();
    expect(lastSavedInput!.deadline).toBe(Date.parse(`${expectedOffsetYmd(14)}T00:00:00Z`));
  });

  it("renders Bento KPI strip (reactive to widgetStyle) and filters plans by all, upcoming, and withCourse", async () => {
    const futureDeadline = Date.now() + 10 * 86_400_000;
    const pastDeadline = Date.parse("2020-01-01T00:00:00Z");
    const seededPlans: StudyPlan[] = [
      {
        id: "p_upcoming_course",
        title: "Upcoming Course Plan",
        goal: "Master Calculus",
        deadline: futureDeadline,
        courseId: "c1",
        materialIds: ["m1", "m2"],
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "p_past_standalone",
        title: "Archived Past Plan",
        goal: null,
        deadline: pastDeadline,
        courseId: null,
        materialIds: ["m2", "m3"],
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "p_open_standalone",
        title: "Ongoing Open Plan",
        goal: null,
        deadline: null,
        courseId: null,
        materialIds: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "plan_list") return seededPlans;
      if (cmd === "course_list") return SAMPLE_COURSES;
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      return undefined;
    });

    renderWithProviders(<PlansPage />, { route: "/plans", path: "/plans" });
    await screen.findByText("Upcoming Course Plan");
    await screen.findByText("所属课程：Calculus");

    expect(screen.getByTestId("plans-bento-kpis")).toBeInTheDocument();
    expect(screen.getByTestId("plans-kpi-total")).toHaveTextContent("3");
    expect(screen.getByTestId("plans-kpi-materials")).toHaveTextContent("3");
    expect(screen.getByTestId("plans-kpi-deadlines")).toHaveTextContent("2");

    // Filter: upcoming hides past-deadline plan
    fireEvent.click(screen.getByTestId("plans-filter-upcoming"));
    expect(screen.getByTestId("plan-card-p_upcoming_course")).toBeInTheDocument();
    expect(screen.getByTestId("plan-card-p_open_standalone")).toBeInTheDocument();
    expect(screen.queryByTestId("plan-card-p_past_standalone")).not.toBeInTheDocument();

    // Filter: withCourse shows only course-linked plan
    fireEvent.click(screen.getByTestId("plans-filter-withCourse"));
    expect(screen.getByTestId("plan-card-p_upcoming_course")).toBeInTheDocument();
    expect(screen.queryByTestId("plan-card-p_open_standalone")).not.toBeInTheDocument();
    expect(screen.queryByTestId("plan-card-p_past_standalone")).not.toBeInTheDocument();

    // Filter: all restores all 3 plans
    fireEvent.click(screen.getByTestId("plans-filter-all"));
    expect(screen.getByTestId("plan-card-p_past_standalone")).toBeInTheDocument();

    // Switching widgetStyle to classic hides Bento KPI strip live
    act(() => {
      window.localStorage.setItem(
        "knowstar.uiStyle.v1",
        JSON.stringify({ version: 1, widgetStyle: "classic" }),
      );
      window.dispatchEvent(new CustomEvent("knowstar:ui-style-change"));
    });
    expect(screen.queryByTestId("plans-bento-kpis")).not.toBeInTheDocument();
  });
});
