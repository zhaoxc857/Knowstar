import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route } from "react-router";
import type { Course, Material, SearchHit, StudyPlan, StudyPlanInput } from "@/lib/ipc";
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
  });

  it("creates, edits, and deletes study plans with cross-course M:N materials", async () => {
    let plans: StudyPlan[] = [];
    vi.spyOn(window, "confirm").mockReturnValue(true);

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
    vi.spyOn(window, "confirm").mockReturnValue(true);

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
});
