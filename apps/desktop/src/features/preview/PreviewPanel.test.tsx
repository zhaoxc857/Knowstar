import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { QueryClient, useQueryClient } from "@tanstack/react-query";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api } from "@/lib/ipc";
import { materialImportQueue } from "@/lib/materialImportQueue";
import modes from "@/lib/review-fixtures/mode.json";
import plan from "@/lib/review-fixtures/plan.json";
import { decodePlanState, decodeSourceList, type PlanState } from "@/lib/reviewIpc";
import type {
  ArtifactDetail,
  ArtifactSummary,
  Material,
  PrereqCheckReport,
  QuestionView,
  RunSkillRequest,
  TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { PreviewPanel } from "./PreviewPanel";

const READY_MATERIAL: Material = {
  id: "mat-1",
  courseId: "c1",
  kind: "pdf",
  title: "Calculus.pdf",
  filePath: "/docs/calc.pdf",
  sha256: "abc",
  pageCount: 25,
  parseStatus: "ready",
  lang: "en",
  visionUsed: false,
  visionSkippedReason: null,
  warnings: [],
  createdAt: 1000,
  updatedAt: 1000,
};

const PREREQ_REPORT: PrereqCheckReport = {
  courseId: "c1",
  overallStatus: "needs_review",
  targetKpCount: 2,
  masteredCount: 1,
  needsReviewCount: 1,
  untestedCount: 0,
  items: [
    {
      kpId: "kp-alg",
      kpTitle: "Algebraic Factoring",
      requiredByKpIds: ["kp-lim"],
      requiredByTitles: ["Limits and Continuity"],
      status: "needs_review",
      pastAttempts: 2,
      pastAccuracy: 0.5,
      chunkIds: ["ck-1"],
    },
    {
      kpId: "kp-trig",
      kpTitle: "Trig Identities",
      requiredByKpIds: ["kp-lim"],
      requiredByTitles: ["Limits and Continuity"],
      status: "mastered",
      pastAttempts: 4,
      pastAccuracy: 1.0,
      chunkIds: [],
    },
  ],
};

const PREVIEW_SUMMARY: ArtifactSummary = {
  id: "art-prev-1",
  courseId: "c1",
  materialId: null,
  planId: null,
  taskId: "t-prev",
  skillId: "ks.preview.guide",
  stage: "preview",
  outputType: "document",
  title: "Calculus Preview Guide",
  outLang: "zh-CN",
  detailTier: null,
  createdAt: 1000,
  updatedAt: 1000,
};

const PREVIEW_DETAIL: ArtifactDetail = {
  summary: PREVIEW_SUMMARY,
  contentMd: "# 预习导读\n\n极限核心概念说明 [[cite:ck-1|p.3]]。",
  sectionIds: ["sec-1"],
  citations: {
    "ck-1": {
      chunkId: "ck-1",
      materialId: "mat-1",
      materialTitle: "Calculus.pdf",
      sectionId: "sec-1",
      sectionTitle: "Chapter 1",
      pageStart: 3,
      pageEnd: 3,
      bboxJson: null,
      snippet: "lim sin(x)/x = 1",
    },
  },
  metadataJson: "{}",
};

const DIAGNOSTIC_Q: QuestionView = {
  id: "q-diag-1",
  courseId: "c1",
  materialId: "mat-1",
  sectionId: "sec-1",
  kpId: "kp-alg",
  kpIds: ["kp-alg"],
  source: "diagnostic",
  kind: "single_choice",
  difficulty: "basic",
  stem: "Factor x^2 - 1",
  options: ["(x-1)(x+1)", "(x-1)^2"],
  answerKey: "(x-1)(x+1)",
  rubric: null,
  explanation: null,
  tags: ["diagnostic"],
  sourceTaskId: null,
  createdAt: 1000,
  updatedAt: 1000,
};

function makeTask(id: string, skillId: string): TaskView {
  return {
    id,
    kind: "skill",
    skillId,
    scopeKind: "course",
    scopeId: "c1",
    title: skillId,
    status: "running",
    totalSteps: 2,
    completedSteps: 0,
    progressPct: 0,
    actualPromptTokens: 0,
    actualCompletionTokens: 0,
    actualCostCny: 0,
    errorCode: null,
    errorMessage: null,
    artifactId: null,
    createdAt: 1000,
    updatedAt: 1000,
  };
}

const digital = { ...READY_MATERIAL, id: "digital-logic", courseId: "digital" };
const id = (key: string) => screen.getByTestId("mode-" + key);
const select = (key: string, value: string) => fireEvent.change(id(key), { target: { value } });
const sources = (revision = "r-1") =>
  decodeSourceList([
    {
      materialId: digital.id,
      title: "Logic",
      revision,
      chapters: [{ id: "kmap", title: "卡诺图", startPage: 7, endPage: 10, origin: "local" }],
      pageCount: 10,
      pages: Array.from({ length: 10 }, (_, n) => ({
        page: n + 1,
        readerPage: n === 0 ? null : n,
        state: n === 0 ? "hidden" : "ready",
        imageIds: [],
        warnings: [],
      })),
    },
  ]);

function modePanel(initial = decodePlanState(plan)) {
  mockIPC((cmd) => (cmd === "preview_prereq_check" ? PREREQ_REPORT : []));
  const read = vi.spyOn(api, "reviewPlanState").mockResolvedValue(initial);
  const change = vi.spyOn(api, "reviewCourseMode");
  const list = vi.spyOn(api, "reviewSourceList").mockResolvedValue(sources());
  vi.spyOn(api, "planList").mockResolvedValue([
    {
      id: "term",
      title: "期末",
      courseId: null,
      materialIds: [digital.id],
      goal: null,
      deadline: null,
      createdAt: 0,
      updatedAt: 0,
    },
  ]);
  const generate = vi.spyOn(api, "planGenerateSchedule");
  const run = vi.spyOn(api, "taskStartSkill");
  let qc!: QueryClient;
  function Panel({ courseId }: { courseId: string }) {
    qc = useQueryClient();
    return (
      <PreviewPanel
        courseId={courseId}
        scopeKind="course"
        scopeId={courseId}
        materials={[
          digital,
          { ...READY_MATERIAL, id: "outside-plan", courseId: "digital" },
          { ...READY_MATERIAL, courseId: "english" },
        ]}
      />
    );
  }
  const view = renderWithProviders(<Panel courseId="digital" />);
  const switchCourse = () => view.rerender(<Panel courseId="english" />);
  return { read, change, list, generate, run, qc, switchCourse };
}

async function openMode() {
  fireEvent.click(await screen.findByTestId("mode-open"));
  await screen.findByTestId("mode-select");
}

describe("PreviewPanel", () => {
  afterEach(() => {
    clearMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    vi.restoreAllMocks();
  });

  it("can pause just one course without a plan, refresh reminders and keep manual study", async () => {
    const empty = decodePlanState({
      ...plan,
      modes: [],
      draft: { version: plan.version, courses: [], days: [], moves: [] },
      tasks: [],
      dayAllocations: [],
    });
    const { qc, read, change, list, run, generate } = modePanel(empty);
    const refresh = vi.spyOn(qc, "invalidateQueries");
    expect(read).not.toHaveBeenCalled();
    await openMode();
    expect(read).toHaveBeenCalledWith({ courseIds: ["digital"], planIds: [] });
    select("select", "goal");
    expect(id("budget")).toHaveAttribute("href", "/plans");
    expect(id("apply")).toBeDisabled();
    select("select", "free");
    const result = decodePlanState({
      ...empty,
      version: "paused",
      draft: { ...empty.draft, version: "paused" },
      modes: [{ courseId: "digital", mode: "free", cursor: null }],
    });
    change.mockResolvedValueOnce(result);
    read.mockResolvedValue(result);
    fireEvent.click(id("apply"));
    expect(await screen.findByTestId("mode-saved")).toHaveTextContent("自由探索");
    expect(change).toHaveBeenCalledWith(modes.free);
    expect(id("current")).toHaveTextContent("自由探索");
    for (const key of ["reviewPlanState", "homeDashboardSummary", "todayTasks", "planSchedule"])
      expect(refresh).toHaveBeenCalledWith({ queryKey: [key] });
    expect(list).not.toHaveBeenCalled();
    expect(generate).not.toHaveBeenCalled();
    expect(run).not.toHaveBeenCalled();
    expect(screen.getByTestId("preview-generate-guide-btn")).toBeEnabled();
  });

  it("rechecks classroom chapters on staleCursor, then sends physical pages with the new revision", async () => {
    const { change, list } = modePanel();
    await openMode();
    select("select", "classroom");
    await screen.findByTestId("mode-chapter");
    expect(list).toHaveBeenCalledWith({ materialIds: [digital.id] });
    expect(id("material").querySelectorAll("option")).toHaveLength(1);
    select("chapter", "kmap");
    change.mockResolvedValueOnce(
      decodePlanState({
        ...plan,
        conflicts: [
          {
            day: "2031-01-02",
            courseId: "digital",
            reason: "staleCursor",
            shortfallMinutes: 0,
            occurrenceKeys: [],
          },
        ],
      }),
    );
    list.mockResolvedValue(sources("r-2"));
    fireEvent.click(id("apply"));
    expect(await screen.findByTestId("mode-conflicts")).toHaveTextContent("重新选择");
    expect(change).toHaveBeenCalledWith(modes.chapter);
    await waitFor(() => expect(list).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(id("chapter")).toHaveValue(""));
    expect(id("apply")).toBeDisabled();
    expect(id("current")).toHaveTextContent("目标学习");
    select("by", "page");
    for (const page of ["0", "1", "11", "7.5"]) {
      select("page", page);
      expect(id("apply")).toBeDisabled();
    }
    select("page", "8");
    change.mockResolvedValueOnce(
      decodePlanState({
        ...plan,
        conflicts: [
          {
            day: "2031-01-02",
            courseId: "digital",
            reason: "manual",
            shortfallMinutes: 15,
            occurrenceKeys: [],
          },
        ],
      }),
    );
    fireEvent.click(id("apply"));
    expect(await screen.findByTestId("mode-conflicts")).toHaveTextContent("15");
    expect(change).toHaveBeenLastCalledWith({
      ...modes.page,
      cursor: { ...modes.page.cursor, revision: "r-2" },
    });
    expect(id("page")).toHaveValue(8);
    expect(screen.queryByTestId("mode-saved")).toBeNull();
  });

  it("resumes using only this course's valid days, shared total, and saved focus points", async () => {
    const old = decodePlanState({
      ...plan,
      modes: [{ courseId: "digital", mode: "free", cursor: null }],
      draft: {
        ...plan.draft,
        courses: [{ ...plan.draft.courses[0], examDay: "2000-01-01" }],
        days: [
          ...plan.draft.days,
          { ...plan.draft.days[0], day: "2000-01-01" },
          {
            ...plan.draft.days[0],
            day: "2031-01-03",
            allocations: [plan.draft.days[0].allocations[1]],
          },
        ],
      },
    });
    const { change, read } = modePanel(old);
    await openMode();
    select("select", "classroom");
    expect(id("expired")).toHaveTextContent("考试日期");
    expect(id("apply")).toBeDisabled();
    select("select", "goal");
    expect(id("apply")).toBeDisabled();
    select("exam", "2031-01-01");
    expect(id("apply")).toBeDisabled();
    select("exam", "2031-01-04");
    change.mockRejectedValueOnce({ code: "review_request_conflict", message: "stale version" });
    read.mockResolvedValueOnce(
      decodePlanState({ ...plan, version: "new", draft: { ...plan.draft, version: "new" } }),
    );
    fireEvent.click(id("apply"));
    expect(await screen.findByTestId("mode-stale")).toHaveTextContent("重新");
    expect(change).toHaveBeenCalledWith(modes.goal);
    expect(id("apply")).toBeDisabled();
    expect(id("exam")).toHaveValue("2031-01-04");
    expect(screen.queryByTestId("mode-saved")).toBeNull();
    await waitFor(() => expect(id("reset")).toBeEnabled());
    fireEvent.click(id("reset"));
    expect(screen.queryByTestId("mode-stale")).toBeNull();
    expect(change).toHaveBeenCalledTimes(1);
  });

  it("keeps a course paused after losing its plan and registering a budget until explicit resumption", async () => {
    const paused = decodePlanState({
      ...plan,
      modes: [{ courseId: "digital", mode: "free", cursor: modes.page.cursor }],
      draft: { version: plan.version, courses: [], days: [], moves: [] },
      tasks: [],
      dayAllocations: [],
    });
    const { change, read, qc, generate } = modePanel(paused);
    await openMode();
    expect(id("current")).toHaveTextContent("自由探索");
    expect(id("budget")).toHaveAttribute("href", "/plans");
    expect(screen.getByText(/设置预算后仍保持暂停/)).toBeInTheDocument();
    const registered = decodePlanState({
      ...plan,
      version: "registered",
      modes: paused.modes,
      draft: { ...plan.draft, version: "registered" },
    });
    read.mockResolvedValue(registered);
    await act(async () => {
      await qc.invalidateQueries({ queryKey: ["reviewPlanState"] });
    });
    fireEvent.click(await screen.findByTestId("mode-reset"));
    expect(id("current")).toHaveTextContent("自由探索");
    expect(change).not.toHaveBeenCalled();
    select("select", "classroom");
    expect(await screen.findByTestId("mode-page")).toHaveValue(8);
    const resumed = decodePlanState({
      ...registered,
      version: "resumed",
      modes: [{ courseId: "digital", mode: "classroom", cursor: modes.page.cursor }],
      draft: { ...registered.draft, version: "resumed" },
    });
    change.mockResolvedValueOnce(resumed);
    read.mockResolvedValue(resumed);
    fireEvent.click(id("apply"));
    expect(await screen.findByTestId("mode-saved")).toHaveTextContent("跟随课堂");
    expect(change).toHaveBeenCalledWith({ ...modes.page, version: "registered" });
    expect(generate).not.toHaveBeenCalled();
  });

  it("rejects a stale saved cursor, does not trust a mismatched reply and rechecks physical pages", async () => {
    const initial = decodePlanState({
      ...plan,
      modes: [{ courseId: "digital", mode: "classroom", cursor: modes.page.cursor }],
    });
    const { change, list } = modePanel(initial);
    const refreshed = sources("r-2");
    refreshed[0].pages[4].state = "unreadable";
    list.mockResolvedValue(refreshed);
    await openMode();
    await screen.findByTestId("mode-page");
    expect(screen.getByText(/重新选择章节或物理页/)).toBeInTheDocument();
    expect(id("apply")).toBeDisabled();
    select("page", "5");
    expect(id("apply")).toBeDisabled();
    select("page", "8");
    change.mockResolvedValueOnce(
      decodePlanState({
        ...initial,
        version: "wrong",
        draft: { ...initial.draft, version: "wrong" },
      }),
    );
    fireEvent.click(id("apply"));
    expect(await screen.findByTestId("mode-error")).toHaveTextContent("无法确认");
    expect(screen.queryByTestId("mode-saved")).toBeNull();
  });

  it("requires a visible readable page within a chapter and a valid owner plan", async () => {
    const { list, change } = modePanel();
    const unavailable = sources();
    unavailable[0].pages.slice(6).forEach((page) => {
      page.state = "unreadable";
    });
    list.mockResolvedValue(unavailable);
    await openMode();
    select("select", "classroom");
    await screen.findByTestId("mode-chapter");
    select("chapter", "kmap");
    expect(id("apply")).toBeDisabled();
    expect(change).not.toHaveBeenCalled();
  });

  it("shows the course budget and exam time, and retains original days for deadline conflict checks", async () => {
    const day = { ...plan.draft.days[0], day: "2031-01-04" };
    const initial = decodePlanState({
      ...plan,
      draft: {
        ...plan.draft,
        courses: [{ ...plan.draft.courses[0], examMinute: 555 }],
        days: [...plan.draft.days, day],
      },
    });
    const { change } = modePanel(initial);
    await openMode();
    expect(id("limit")).toHaveTextContent("09:15");
    expect(id("limit")).toHaveTextContent("150");
    select("exam", "2031-01-03");
    select("goal", "pass");
    change.mockResolvedValueOnce(
      decodePlanState({
        ...initial,
        conflicts: [
          {
            day: day.day,
            courseId: "digital",
            reason: "completed",
            shortfallMinutes: 10,
            occurrenceKeys: [],
          },
        ],
      }),
    );
    fireEvent.click(id("apply"));
    expect(await screen.findByTestId("mode-conflicts")).toHaveTextContent("10");
    expect(change).toHaveBeenCalledWith({
      ...modes.goal,
      goal: { ...modes.goal.goal, examDay: "2031-01-03", goal: "pass", examMinute: 555 },
      days: [...modes.goal.days, { ...modes.goal.days[0], day: day.day }],
    });
  });

  it("ignores an old acknowledgement after switching courses or restoring a workspace", async () => {
    const { change, switchCourse, qc } = modePanel();
    const workspace = materialImportQueue(qc).workspace;
    const refresh = vi.spyOn(qc, "invalidateQueries");
    let resolve!: (state: PlanState) => void;
    change.mockImplementation(
      () =>
        new Promise((done) => {
          resolve = done;
        }),
    );
    await openMode();
    select("select", "free");
    fireEvent.click(id("apply"));
    expect(id("apply")).toBeDisabled();
    expect(id("select")).toBeDisabled();
    fireEvent.click(id("apply"));
    expect(change).toHaveBeenCalledOnce();
    switchCourse();
    if (!screen.queryByTestId("mode-select")) {
      const toggle = await screen.findByTestId("mode-open");
      if (toggle.getAttribute("aria-expanded") !== "true") fireEvent.click(toggle);
    }
    await screen.findByTestId("mode-select");
    const paused = decodePlanState({
      ...plan,
      version: "paused",
      draft: { ...plan.draft, version: "paused" },
      modes: [{ courseId: "digital", mode: "free", cursor: null }],
    });
    await act(async () => resolve(paused));
    expect(id("current")).toHaveTextContent("目标学习");
    expect(screen.queryByTestId("mode-saved")).toBeNull();
    select("select", "free");
    fireEvent.click(id("apply"));
    expect(change.mock.calls[1][0].courseId).toBe("english");
    refresh.mockClear();
    act(() => workspace.setState({ restoring: true }));
    expect(screen.queryByTestId("mode-apply")).toBeNull();
    act(() => workspace.setState({ restoring: false, generation: 1 }));
    await act(async () => resolve(paused));
    expect(refresh).not.toHaveBeenCalled();
    expect(screen.queryByTestId("mode-saved")).toBeNull();
  });

  it("renders prerequisite readiness, triggers guide/remediation/diagnostic skills, and opens Practice", async () => {
    const startedReqs: RunSkillRequest[] = [];
    const onOpenPractice = vi.fn();

    mockIPC((cmd, args) => {
      if (cmd === "preview_prereq_check") return PREREQ_REPORT;
      if (cmd === "artifacts_list") return [PREVIEW_SUMMARY];
      if (cmd === "artifact_get") return PREVIEW_DETAIL;
      if (cmd === "questions_list") return [DIAGNOSTIC_Q];
      if (cmd === "task_start_skill") {
        const { req } = args as { req: RunSkillRequest };
        startedReqs.push(req);
        return makeTask(`t-${startedReqs.length}`, req.skillId);
      }
      return undefined;
    });

    renderWithProviders(
      <PreviewPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[READY_MATERIAL]}
        onOpenPractice={onOpenPractice}
      />,
      { route: "/courses/c1?tab=preview", path: "/courses/:courseId" },
    );

    expect(await screen.findByText("Algebraic Factoring")).toBeInTheDocument();
    expect(screen.getByText(/50%（2 次作答）/)).toBeInTheDocument();
    expect(screen.getByTestId("prereq-overall-status")).toHaveTextContent("建议巩固");

    expect(await screen.findByTestId("preview-guide-viewer")).toBeInTheDocument();
    expect(screen.getByText(/极限核心概念说明/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("preview-generate-guide-btn"));
    await waitFor(() =>
      expect(startedReqs.some((r) => r.skillId === "ks.preview.guide")).toBe(true),
    );

    fireEvent.click(screen.getByTestId("prereq-remediate-kp-alg"));
    await waitFor(() =>
      expect(
        startedReqs.some(
          (r) =>
            r.skillId === "ks.preview.prereq-check" &&
            r.customPrompt?.includes("Algebraic Factoring"),
        ),
      ).toBe(true),
    );

    fireEvent.click(screen.getByTestId("preview-generate-diagnostic-btn"));
    await waitFor(() =>
      expect(startedReqs.some((r) => r.skillId === "ks.preview.diagnostic-quiz")).toBe(true),
    );

    const startQuizBtn = await screen.findByTestId("preview-start-diagnostic-btn");
    fireEvent.click(startQuizBtn);
    expect(onOpenPractice).toHaveBeenCalledWith("diagnostic");
  });

  it("surfaces localized error when starting a preview skill fails", async () => {
    mockIPC((cmd) => {
      if (cmd === "preview_prereq_check") {
        return { ...PREREQ_REPORT, overallStatus: "no_kp_data", items: [] };
      }
      if (cmd === "artifacts_list") return [];
      if (cmd === "questions_list") return [];
      if (cmd === "task_start_skill") {
        throw { code: "role_not_configured", message: "main" };
      }
      return undefined;
    });

    renderWithProviders(
      <PreviewPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[READY_MATERIAL]}
      />,
      { route: "/courses/c1?tab=preview", path: "/courses/:courseId" },
    );

    fireEvent.click(await screen.findByTestId("preview-generate-guide-btn"));
    const alert = await screen.findByTestId("preview-action-error");
    expect(alert).toHaveTextContent("该角色尚未配置模型");
  });
});
