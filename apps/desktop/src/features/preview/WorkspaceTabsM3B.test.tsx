import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { Route } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CourseDetailPage } from "@/features/courses/CourseDetailPage";
import { PlanDetailPage } from "@/features/plans/PlanDetailPage";
import { SingleFilePage } from "@/features/singlefile/SingleFilePage";
import { api, type Course, type Material, type MistakeView, type QuestionView, type StudyPlan } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { decodePlanState } from "@/lib/reviewIpc";
import plan from "@/lib/review-fixtures/plan.json";

const COURSE: Course = {
  id: "c1",
  title: "Algorithms",
  description: null,
  isImplicit: false,
  materialCount: 1,
  createdAt: 1000,
  updatedAt: 1000,
};

const MATERIALS: Material[] = [
  {
    id: "m1",
    courseId: "c1",
    kind: "pdf",
    title: "Graphs.pdf",
    filePath: "/docs/graphs.pdf",
    sha256: "h1",
    pageCount: 10,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1000,
    updatedAt: 1000,
  },
];

const PLAN: StudyPlan = {
  id: "p1",
  title: "Finals Plan",
  goal: null,
  deadline: null,
  courseId: "c1",
  materialIds: ["m1"],
  createdAt: 1000,
  updatedAt: 1000,
};

const MISTAKE: MistakeView = {
  id: "mis1",
  courseId: "c1",
  questionId: "q1",
  attemptId: "a1",
  kpId: "kp1",
  kpTitle: "BFS",
  status: "open",
  errorType: "concept_unclear",
  errorReason: null,
  diagnosis: null,
  sourceImagePath: null,
  stem: "BFS time complexity?",
  notes: null,
  answerKey: "O(V+E)",
  explanation: null,
  variantQuestionIds: ["vq_jump"],
  variantCount: 1,
  createdAt: 1000,
  updatedAt: 1000,
};

const VARIANT_Q: QuestionView = {
  id: "vq_jump",
  courseId: "c1",
  materialId: "m1",
  sectionId: null,
  kpId: "kp1",
  kpIds: ["kp1"],
  source: "variant",
  kind: "short_answer",
  difficulty: "intermediate",
  stem: "DFS time complexity on adjacency list?",
  options: [],
  answerKey: "O(V+E)",
  rubric: null,
  explanation: null,
  tags: ["variant"],
  sourceTaskId: null,
  createdAt: 1000,
  updatedAt: 1000,
};

describe("M3-B IPC wrappers & workspace tabs", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
  });

  it("uses the selected subject only in both plan areas and keeps a missing budget explicit", async () => {
    const courseIds = ["digital", "english"];
    const materials = courseIds.map((courseId) => ({ ...MATERIALS[0], courseId, id: courseId }));
    const term = { ...PLAN, id: "term", materialIds: courseIds };
    mockIPC((cmd) => {
      if (cmd === "course_list") return courseIds.map((id) => ({ ...COURSE, id, title: id }));
      if (cmd === "material_list") return materials;
      if (cmd === "plan_list") return [term];
      if (cmd === "preview_prereq_check")
        return { overallStatus: "no_kp_data", items: [], targetKpCount: 0, masteredCount: 0 };
      return [];
    });
    const state = decodePlanState({
      ...plan,
      draft: { ...plan.draft, days: [] },
      dayAllocations: [],
    });
    const read = vi.spyOn(api, "reviewPlanState").mockResolvedValue(state);
    const change = vi.spyOn(api, "reviewCourseMode").mockResolvedValue(state);
    const generate = vi.spyOn(api, "planGenerateSchedule");
    renderWithProviders(<PlanDetailPage />, {
      route: "/plans/term?tab=schedule",
      path: "/plans/:planId",
    });
    fireEvent.click(await screen.findByTestId("mode-open"));
    const select = await screen.findByTestId("mode-course");
    fireEvent.change(select, { target: { value: "english" } });
    await waitFor(() =>
      expect(read).toHaveBeenLastCalledWith({ courseIds: ["english"], planIds: [] }),
    );
    const field = await screen.findByTestId("mode-select");
    fireEvent.change(field, { target: { value: "goal" } });
    expect(screen.getByTestId("mode-budget")).toHaveAttribute("href", "/plans/term?tab=schedule");
    expect(screen.getByTestId("mode-apply")).toBeDisabled();
    fireEvent.click(screen.getByTestId("mode-budget"));
    expect(await screen.findByTestId("budget-open")).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(screen.getByTestId("budget-open"));
    fireEvent.change(field, { target: { value: "free" } });
    fireEvent.click(screen.getByTestId("mode-apply"));
    await screen.findByTestId("mode-error");
    expect(screen.queryByTestId("mode-saved")).toBeNull();
    expect(change).toHaveBeenCalledWith({
      courseId: "english",
      planId: "term",
      mode: "free",
      goal: null,
      cursor: null,
      version: plan.version,
      days: [],
    });
    fireEvent.click(screen.getByTestId("plan-tab-preview"));
    fireEvent.click(await screen.findByTestId("mode-open"));
    expect(await screen.findByTestId("mode-course")).toHaveValue("digital");
    await waitFor(() =>
      expect(read).toHaveBeenLastCalledWith({ courseIds: ["digital"], planIds: [] }),
    );
    expect(generate).not.toHaveBeenCalled();
  });

  it.each([true, false])(
    "uses the whole course only when a plan has no explicit material scope (explicit=%s)",
    async (explicit) => {
      const term = {
        ...PLAN,
        id: "term",
        courseId: "digital",
        materialIds: explicit ? ["missing"] : [],
      };
      const file = { ...MATERIALS[0], courseId: "digital" };
      mockIPC((cmd) => {
        if (cmd === "material_list") return [file];
        if (cmd === "plan_list") return [term];
        return [];
      });
      vi.spyOn(api, "reviewPlanState").mockResolvedValue(decodePlanState(plan));
      const read = vi.spyOn(api, "reviewSourceList").mockResolvedValue([]);
      renderWithProviders(<PlanDetailPage />, {
        route: "/plans/term?tab=schedule",
        path: "/plans/:planId",
      });
      fireEvent.click(await screen.findByTestId("mode-open"));
      fireEvent.change(await screen.findByTestId("mode-select"), { target: { value: "classroom" } });
      await screen.findByText(/请先准备好本课资料/);
      if (explicit) {
        expect(screen.queryByTestId("mode-material")).toBeNull();
        expect(read).not.toHaveBeenCalled();
      } else {
        expect(screen.getByTestId("mode-material")).toHaveValue(file.id);
        expect(read).toHaveBeenCalledWith({ materialIds: [file.id] });
      }
    },
  );

  it("invokes all 10 M3-B contract IPC commands cleanly", async () => {
    const cmds: string[] = [];
    mockIPC((cmd) => {
      cmds.push(cmd);
      if (cmd === "mistakes_list" || cmd === "review_due_cards" || cmd === "plan_generate_schedule" || cmd === "home_today_tasks") {
        return [];
      }
      if (cmd === "mistake_create_from_image") return { mistake: MISTAKE, ocrText: "", visionUsed: false, warnings: [] };
      if (cmd === "mistake_update_status") return MISTAKE;
      if (cmd === "review_submit_rating") return { card: { id: "rc1" }, logId: "l1", rating: 3, elapsedDays: 0, scheduledDays: 1, nextDueAt: 2000, stateBefore: "new", stateAfter: "review" };
      if (cmd === "knowledge_graph_get") return { courseId: "c1", nodes: [], edges: [] };
      if (cmd === "export_anki") return { outputPath: "a.csv", format: "csv", cardCount: 1, bytesWritten: 10 };
      if (cmd === "export_mindmap") return { outputPath: "m.opml", format: "opml", nodeCount: 1, bytesWritten: 10 };
      return undefined;
    });

    await api.mistakesList({ courseId: "c1" });
    await api.mistakeCreateFromImage({ courseId: "c1", imagePath: "a.png" });
    await api.mistakeUpdateStatus({ mistakeId: "mis1", status: "reviewed" });
    await api.reviewDueCards({ courseId: "c1" });
    await api.reviewSubmitRating("rc1", 3);
    await api.knowledgeGraphGet("c1");
    await api.planGenerateSchedule("p1");
    await api.homeTodayTasks();
    await api.exportAnki({ courseId: "c1", format: "csv", outputPath: "a.csv" });
    await api.exportMindmap({ courseId: "c1", format: "opml", outputPath: "m.opml" });

    expect(cmds).toEqual([
      "mistakes_list",
      "mistake_create_from_image",
      "mistake_update_status",
      "review_due_cards",
      "review_submit_rating",
      "knowledge_graph_get",
      "plan_generate_schedule",
      "home_today_tasks",
      "export_anki",
      "export_mindmap",
    ]);
  });

  it("wires mistakes, review, and schedule tabs across Course, Plan, and SingleFile and jumps from variant to QuizRunner", async () => {
    mockIPC((cmd) => {
      if (cmd === "course_list") return [COURSE];
      if (cmd === "material_list") return MATERIALS;
      if (cmd === "plan_list") return [PLAN];
      if (cmd === "mistakes_list") return [MISTAKE];
      if (cmd === "knowledge_points_list") return [];
      if (cmd === "questions_list") return [VARIANT_Q];
      if (cmd === "question_get") return VARIANT_Q;
      if (cmd === "attempts_list") return [];
      if (cmd === "review_due_cards" || cmd === "flashcards_list" || cmd === "artifacts_list" || cmd === "plan_daily_tasks_list") {
        return [];
      }
      if (cmd === "knowledge_graph_get") return { courseId: "c1", nodes: [], edges: [] };
      return undefined;
    });

    const courseView = renderWithProviders(<CourseDetailPage />, {
      route: "/courses/c1?tab=mistakes",
      path: "/courses/:courseId",
      extraRoutes: [<Route key="r" path="/courses" element={<div>Courses</div>} />],
    });
    await screen.findByTestId("mistake-card-mis1");
    expect(screen.getByTestId("course-tab-more")).toHaveValue("mistakes");
    fireEvent.click(screen.getByTestId("mistake-practice-variant-vq_jump"));
    await screen.findByTestId("practice-panel");
    await waitFor(() =>
      expect(screen.getByText(/DFS time complexity on adjacency list/)).toBeTruthy(),
    );

    fireEvent.click(screen.getByTestId("course-tab-review"));
    await screen.findByTestId("review-panel");
    courseView.unmount();

    const planView = renderWithProviders(<PlanDetailPage />, {
      route: "/plans/p1?tab=schedule",
      path: "/plans/:planId",
      extraRoutes: [<Route key="p" path="/plans" element={<div>Plans</div>} />],
    });
    await screen.findByTestId("plan-schedule-panel");
    const tools = screen.getByTestId("plan-tab-more");
    expect(tools).toHaveValue("schedule");
    fireEvent.change(tools, { target: { value: "mistakes" } });
    await screen.findByTestId("mistakes-panel");
    expect(tools).toHaveValue("mistakes");
    fireEvent.click(screen.getByTestId("plan-tab-review"));
    await screen.findByTestId("review-panel");
    expect(tools).toHaveValue("");
    planView.unmount();

    renderWithProviders(<SingleFilePage />, {
      route: "/files?tab=review",
      path: "/files",
    });
    await screen.findByTestId("review-panel");
    const fileTools = screen.getByTestId("single-file-tab-more");
    expect(fileTools.querySelector('option[value="schedule"]')).toBeNull();
    fireEvent.change(fileTools, { target: { value: "mistakes" } });
    await screen.findByTestId("mistakes-panel");
  });

  it("forwards selected kpId from KnowledgeGraphView Practice KP button to PracticePanel", async () => {
    const qListCalls: Array<Record<string, unknown>> = [];
    mockIPC((cmd, args) => {
      if (cmd === "course_list") return [COURSE];
      if (cmd === "material_list") return MATERIALS;
      if (cmd === "review_due_cards" || cmd === "flashcards_list" || cmd === "artifacts_list" || cmd === "attempts_list") {
        return [];
      }
      if (cmd === "knowledge_points_list") {
        return [
          { id: "kp1", title: "BFS", summary: "Breadth-first search" },
          { id: "kp2", title: "DFS", summary: "Depth-first search" },
        ];
      }
      if (cmd === "knowledge_graph_get") {
        return {
          courseId: "c1",
          nodes: [
            {
              id: "kp1",
              title: "BFS",
              summary: "Breadth-first search",
              difficulty: 2,
              importance: 4,
              masteryScore: 0.9,
              tier: "mastered",
              attemptCount: 2,
              accuracy: 1,
              openMistakeCount: 0,
              dueCardCount: 0,
              chunkIds: [],
            },
            {
              id: "kp2",
              title: "DFS",
              summary: "Depth-first search",
              difficulty: 3,
              importance: 5,
              masteryScore: 0.2,
              tier: "weak",
              attemptCount: 1,
              accuracy: 0,
              openMistakeCount: 1,
              dueCardCount: 1,
              chunkIds: [],
            },
          ],
          edges: [{ fromId: "kp1", toId: "kp2", strength: 0.8 }],
        };
      }
      if (cmd === "questions_list") {
        qListCalls.push((args ?? {}) as Record<string, unknown>);
        return [];
      }
      return undefined;
    });

    renderWithProviders(<CourseDetailPage />, {
      route: "/courses/c1?tab=review",
      path: "/courses/:courseId",
      extraRoutes: [<Route key="r" path="/courses" element={<div>Courses</div>} />],
    });

    await screen.findByTestId("review-panel");
    fireEvent.click(screen.getByTestId("review-subtab-graph"));
    const kp2Node = await screen.findByTestId("kg-node-kp2");
    fireEvent.click(kp2Node);
    const practiceBtn = await screen.findByTestId("kg-practice-kp-btn");
    fireEvent.click(practiceBtn);

    await screen.findByTestId("practice-panel");
    await waitFor(() =>
      expect(qListCalls.some((c) => c.kpId === "kp2")).toBe(true),
    );
  });
});
