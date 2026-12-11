import { QueryClient } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route, useLocation } from "react-router";
import type { Course, Material } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { HomePage } from "@/features/home/HomePage";
import { SingleFilePage } from "./SingleFilePage";

describe("SingleFilePage & HomePage Quick Import", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
  });

  it("renders active Material Import on SingleFilePage and keeps HomePage focused on Study Plans", async () => {
    const standalone: Material = {
      id: "m_s1",
      courseId: "c_implicit",
      kind: "pdf",
      title: "QuickNotes.pdf",
      filePath: "/tmp/QuickNotes.pdf",
      sha256: "s1",
      pageCount: 4,
      parseStatus: "ready",
      lang: "en",
      visionUsed: false,
      visionSkippedReason: null,
      warnings: [],
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd) => {
      if (cmd === "settings_get") {
        return { uiLang: "zh-CN", outputLang: null, theme: "system", roles: {} };
      }
      if (cmd === "material_list") return [standalone];
      if (cmd === "course_list") return [];
      if (cmd === "plan_list") return [];
      if (cmd === "home_today_tasks") return [];
      return undefined;
    });

    const homeView = renderWithProviders(<HomePage />, { route: "/", path: "/" });
    await screen.findByTestId("home-study-plans-card");
    expect(screen.queryByTestId("home-quick-import-card")).not.toBeInTheDocument();
    homeView.unmount();

    renderWithProviders(<SingleFilePage />, { route: "/files", path: "/files" });
    expect(screen.queryByText("即将推出")).not.toBeInTheDocument();
    await screen.findByText("QuickNotes.pdf");
  });

  it("lists standalone files without implicit course wrapper and supports Promote & Move", async () => {
    const explicitCourses: Course[] = [
      {
        id: "c_exp",
        title: "Discrete Math",
        description: null,
        isImplicit: false,
        materialCount: 0,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    let standaloneFiles: Material[] = [
      {
        id: "m1",
        courseId: "c_imp_1",
        kind: "pptx",
        title: "Graphs.pptx",
        filePath: "/docs/Graphs.pptx",
        sha256: "g1",
        pageCount: 15,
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
        courseId: "c_imp_2",
        kind: "txt",
        title: "CheatSheet.txt",
        filePath: "/docs/CheatSheet.txt",
        sha256: "g2",
        pageCount: 1,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    const calls: Array<{ cmd: string; args: unknown }> = [];

    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "material_list") return [...standaloneFiles];
      if (cmd === "course_list") return explicitCourses;
      if (cmd === "material_move_to_course") {
        const { materialId, targetCourseId } = args as {
          materialId: string;
          targetCourseId: string;
        };
        standaloneFiles = standaloneFiles.filter((m) => m.id !== materialId);
        return { id: materialId, courseId: targetCourseId };
      }
      if (cmd === "course_promote") {
        const { courseId, title, description } = args as {
          courseId: string;
          title: string;
          description: string | null;
        };
        return {
          id: courseId,
          title,
          description,
          isImplicit: false,
          materialCount: 1,
          createdAt: 2000,
          updatedAt: 2000,
        };
      }
      return undefined;
    });

    renderWithProviders(<SingleFilePage />, {
      route: "/files",
      path: "/files",
      extraRoutes: [
        <Route key="course" path="/courses/:courseId" element={<div>Promoted Course View</div>} />,
      ],
    });

    await screen.findByText("Graphs.pptx");
    await screen.findByText("CheatSheet.txt");
    expect(screen.queryByText("c_imp_1")).not.toBeInTheDocument();

    // Move second file into existing course
    const moveBtns = screen.getAllByRole("button", { name: "移入" });
    fireEvent.click(moveBtns[1]);
    await waitFor(() => expect(screen.queryByText("CheatSheet.txt")).not.toBeInTheDocument());

    // Promote first file to a course
    fireEvent.click(screen.getByRole("button", { name: "升级为课程" }));
    await screen.findByTestId("promote-course-form");
    fireEvent.change(screen.getByLabelText("课程名称"), { target: { value: "Graph Theory" } });
    fireEvent.click(screen.getByRole("button", { name: "确认升级" }));

    await screen.findByText("Promoted Course View");
    expect(calls.find((c) => c.cmd === "course_promote")?.args).toEqual({
      courseId: "c_imp_1",
      title: "Graph Theory",
      description: null,
    });
  });

  it("invalidates ['plans'] and all dependent learning caches when deleting a standalone material", async () => {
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
    ];

    mockIPC((cmd) => {
      if (cmd === "material_list") {
        return [
          {
            id: "m_sf",
            courseId: "c_imp",
            kind: "txt",
            title: "Notes.txt",
            filePath: "/docs/Notes.txt",
            sha256: "sf1",
            pageCount: 1,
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
      if (cmd === "course_list") return [];
      if (cmd === "material_delete") return undefined;
      return undefined;
    });

    renderWithProviders(<SingleFilePage />, { route: "/files", path: "/files" });
    await screen.findByText("Notes.txt");
    invalidateSpy.mockClear();

    fireEvent.click(screen.getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() => {
      for (const key of requiredKeys) {
        expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: [key] });
      }
    });
  });

  it("shows loading indicator instead of flashing EmptyState on deep-linked non-files tab while material_list is loading", async () => {
    let resolveMaterials!: (items: Material[]) => void;

    mockIPC((cmd) => {
      if (cmd === "material_list") {
        return new Promise<Material[]>((res) => {
          resolveMaterials = res;
        });
      }
      if (cmd === "course_list") return [];
      if (cmd === "skill_list") return [];
      return undefined;
    });

    renderWithProviders(<SingleFilePage />, {
      route: "/files?tab=generate&materialId=m_deep",
      path: "/files",
    });

    // While loading, must NOT flash EmptyState ("还没有独立学习文件")
    expect(screen.queryByText("还没有独立学习文件")).not.toBeInTheDocument();

    resolveMaterials([
      {
        id: "m_deep",
        courseId: "c_imp",
        kind: "pdf",
        title: "DeepLinkDoc.pdf",
        filePath: "/docs/DeepLinkDoc.pdf",
        sha256: "dl1",
        pageCount: 3,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
    ]);

    await waitFor(() =>
      expect((screen.getByLabelText("当前操作的资料") as HTMLSelectElement).value).toBe("m_deep"),
    );
    expect(screen.queryByText("还没有独立学习文件")).not.toBeInTheDocument();
  });

  it("clears stale actionError when a subsequent deleteMutation runs and succeeds", async () => {
    let standaloneFiles: Material[] = [
      {
        id: "m_err_clear",
        courseId: "c_imp",
        kind: "txt",
        title: "RetryFile.txt",
        filePath: "/docs/RetryFile.txt",
        sha256: "ec1",
        pageCount: 1,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "material_list") return [...standaloneFiles];
      if (cmd === "course_list") {
        return [
          {
            id: "c_target",
            title: "Target Course",
            description: null,
            isImplicit: false,
            materialCount: 0,
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "material_move_to_course") {
        throw { code: "course_not_found", message: "Course not found" };
      }
      if (cmd === "material_delete") {
        standaloneFiles = [];
        return undefined;
      }
      return undefined;
    });

    renderWithProviders(<SingleFilePage />, { route: "/files", path: "/files" });
    await screen.findByText("RetryFile.txt");

    fireEvent.click(screen.getByRole("button", { name: "移入" }));
    await screen.findByText(/找不到课程|Course not found/);

    fireEvent.click(screen.getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.queryByText("RetryFile.txt")).not.toBeInTheDocument(),
    );
    expect(screen.queryByText(/找不到课程|Course not found/)).not.toBeInTheDocument();
  });

  it("persists selected materialId in URL search params and restores workspace selection", async () => {
    const files: Material[] = [
      {
        id: "m_sf_1",
        courseId: "c_imp",
        kind: "md",
        title: "First.md",
        filePath: "/docs/First.md",
        sha256: "sf1",
        pageCount: 1,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "m_sf_2",
        courseId: "c_imp",
        kind: "md",
        title: "Second.md",
        filePath: "/docs/Second.md",
        sha256: "sf2",
        pageCount: 1,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 2000,
        updatedAt: 2000,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "material_list") return files;
      if (cmd === "course_list") return [];
      if (cmd === "skill_list") return [];
      return undefined;
    });

    function LocSearchSpy() {
      const loc = useLocation();
      return <div data-testid="sf-loc-search">{loc.search}</div>;
    }

    const { unmount } = renderWithProviders(
      <>
        <LocSearchSpy />
        <SingleFilePage />
      </>,
      { route: "/files", path: "/files" },
    );

    await screen.findByText("Second.md");
    fireEvent.click(
      within(screen.getByTestId("standalone-file-m_sf_2")).getByRole("button", { name: "AI 生成" }),
    );

    await waitFor(() =>
      expect(screen.getByTestId("sf-loc-search")).toHaveTextContent("materialId=m_sf_2"),
    );
    expect((screen.getByLabelText("当前操作的资料") as HTMLSelectElement).value).toBe("m_sf_2");
    unmount();

    renderWithProviders(<SingleFilePage />, {
      route: "/files?tab=generate&materialId=m_sf_2",
      path: "/files",
    });
    await waitFor(() =>
      expect((screen.getByLabelText("当前操作的资料") as HTMLSelectElement).value).toBe("m_sf_2"),
    );
  });

  it("invalidates all dependent learning caches when moving a standalone file to a course", async () => {
    const invalidateSpy = vi.spyOn(QueryClient.prototype, "invalidateQueries");
    let standaloneFiles: Material[] = [
      {
        id: "m_move_cache",
        courseId: "c_imp_move",
        kind: "pdf",
        title: "MoveCache.pdf",
        filePath: "/docs/MoveCache.pdf",
        sha256: "mc1",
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

    mockIPC((cmd, args) => {
      if (cmd === "material_list") return [...standaloneFiles];
      if (cmd === "course_list") {
        return [
          {
            id: "c_target",
            title: "Target Course",
            description: null,
            isImplicit: false,
            materialCount: 0,
            createdAt: 1000,
            updatedAt: 1000,
          },
        ];
      }
      if (cmd === "material_move_to_course") {
        const { materialId, targetCourseId } = args as {
          materialId: string;
          targetCourseId: string;
        };
        standaloneFiles = standaloneFiles.filter((m) => m.id !== materialId);
        return { id: materialId, courseId: targetCourseId };
      }
      return undefined;
    });

    renderWithProviders(<SingleFilePage />, { route: "/files", path: "/files" });
    await screen.findByText("MoveCache.pdf");

    invalidateSpy.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "移入" }));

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
});
