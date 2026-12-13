import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route } from "react-router";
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

describe("PlansPage & PlanDetailPage", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
    window.localStorage.removeItem("knowstar.uiStyle.v1");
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
    fireEvent.click(screen.getAllByRole("button", { name: /新建学习计划/ })[0]);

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
    fireEvent.click(screen.getByLabelText("编辑"));
    fireEvent.change(screen.getByLabelText("计划名称"), { target: { value: "Finals Prep v2" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText("Finals Prep v2");

    // Delete plan
    fireEvent.click(screen.getByLabelText("删除"));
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

    fireEvent.click(screen.getByLabelText("删除"));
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

    const editButtons = screen.getAllByLabelText("编辑");
    fireEvent.click(editButtons[1]);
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
    fireEvent.click(screen.getByLabelText("编辑"));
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

    fireEvent.click(screen.getByRole("button", { name: "取消" }));
    fireEvent.click(screen.getByTestId("plan-template-literature14d"));
    expect((screen.getByLabelText("计划名称") as HTMLInputElement).value).toBe(
      "14天文献与专题深度精读计划",
    );
    expect((screen.getByLabelText("截止日期（可选）") as HTMLInputElement).value).toBe(
      expectedOffsetYmd(14),
    );

    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText("14天文献与专题深度精读计划");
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
