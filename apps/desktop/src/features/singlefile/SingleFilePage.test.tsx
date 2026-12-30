import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route, useLocation } from "react-router";
import { api, type Course, type Material } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { HomePage } from "@/features/home/HomePage";
import { SingleFilePage } from "./SingleFilePage";

describe("SingleFilePage & HomePage Quick Import", () => {
  afterEach(() => {
    clearMocks();
    window.localStorage.removeItem("knowstar.panel.home.hideEmpty");
    vi.restoreAllMocks();
  });

  function standalone(id: string, courseId: string): Material {
    return {
      id, courseId, kind: "pdf", title: id, filePath: id, sha256: id, pageCount: 1,
      parseStatus: "ready", lang: null, visionUsed: false, visionSkippedReason: null,
      warnings: [], createdAt: 1, updatedAt: 1,
    };
  }

  function renderReview(search: string, cached?: Material[]) {
    const files = [standalone("first", "other"), standalone("second", "legacy")];
    const list = vi.spyOn(api, "materialList").mockResolvedValue([
      ...files, standalone("third", "shared"), standalone("fourth", "shared"),
    ]);
    vi.spyOn(api, "courseList").mockResolvedValue([{
      id: "explicit", title: "Course", description: null, isImplicit: false,
      materialCount: 1, createdAt: 1, updatedAt: 1,
    }]);
    const due = vi.spyOn(api, "reviewDueCards").mockImplementation(async (params) => [{
      id: params?.materialId ?? "old-card", courseId: params?.courseId ?? "",
      flashcardId: null, kpId: null, front: "Card for " + (params?.materialId ?? "legacy"),
      back: "Answer", tags: [], state: "new", reps: 0, lapses: 0, stability: 0,
      difficulty: 0, dueAt: 1, lastReviewAt: null, createdAt: 1, updatedAt: 1,
    }]);
    const cards = vi.spyOn(api, "flashcardsList").mockResolvedValue([]);
    const guides = vi.spyOn(api, "artifactsList").mockResolvedValue([]);
    mockIPC(() => []);
    function Location() {
      return <div data-testid="url">{useLocation().search}</div>;
    }
    const qc = new QueryClient({ defaultOptions: { queries: { staleTime: 15_000, retry: false } } });
    if (cached) qc.setQueryData(["materials", { onlyImplicit: true }], cached);
    renderWithProviders(
      <QueryClientProvider client={qc}>
        <Location />
        <SingleFilePage />
      </QueryClientProvider>,
      { route: "/files?" + search, path: "/files" },
    );
    return { list, due, cards, guides };
  }

  it.each(["file", "tab"])("uses the unique implicit course queue only until the next %s selection", async (change) => {
    const { list, due, cards, guides } = renderReview("tab=review&courseId=legacy");
    expect(await screen.findByLabelText("当前操作的资料")).toHaveValue("second");
    expect(list).toHaveBeenCalledWith({ onlyImplicit: true });
    expect(await screen.findByTestId("review-card-old-card")).toHaveTextContent("Card for legacy");
    expect(due.mock.calls).toEqual([[{ courseId: "legacy", planId: null, limit: 1000 }]]);
    expect(cards.mock.calls).toEqual([[{ courseId: "legacy", materialId: "second", planId: null }]]);
    expect(guides).toHaveBeenCalledWith(expect.objectContaining({ courseId: null, materialId: "second" }));

    if (change === "file") {
      fireEvent.change(screen.getByLabelText("当前操作的资料"), { target: { value: "first" } });
    } else {
      fireEvent.click(screen.getByTestId("single-file-tab-generate"));
      expect(screen.getByTestId("url")).not.toHaveTextContent("courseId");
      fireEvent.click(screen.getByTestId("single-file-tab-review"));
    }
    const materialId = change === "file" ? "first" : "second";
    const courseId = change === "file" ? "other" : "legacy";
    await screen.findByTestId("review-card-" + materialId);
    expect(screen.queryByTestId("review-card-old-card")).not.toBeInTheDocument();
    expect(screen.getByTestId("url")).not.toHaveTextContent("courseId");
    expect(screen.getByTestId("url")).toHaveTextContent("materialId=" + materialId);
    expect(due).toHaveBeenLastCalledWith({ courseId, materialId, planId: null, limit: 1000 });
    expect(cards).toHaveBeenLastCalledWith({ courseId, materialId, planId: null });
  });

  it.each(["missing", "shared", "explicit", "legacy&courseId=other", "legacy&materialId="])(
    "does not guess a review scope for courseId=%s", async (courseId) => {
      const { due, cards } = renderReview("tab=review&courseId=" + courseId);
      expect(await screen.findByLabelText("当前操作的资料")).toHaveValue("");
      expect(due).not.toHaveBeenCalled();
      expect(cards).not.toHaveBeenCalled();
    },
  );

  it("revalidates a cached implicit membership before opening a course queue", async () => {
    const { list, due, cards } = renderReview("tab=review&courseId=explicit", [standalone("moved", "explicit")]);
    await screen.findByRole("option", { name: /second/ });
    expect(list).toHaveBeenCalledWith({ onlyImplicit: true });
    expect(due).not.toHaveBeenCalled();
    expect(cards).not.toHaveBeenCalled();
  });

  it("keeps a specified material scoped even with a valid implicit course parameter", async () => {
    const { due, cards } = renderReview("tab=review&courseId=legacy&materialId=first");
    await screen.findByTestId("review-card-first");
    expect(due.mock.calls).toEqual([[{ courseId: "other", materialId: "first", planId: null, limit: 1000 }]]);
    expect(cards.mock.calls).toEqual([[{ courseId: "other", materialId: "first", planId: null }]]);
  });

  it("submits one atomic bundle, replays only unchanged requests and opens the created course", async () => {
    vi.spyOn(api, "materialList").mockResolvedValue([]);
    vi.spyOn(api, "courseList").mockResolvedValue([]);
    vi.spyOn(api, "materialScanPaths").mockResolvedValue(["A", "B", "C"]);
    vi.spyOn(api, "materialImport").mockImplementation(async ({ path }) => {
      if (path === "B") throw new Error("failed");
      return {
        id: path, courseId: "single-" + path, kind: "pdf", title: path, filePath: path,
        sha256: path, pageCount: 1, parseStatus: "ready", lang: null,
        visionUsed: false, visionSkippedReason: null, warnings: [], createdAt: 1, updatedAt: 1,
      };
    });
    const create = vi.spyOn(api, "courseCreate").mockRejectedValue(new Error("legacy"));
    const move = vi.spyOn(api, "materialMoveToCourse");
    const bundle = vi.spyOn(api, "reviewBundleCreate")
      .mockRejectedValueOnce(new Error("lost"))
      .mockRejectedValueOnce(new Error("retry"))
      .mockResolvedValue({
        id: "digital", title: "Digital", description: null, isImplicit: false,
        materialCount: 2, createdAt: 1, updatedAt: 1,
      });
    function Destination() {
      const location = useLocation();
      return <div>{location.pathname + location.search}</div>;
    }
    renderWithProviders(<SingleFilePage />, {
      route: "/files", path: "/files",
      extraRoutes: [<Route key="result" path="/courses/:courseId" element={<Destination />} />],
    });
    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "deck" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    fireEvent.click(await screen.findByTestId("import-generate-review-doc-btn"));
    const confirm = await screen.findByTestId("bundle-course-review-confirm");
    fireEvent.submit(confirm.closest("form")!);
    fireEvent.submit(confirm.closest("form")!);
    await waitFor(() => expect(bundle).toHaveBeenCalledTimes(1));
    expect(bundle.mock.calls[0][0]).toEqual({
      requestId: expect.any(String), title: "A", materialIds: ["A", "C"],
    });
    await waitFor(() => expect(confirm).toBeEnabled());
    fireEvent.click(confirm);
    await waitFor(() => expect(bundle).toHaveBeenCalledTimes(2));
    expect(bundle.mock.calls[1][0]).toEqual(bundle.mock.calls[0][0]);
    await waitFor(() => expect(confirm).toBeEnabled());
    const title = within(screen.getByTestId("bundle-course-review-form")).getByRole("textbox");
    fireEvent.change(title, { target: { value: " Digital " } });
    fireEvent.click(confirm);
    await screen.findByText("/courses/digital?openReviewDoc=1");
    expect(bundle.mock.calls[2][0].requestId).not.toEqual(bundle.mock.calls[0][0].requestId);
    expect(bundle.mock.calls[2][0].title).toBe("Digital");
    expect(create).not.toHaveBeenCalled();
    expect(move).not.toHaveBeenCalled();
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

    window.localStorage.setItem("knowstar.panel.home.hideEmpty", "0");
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
    expect(screen.queryByRole("button", { name: "移入" })).toBeNull();
    const manage = screen.getByTestId("standalone-manage-m2");
    fireEvent.click(manage);
    expect(manage).toHaveAttribute("aria-expanded", "true");
    fireEvent.keyDown(screen.getByRole("button", { name: "移入" }), { key: "Escape" });
    expect(manage).toHaveFocus();
    expect(manage).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(manage);
    fireEvent.click(screen.getByRole("button", { name: "移入" }));
    await waitFor(() => expect(screen.queryByText("CheatSheet.txt")).not.toBeInTheDocument());

    // Promote first file to a course
    fireEvent.click(screen.getByTestId("standalone-manage-m1"));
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

    fireEvent.click(screen.getByTestId("standalone-manage-m_sf"));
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

    fireEvent.click(screen.getByTestId("standalone-manage-m_err_clear"));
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
    fireEvent.click(screen.getByTestId("standalone-manage-m_sf_2"));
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
    fireEvent.click(screen.getByTestId("standalone-manage-m_move_cache"));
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

  it("auto-collapses Smart Import Capsule when ready files exist, toggles expand/collapse, auto-expands on dragover/change, and filters by file kind", async () => {
    const standaloneFiles: Material[] = [
      {
        id: "m_pdf",
        courseId: "c_imp_pdf",
        kind: "pdf",
        title: "Notes.pdf",
        filePath: "/docs/Notes.pdf",
        sha256: "k1",
        pageCount: 10,
        parseStatus: "ready",
        lang: "en",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "m_pptx",
        courseId: "c_imp_pptx",
        kind: "pptx",
        title: "Deck.pptx",
        filePath: "/docs/Deck.pptx",
        sha256: "k2",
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
        id: "m_md",
        courseId: "c_imp_md",
        kind: "md",
        title: "Notes.md",
        filePath: "/docs/Notes.md",
        sha256: "k3",
        pageCount: 3,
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
      if (cmd === "material_list") return standaloneFiles;
      if (cmd === "course_list") return [];
      return undefined;
    });

    renderWithProviders(<SingleFilePage />, { route: "/files", path: "/files" });
    await screen.findByText("Notes.pdf");

    const capsule = screen.getByTestId("single-file-import-capsule");
    const toggle = screen.getByTestId("single-file-import-toggle");
    expect(capsule).toHaveAttribute("data-collapsed", "true");
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(capsule).toHaveTextContent("33");

    // MaterialImportPanel stays mounted in DOM without aria-hidden
    const panel = screen.getByTestId("material-import-panel");
    expect(panel).toBeInTheDocument();
    expect(panel.closest("[aria-hidden='true']")).toBeNull();

    // Manual toggle expand -> collapse
    fireEvent.click(toggle);
    expect(capsule).toHaveAttribute("data-collapsed", "false");
    expect(toggle).toHaveAttribute("aria-expanded", "true");

    fireEvent.click(toggle);
    expect(capsule).toHaveAttribute("data-collapsed", "true");

    // Dragover auto-expands
    fireEvent.dragOver(capsule);
    expect(capsule).toHaveAttribute("data-collapsed", "false");

    // Collapse again, then fireEvent.change on path input inside MaterialImportPanel auto-expands
    fireEvent.click(toggle);
    expect(capsule).toHaveAttribute("data-collapsed", "true");
    fireEvent.change(within(panel).getByLabelText("文件路径"), {
      target: { value: "C:\\docs\\new.pdf" },
    });
    expect(capsule).toHaveAttribute("data-collapsed", "false");

    // Kind filters: pdf / slides / docs / all
    fireEvent.click(screen.getByTestId("single-file-filter-pdf"));
    expect(screen.getByTestId("standalone-file-m_pdf")).toBeInTheDocument();
    expect(screen.queryByTestId("standalone-file-m_pptx")).not.toBeInTheDocument();
    expect(screen.queryByTestId("standalone-file-m_md")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("single-file-filter-slides"));
    expect(screen.getByTestId("standalone-file-m_pptx")).toBeInTheDocument();
    expect(screen.queryByTestId("standalone-file-m_pdf")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("single-file-filter-docs"));
    expect(screen.getByTestId("standalone-file-m_md")).toBeInTheDocument();
    expect(screen.queryByTestId("standalone-file-m_pptx")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("single-file-filter-all"));
    expect(screen.getByTestId("standalone-file-m_pdf")).toBeInTheDocument();
    expect(screen.getByTestId("standalone-file-m_pptx")).toBeInTheDocument();
    expect(screen.getByTestId("standalone-file-m_md")).toBeInTheDocument();
  });
});
