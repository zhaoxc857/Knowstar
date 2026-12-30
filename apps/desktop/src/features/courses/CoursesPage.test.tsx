import { QueryClient } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route } from "react-router";
import type { Course, Material, SearchHit } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { CourseDetailPage } from "./CourseDetailPage";
import { CoursesPage } from "./CoursesPage";

describe("CoursesPage & CourseDetailPage", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
    window.localStorage.removeItem("knowstar.uiStyle.v1");
  });

  it("keeps the detail heading and the course list link when a course was deleted", async () => {
    mockIPC(() => []);
    renderWithProviders(<CourseDetailPage />, { route: "/courses/gone", path: "/courses/:courseId" });
    expect(await screen.findByRole("heading", { level: 1, name: "找不到该课程" })).toBeVisible();
    expect(screen.getByRole("link", { name: "返回课程列表" })).toHaveAttribute("href", "/courses");
  });

  it("shows one create action beside the empty course hint and hides the hint while editing", async () => {
    mockIPC((cmd) => (cmd === "course_list" ? [] : undefined));
    renderWithProviders(<CoursesPage />, { route: "/courses", path: "/courses" });

    const hint = await screen.findByText("还没有课程");
    expect(hint.closest(".ks-glass-chrome, .ks-glass-surface")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "创建课程" }));
    expect(screen.getByTestId("course-form-card")).toBeVisible();
    expect(hint).not.toBeInTheDocument();
  });

  it("lists explicit courses, creates, renames, and deletes a course", async () => {
    let courses: Course[] = [
      {
        id: "c1",
        title: "Algorithms",
        description: "CLRS",
        isImplicit: false,
        materialCount: 2,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd, args) => {
      if (cmd === "course_list") return [...courses];
      if (cmd === "course_create") {
        const { title, description } = args as { title: string; description: string | null };
        const created: Course = {
          id: "c2",
          title,
          description,
          isImplicit: false,
          materialCount: 0,
          createdAt: 2000,
          updatedAt: 2000,
        };
        courses = [...courses, created];
        return created;
      }
      if (cmd === "course_update") {
        const { id, title, description } = args as {
          id: string;
          title: string;
          description: string | null;
        };
        courses = courses.map((c) => (c.id === id ? { ...c, title, description } : c));
        return courses.find((c) => c.id === id);
      }
      if (cmd === "course_delete") {
        const { id } = args as { id: string };
        courses = courses.filter((c) => c.id !== id);
        return undefined;
      }
      return undefined;
    });

    renderWithProviders(<CoursesPage />, {
      route: "/courses",
      path: "/courses",
    });

    await screen.findByText("Algorithms");

    // Create new course
    fireEvent.click(screen.getByRole("button", { name: /创建课程/ }));
    fireEvent.change(screen.getByLabelText("课程名称"), { target: { value: "Linear Algebra" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText("Linear Algebra");

    // Rename Algorithms -> Algorithms II
    fireEvent.click(screen.getAllByRole("button", { name: /更多操作/ })[0]);
    fireEvent.click(screen.getByRole("button", { name: "编辑" }));
    fireEvent.change(screen.getByLabelText("课程名称"), { target: { value: "Algorithms II" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await screen.findByText("Algorithms II");

    // Delete first course
    fireEvent.click(screen.getAllByRole("button", { name: /更多操作/ })[0]);
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() => expect(screen.queryByText("Algorithms II")).not.toBeInTheDocument());
  });

  it("imports materials, shows legacy guidance, moves materials, and navigates on scoped search", async () => {
    const courses: Course[] = [
      {
        id: "c1",
        title: "Physics",
        description: null,
        isImplicit: false,
        materialCount: 1,
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "c2",
        title: "Chemistry",
        description: null,
        isImplicit: false,
        materialCount: 0,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    let materials: Material[] = [
      {
        id: "m1",
        courseId: "c1",
        kind: "pdf",
        title: "Mechanics.pdf",
        filePath: "/docs/mech.pdf",
        sha256: "h1",
        pageCount: 10,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: "OCR only",
        warnings: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    const hit: SearchHit = {
      chunkId: "ck1",
      materialId: "m1",
      materialTitle: "Mechanics.pdf",
      courseId: "c1",
      sectionId: "s1",
      sectionTitle: "Newton Laws",
      pageStart: 3,
      pageEnd: 3,
      bboxJson: null,
      snippet: "Force equals mass times acceleration",
      score: 0.9,
    };

    mockIPC((cmd, args) => {
      if (cmd === "course_list") return courses;
      if (cmd === "material_list") return [...materials];
      if (cmd === "material_import") {
        const { path } = args as { path: string };
        if (path.endsWith(".ppt")) {
          throw { code: "legacy_format_needs_libreoffice", message: "soffice not found" };
        }
        const added: Material = {
          id: "m2",
          courseId: "c1",
          kind: "md",
          title: "Optics.md",
          filePath: path,
          sha256: "h2",
          pageCount: 2,
          parseStatus: "ready",
          lang: "en",
          visionUsed: false,
          visionSkippedReason: null,
          warnings: [],
          createdAt: 2000,
          updatedAt: 2000,
        };
        materials = [...materials, added];
        return added;
      }
      if (cmd === "material_move_to_course") {
        const { materialId, targetCourseId } = args as {
          materialId: string;
          targetCourseId: string;
        };
        materials = materials.filter((m) => m.id !== materialId);
        return { ...materials[0], courseId: targetCourseId };
      }
      if (cmd === "rag_search") return [hit];
      return undefined;
    });

    renderWithProviders(<CourseDetailPage />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
      extraRoutes: [
        <Route key="reader" path="/reader/:materialId" element={<div>Reader Target</div>} />,
      ],
    });

    await screen.findByText("Mechanics.pdf");
    expect(screen.getByText("未启用识图")).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("import-options-toggle"));
    // Legacy .ppt error guidance
    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "C:\\old\\slides.ppt" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await screen.findByTestId("legacy-format-guidance");

    // Valid import clears file path and disables empty submit
    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "C:\\docs\\Optics.md" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await screen.findByText("Optics.md");

    // Empty file path disables submit button after import resets input
    const importBtn = screen.getByRole("button", { name: "导入" });
    expect(importBtn).toBeDisabled();

    // Scoped search navigation
    fireEvent.change(screen.getByPlaceholderText(/输入关键词/), { target: { value: "Newton" } });
    fireEvent.submit(screen.getByPlaceholderText(/输入关键词/).closest("form")!);
    const hitNode = await screen.findByText("Force equals mass times acceleration");
    fireEvent.click(hitNode);
    await screen.findByText("Reader Target");
  });

  it("displays actionError alerts when course_delete, material_move_to_course, or material_delete fails", async () => {
    mockIPC((cmd) => {
      if (cmd === "course_list") {
        return [
          {
            id: "c1",
            title: "Physics",
            description: null,
            isImplicit: false,
            materialCount: 1,
            createdAt: 1000,
            updatedAt: 1000,
          },
          {
            id: "c2",
            title: "Chemistry",
            description: null,
            isImplicit: false,
            materialCount: 0,
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "material_list") {
        return [
          {
            id: "m1",
            courseId: "c1",
            kind: "pdf",
            title: "Mechanics.pdf",
            filePath: "/docs/mech.pdf",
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
      }
      if (cmd === "course_delete") {
        throw { code: "db", message: "cannot delete course" };
      }
      if (cmd === "material_move_to_course") {
        throw { code: "course_not_found", message: "missing target" };
      }
      if (cmd === "material_delete") {
        throw { code: "material_not_found", message: "missing material" };
      }
      return undefined;
    });

    const { unmount } = renderWithProviders(<CoursesPage />, {
      route: "/courses",
      path: "/courses",
    });

    await screen.findByText("Physics");
    fireEvent.click(screen.getAllByRole("button", { name: /更多操作/ })[0]);
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    const coursesErr = await screen.findByTestId("courses-action-error");
    expect(coursesErr).toHaveTextContent("cannot delete course");
    unmount();

    renderWithProviders(<CourseDetailPage />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    await screen.findByText("Mechanics.pdf");
    fireEvent.click(screen.getByLabelText("管理资料"));
    fireEvent.click(screen.getByRole("button", { name: "移入课程" }));
    const moveErr = await screen.findByTestId("course-detail-action-error");
    expect(moveErr).toHaveTextContent("missing target");

    fireEvent.click(screen.getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.getByTestId("course-detail-action-error")).toHaveTextContent("missing material"),
    );
  });

  it("invalidates ['plans'] and all dependent learning caches when deleting a course or a material", async () => {
    const invalidateSpy = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    const requiredKeys = [
      "materials",
      "knowledgePoints",
      "flashcards",
      "reviewDueCards",
      "mistakes",
      "artifacts",
      "homeTodayTasks",
      "todayTasks",
      "plans",
      "reviewSourceList",
      "reviewPlanState",
      "homeDashboardSummary",
    ];

    mockIPC((cmd) => {
      if (cmd === "course_list") {
        return [
          {
            id: "c1",
            title: "Physics",
            description: null,
            isImplicit: false,
            materialCount: 1,
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "material_list") {
        return [
          {
            id: "m1",
            courseId: "c1",
            kind: "pdf",
            title: "Mechanics.pdf",
            filePath: "/docs/mech.pdf",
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
      }
      if (cmd === "course_delete" || cmd === "material_delete") return undefined;
      return undefined;
    });

    const { unmount } = renderWithProviders(<CoursesPage />, {
      route: "/courses",
      path: "/courses",
    });
    await screen.findByText("Physics");
    invalidateSpy.mockClear();
    fireEvent.click(screen.getAllByRole("button", { name: /更多操作/ })[0]);
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() => {
      for (const key of requiredKeys) {
        expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: [key] });
      }
    });
    unmount();

    invalidateSpy.mockClear();
    renderWithProviders(<CourseDetailPage />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });
    await screen.findByText("Mechanics.pdf");
    fireEvent.click(screen.getByLabelText("管理资料"));
    invalidateSpy.mockClear();
    fireEvent.click(screen.getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() => {
      for (const key of requiredKeys) {
        expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: [key] });
      }
    });
  });

  it("invalidates all dependent learning caches when moving a material between courses", async () => {
    const invalidateSpy = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    let c1Materials = [
      {
        id: "m_move",
        courseId: "c1",
        kind: "pdf",
        title: "MovedDoc.pdf",
        filePath: "/docs/moved.pdf",
        sha256: "mv1",
        pageCount: 5,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd, args) => {
      if (cmd === "course_list") {
        return [
          {
            id: "c1",
            title: "Course 1",
            description: null,
            isImplicit: false,
            materialCount: c1Materials.length,
            createdAt: 1000,
            updatedAt: 1000,
          },
          {
            id: "c2",
            title: "Course 2",
            description: null,
            isImplicit: false,
            materialCount: 0,
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "material_list") return [...c1Materials];
      if (cmd === "material_move_to_course") {
        const { materialId, targetCourseId } = args as {
          materialId: string;
          targetCourseId: string;
        };
        c1Materials = c1Materials.filter((m) => m.id !== materialId);
        return { id: materialId, courseId: targetCourseId };
      }
      return undefined;
    });

    renderWithProviders(<CourseDetailPage />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });
    await screen.findByText("MovedDoc.pdf");

    invalidateSpy.mockClear();
    fireEvent.click(screen.getByLabelText("管理资料"));
    fireEvent.click(screen.getByRole("button", { name: "移入课程" }));

    const expectedKeys = [
      "materials",
      "material",
      "courses",
      "knowledgePoints",
      "artifacts",
      "artifact",
      "questions",
      "question",
      "attempts",
      "mistakes",
      "reviewDueCards",
      "flashcards",
      "knowledgeGraph",
      "prereqCheck",
      "plans",
      "planSchedule",
      "planDailyTasks",
      "todayTasks",
      "tutorSessions",
      "tutorSession",
    ];
    await waitFor(() => {
      for (const key of expectedKeys) {
        expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: [key] });
      }
    });
  });

  it("renders Bento KPI strip and filters courses by segmented pills and instant search while preserving singleton create button", async () => {
    const seededCourses: Course[] = [
      {
        id: "c_algo",
        title: "Algorithms",
        description: "Graph & DP lectures",
        isImplicit: false,
        materialCount: 4,
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "c_empty",
        title: "Empty Seminar",
        description: "Draft syllabus notes",
        isImplicit: false,
        materialCount: 0,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "course_list") return seededCourses;
      return undefined;
    });

    renderWithProviders(<CoursesPage />, {
      route: "/courses",
      path: "/courses",
    });

    await screen.findByText("Algorithms");
    expect(screen.getByTestId("courses-bento-kpis")).toBeInTheDocument();
    expect(screen.getByTestId("courses-kpi-total")).toHaveTextContent("2");
    expect(screen.getByTestId("courses-kpi-materials")).toHaveTextContent("4");

    // Segmented pills: withMaterials vs emptyOnly
    fireEvent.click(screen.getByTestId("courses-filter-withMaterials"));
    expect(screen.getByTestId("course-card-c_algo")).toBeInTheDocument();
    expect(screen.queryByTestId("course-card-c_empty")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("courses-filter-emptyOnly"));
    expect(screen.getByTestId("course-card-c_empty")).toBeInTheDocument();
    expect(screen.queryByTestId("course-card-c_algo")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("courses-filter-all"));
    expect(screen.getByTestId("course-card-c_algo")).toBeInTheDocument();
    expect(screen.getByTestId("course-card-c_empty")).toBeInTheDocument();

    // Instant search matches title & description and preserves singleton create button on zero matches
    fireEvent.change(screen.getByTestId("courses-search-input"), {
      target: { value: "syllabus" },
    });
    expect(screen.getByTestId("course-card-c_empty")).toBeInTheDocument();
    expect(screen.queryByTestId("course-card-c_algo")).not.toBeInTheDocument();

    fireEvent.change(screen.getByTestId("courses-search-input"), {
      target: { value: "no-such-course-xyz" },
    });
    expect(screen.queryByTestId("course-card-c_empty")).not.toBeInTheDocument();
    expect(screen.getAllByRole("button", { name: /创建课程/ })).toHaveLength(1);

    // Classic widgetStyle hides Bento KPIs
    act(() => {
      window.localStorage.setItem(
        "knowstar.uiStyle.v1",
        JSON.stringify({ version: 1, widgetStyle: "classic" }),
      );
      window.dispatchEvent(new CustomEvent("knowstar:ui-style-change"));
    });
    expect(screen.queryByTestId("courses-bento-kpis")).not.toBeInTheDocument();
  });
});
