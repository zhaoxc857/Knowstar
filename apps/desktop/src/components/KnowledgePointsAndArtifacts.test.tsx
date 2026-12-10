import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { save } from "@tauri-apps/plugin-dialog";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { Route, useLocation, useParams } from "react-router";
import { ArtifactDetailPage } from "@/features/artifacts/ArtifactDetailPage";
import { PlanDetailPage } from "@/features/plans/PlanDetailPage";
import type { AgentSessionStartInput } from "@/lib/agentIpc";
import type {
  ArtifactDetail,
  ArtifactSummary,
  Course,
  ExportArtifactRequest,
  ExportToolsStatus,
  KnowledgePointView,
  Material,
  ResolvedChunk,
  StudyPlan,
} from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { ArtifactsPanel } from "./ArtifactsPanel";
import { KnowledgePointsPanel } from "./KnowledgePointsPanel";

function ReaderSpy() {
  const { materialId } = useParams<{ materialId: string }>();
  const loc = useLocation();
  return (
    <div data-testid="kp-reader-spy">
      {materialId}
      {loc.search}
    </div>
  );
}

describe("KnowledgePointsPanel, ArtifactsPanel & ArtifactDetailPage", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
  });

  it("deduplicates cross-course knowledge points, resolves prereq titles, and jumps to cited chunk", async () => {
    const kp1: KnowledgePointView = {
      id: "kp_1",
      courseId: "c1",
      materialId: "m1",
      sectionId: "s1",
      title: "Determinant",
      summary: "Scalar invariant of a square matrix.",
      difficulty: 2,
      importance: 5,
      tags: ["matrix", "algebra"],
      chunkIds: ["ck_det"],
      prereqIds: [],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const kp2: KnowledgePointView = {
      id: "kp_2",
      courseId: "c2",
      materialId: "m2",
      sectionId: "s2",
      title: "Characteristic Polynomial",
      summary: "Roots of det(A - lambda I) = 0 give eigenvalues.",
      difficulty: 3,
      importance: 5,
      tags: ["eigen"],
      chunkIds: ["ck_char"],
      prereqIds: ["kp_1"],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const chunk: ResolvedChunk = {
      chunkId: "ck_char",
      materialId: "m2",
      materialTitle: "Eigenvalues.pdf",
      sectionId: "s2",
      sectionTitle: "Eigenvalue Definition",
      pageStart: 9,
      pageEnd: 9,
      bboxJson: null,
      snippet: "det(A - lambda I) = 0",
    };

    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") {
        const { materialId } = args as { materialId: string | null };
        // Return kp_1 for both m1 and m2 to verify deduplication by kp.id
        if (materialId === "m1") return [kp1];
        if (materialId === "m2") return [kp1, kp2];
        return [];
      }
      if (cmd === "chunks_resolve") {
        return [chunk];
      }
      return undefined;
    });

    renderWithProviders(<KnowledgePointsPanel materialIds={["m1", "m2"]} />, {
      route: "/plans/p1",
      path: "/plans/:planId",
      extraRoutes: [
        <Route key="reader" path="/reader/:materialId" element={<ReaderSpy />} />,
      ],
    });

    expect(await screen.findByText("Characteristic Polynomial")).toBeInTheDocument();
    expect(screen.getAllByTestId(/^kp-card-/)).toHaveLength(2);
    expect(screen.getByTestId("kp-card-kp_2")).toHaveTextContent("前置知识: Determinant");

    // Load source chunks and click to navigate
    const card2 = screen.getByTestId("kp-card-kp_2");
    fireEvent.click(card2.querySelector("button")!);
    const sourceBtn = await screen.findByText("Eigenvalues.pdf · Eigenvalue Definition · 第 9 页");
    fireEvent.click(sourceBtn);

    const spy = await screen.findByTestId("kp-reader-spy");
    expect(spy).toHaveTextContent("m2?page=9&chunkId=ck_char");
  });

  it("lists and deletes artifacts in ArtifactsPanel, and renders DocRenderer in ArtifactDetailPage", async () => {
    let list: ArtifactSummary[] = [
      {
        id: "art_1",
        courseId: "c1",
        materialId: null,
        planId: null,
        taskId: "t1",
        skillId: "ks.learn.lecture-notes",
        stage: "learn",
        outputType: "document",
        title: "Chapter 1 Lecture Notes",
        outLang: "zh-CN",
        detailTier: "standard",
        createdAt: 1700000000000,
        updatedAt: 1700000000000,
      },
    ];
    const detail: ArtifactDetail = {
      summary: list[0],
      contentMd: "# Chapter 1\n\nKey theorem [[cite:ck_art|p.5]].\n\n> [!NOTE]\n> Remember this.",
      sectionIds: ["s1"],
      citations: {
        ck_art: {
          chunkId: "ck_art",
          materialId: "m1",
          materialTitle: "Textbook.pdf",
          sectionId: "s1",
          sectionTitle: "Chapter 1",
          pageStart: 5,
          pageEnd: 5,
          bboxJson: null,
          snippet: "Every finite-dimensional vector space has a basis.",
        },
      },
      metadataJson: "{}",
    };

    mockIPC((cmd, args) => {
      if (cmd === "artifacts_list") return [...list];
      if (cmd === "artifact_delete") {
        const { artifactId } = args as { artifactId: string };
        list = list.filter((a) => a.id !== artifactId);
        return undefined;
      }
      if (cmd === "artifact_get") return detail;
      return undefined;
    });

    const { unmount } = renderWithProviders(<ArtifactsPanel courseId="c1" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    await screen.findByText("Chapter 1 Lecture Notes");
    fireEvent.click(screen.getByLabelText("删除"));
    fireEvent.click(await screen.findByTestId("confirm-modal-confirm"));
    await waitFor(() =>
      expect(screen.queryByText("Chapter 1 Lecture Notes")).not.toBeInTheDocument(),
    );
    unmount();

    renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art_1",
      path: "/artifacts/:artifactId",
    });

    await screen.findByTestId("artifact-detail-page");
    expect(screen.getByTestId("doc-renderer")).toHaveTextContent("Key theorem");
    expect(screen.getByTestId("citation-link-trigger")).toHaveTextContent("[p.5]");
    expect(screen.getByTestId("doc-callout-note")).toHaveTextContent("Remember this.");
  });

  it("queries per-material KPs when both courseId and cross-course materialIds are set on a plan", async () => {
    const kpCourse1: KnowledgePointView = {
      id: "kp_c1",
      courseId: "c1",
      materialId: "m1",
      sectionId: "s1",
      title: "Vector Space",
      summary: "Linear combinations and span.",
      difficulty: 2,
      importance: 5,
      tags: ["algebra"],
      chunkIds: [],
      prereqIds: [],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const kpCourse2: KnowledgePointView = {
      id: "kp_c2",
      courseId: "c2",
      materialId: "m2",
      sectionId: "s2",
      title: "Bayes Theorem",
      summary: "Posterior probability update rule.",
      difficulty: 3,
      importance: 5,
      tags: ["probability"],
      chunkIds: [],
      prereqIds: [],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const kpOtherInCourse1: KnowledgePointView = {
      id: "kp_other_c1",
      courseId: "c1",
      materialId: "m_unlinked",
      sectionId: null,
      title: "Unlinked Material KP",
      summary: "Should not appear when plan links specific materialIds.",
      difficulty: 1,
      importance: 1,
      tags: [],
      chunkIds: [],
      prereqIds: [],
      createdAt: 1000,
      updatedAt: 1000,
    };

    const plan: StudyPlan = {
      id: "p_cross",
      title: "Finals Prep",
      goal: "Cover algebra and probability",
      deadline: null,
      courseId: "c1",
      materialIds: ["m1", "m2"],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const courses: Course[] = [
      {
        id: "c1",
        title: "Linear Algebra",
        description: "",
        isImplicit: false,
        materialCount: 1,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];
    const materials: Material[] = [
      {
        id: "m1",
        courseId: "c1",
        kind: "pdf",
        title: "LA.pdf",
        filePath: "/la.pdf",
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
      {
        id: "m2",
        courseId: "c2",
        kind: "pdf",
        title: "Prob.pdf",
        filePath: "/prob.pdf",
        sha256: "h2",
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

    const kpCalls: Array<{ courseId?: string | null; materialId?: string | null }> = [];
    mockIPC((cmd, args) => {
      if (cmd === "plan_list") return [plan];
      if (cmd === "course_list") return courses;
      if (cmd === "material_list") return materials;
      if (cmd === "knowledge_points_list") {
        const req = args as { courseId?: string | null; materialId?: string | null };
        kpCalls.push(req);
        if (req.materialId === "m1") return [kpCourse1];
        if (req.materialId === "m2") return [kpCourse1, kpCourse2];
        if (req.courseId === "c1") return [kpCourse1, kpOtherInCourse1];
        return [];
      }
      return undefined;
    });

    renderWithProviders(<PlanDetailPage />, {
      route: "/plans/p_cross?tab=knowledgePoints",
      path: "/plans/:planId",
    });

    expect(await screen.findByText("Vector Space")).toBeInTheDocument();
    expect(screen.getByText("Bayes Theorem")).toBeInTheDocument();
    expect(screen.queryByText("Unlinked Material KP")).not.toBeInTheDocument();
    expect(kpCalls.some((c) => c.courseId === "c1")).toBe(false);
    expect(kpCalls).toContainEqual({ courseId: null, materialId: "m1" });
    expect(kpCalls).toContainEqual({ courseId: null, materialId: "m2" });
  });

  it("opens ExportModal for single artifact from ArtifactDetailPage and multi-artifact from ArtifactsPanel", async () => {
    const art1: ArtifactSummary = {
      id: "art_1",
      courseId: "c1",
      materialId: null,
      planId: null,
      taskId: "t1",
      skillId: "ks.learn.lecture-notes",
      stage: "learn",
      outputType: "document",
      title: "Part 1 Notes",
      outLang: "zh-CN",
      detailTier: "standard",
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };
    const art2: ArtifactSummary = {
      ...art1,
      id: "art_2",
      title: "Part 2 Notes",
    };
    const detail: ArtifactDetail = {
      summary: art1,
      contentMd: "# Part 1\n\nBody.",
      sectionIds: ["s1"],
      citations: {},
      metadataJson: "{}",
    };
    const toolsReady: ExportToolsStatus = {
      pandocAvailable: true,
      pandocPath: "pandoc",
      pandocVersion: "3.10.1",
      typstAvailable: true,
      typstPath: "typst",
      typstVersion: "0.15.1",
      fontsAvailable: true,
      cjkFonts: ["Noto Sans SC"],
    };

    const exportCalls: ExportArtifactRequest[] = [];
    vi.mocked(save).mockResolvedValue("C:\\exports\\out.md");

    mockIPC((cmd, args) => {
      if (cmd === "artifacts_list") return [art1, art2];
      if (cmd === "artifact_get") return detail;
      if (cmd === "export_check_tools") return toolsReady;
      if (cmd === "export_artifact") {
        const { req } = args as { req: ExportArtifactRequest };
        exportCalls.push(req);
        return {
          outputPath: req.outputPath,
          format: req.format,
          bytesWritten: 512,
          artifactCount: req.artifactIds.length,
          missingCitations: 0,
          warnings: [],
        };
      }
      return undefined;
    });

    // 1. Multi-artifact and per-card export in ArtifactsPanel
    const { unmount } = renderWithProviders(<ArtifactsPanel courseId="c1" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    await screen.findByText("Part 1 Notes");
    fireEvent.click(screen.getByTestId("artifact-select-art_1"));
    fireEvent.click(screen.getByTestId("artifact-select-art_2"));
    fireEvent.click(screen.getByTestId("artifacts-export-selected-btn"));

    await screen.findByTestId("export-modal");
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await screen.findByTestId("export-success");
    expect(exportCalls[0].artifactIds).toEqual(["art_1", "art_2"]);

    fireEvent.click(screen.getByTestId("export-cancel-btn"));
    fireEvent.click(screen.getByTestId("artifact-export-art_1"));
    await screen.findByTestId("export-modal");
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await screen.findByTestId("export-success");
    expect(exportCalls[1].artifactIds).toEqual(["art_1"]);
    unmount();

    // 2. Single-artifact export from ArtifactDetailPage
    renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art_1",
      path: "/artifacts/:artifactId",
    });

    await screen.findByTestId("artifact-detail-page");
    fireEvent.click(screen.getByTestId("artifact-export-btn"));
    await screen.findByTestId("export-modal");
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await screen.findByTestId("export-success");
    expect(exportCalls[2].artifactIds).toEqual(["art_1"]);
  });

  it("falls back safely in ArtifactDetailPage when history stack is empty", async () => {
    const planArtifact: ArtifactDetail = {
      summary: {
        id: "art_plan",
        courseId: null,
        materialId: null,
        planId: "plan_9",
        taskId: "t1",
        skillId: "ks.learn.lecture-notes",
        stage: "learn",
        outputType: "document",
        title: "Plan Notes",
        outLang: "zh-CN",
        detailTier: "standard",
        createdAt: 1000,
        updatedAt: 1000,
      },
      contentMd: "# Plan Notes",
      sectionIds: [],
      citations: {},
      metadataJson: "{}",
    };

    mockIPC((cmd) => {
      if (cmd === "artifact_get") return planArtifact;
      return undefined;
    });

    function PlanSpy() {
      const loc = useLocation();
      return <div data-testid="plan-fallback">{loc.pathname}{loc.search}</div>;
    }

    renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art_plan",
      path: "/artifacts/:artifactId",
      extraRoutes: [
        <Route key="plan" path="/plans/:planId" element={<PlanSpy />} />,
      ],
    });

    await screen.findByTestId("artifact-detail-page");
    fireEvent.click(screen.getByRole("button", { name: "返回" }));
    expect(await screen.findByTestId("plan-fallback")).toHaveTextContent("/plans/plan_9?tab=artifacts");
  });

  it("falls back to Research Hub routes instead of __research_library__ for research artifacts", async () => {
    const projPaperArtifact: ArtifactDetail = {
      summary: {
        id: "art_res_proj",
        courseId: "__research_library__",
        materialId: "m_paper_1",
        planId: null,
        taskId: "t_r1",
        skillId: "ks.research.three-pass",
        stage: "research",
        outputType: "document",
        title: "Three-Pass Notes",
        outLang: "zh-CN",
        detailTier: "standard",
        createdAt: 1000,
        updatedAt: 1000,
      },
      contentMd: "# Three Pass",
      sectionIds: [],
      citations: {},
      metadataJson: JSON.stringify({ researchProjectId: "proj_7", paperId: "paper_3" }),
    };

    mockIPC((cmd) => {
      if (cmd === "artifact_get") return projPaperArtifact;
      return undefined;
    });

    function ResearchSpy() {
      const loc = useLocation();
      return <div data-testid="research-fallback">{loc.pathname}</div>;
    }

    const first = renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art_res_proj",
      path: "/artifacts/:artifactId",
      extraRoutes: [
        <Route key="res-proj" path="/research/:projectId" element={<ResearchSpy />} />,
        <Route key="res-home" path="/research" element={<ResearchSpy />} />,
      ],
    });

    await screen.findByTestId("artifact-detail-page");
    fireEvent.click(screen.getByRole("button", { name: "返回" }));
    expect(await screen.findByTestId("research-fallback")).toHaveTextContent("/research/proj_7");
    first.unmount();

    const standalonePaperArtifact: ArtifactDetail = {
      ...projPaperArtifact,
      summary: { ...projPaperArtifact.summary, id: "art_res_solo" },
      metadataJson: JSON.stringify({ paperId: "paper_3" }),
    };
    mockIPC((cmd) => {
      if (cmd === "artifact_get") return standalonePaperArtifact;
      return undefined;
    });

    renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art_res_solo",
      path: "/artifacts/:artifactId",
      extraRoutes: [
        <Route key="res-home" path="/research" element={<ResearchSpy />} />,
      ],
    });

    await screen.findByTestId("artifact-detail-page");
    fireEvent.click(screen.getByRole("button", { name: "返回" }));
    expect(await screen.findByTestId("research-fallback")).toHaveTextContent("/research");
  });

  it("launches Feynman Examiner in Transfer Defense mode from KnowledgePointsPanel (R2-04)", async () => {
    const prereqKp: KnowledgePointView = {
      id: "kp_pre",
      courseId: "c1",
      materialId: "m1",
      sectionId: "s1",
      title: "Orthogonal Matrices",
      summary: "Q^T Q = I.",
      difficulty: 2,
      importance: 4,
      tags: ["linear-algebra"],
      chunkIds: [],
      prereqIds: [],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const targetKp: KnowledgePointView = {
      id: "kp_svd_def",
      courseId: "c1",
      materialId: "m1",
      sectionId: "s2",
      title: "Singular Value Decomposition",
      summary: "Factorization A = U Sigma V^T for rectangular matrices.",
      difficulty: 4,
      importance: 5,
      tags: ["svd"],
      chunkIds: ["ck_svd"],
      prereqIds: ["kp_pre"],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const startCalls: AgentSessionStartInput[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "knowledge_points_list") return [prereqKp, targetKp];
      if (cmd === "agent_session_start") {
        const input = (args as { input: AgentSessionStartInput }).input;
        startCalls.push(input);
        return {
          session: {
            id: "sess_td_kp",
            title: "Transfer Defense",
            scopeType: "kp",
            scopeId: targetKp.id,
            materialId: "m1",
            kpId: targetKp.id,
            mistakeId: null,
            artifactId: null,
            providerId: null,
            modelId: null,
            createdAt: "2026-01-01T00:00:00.000Z",
            updatedAt: "2026-01-01T00:00:00.000Z",
          },
          agentId: "feynman-examiner",
          agentName: "费曼互教考官",
          messages: [
            {
              id: "msg_td_1",
              sessionId: "sess_td_kp",
              role: "assistant",
              content: "请开始你的跨知识点迁移答辩。",
              citations: [],
              citationsJson: "[]",
              contextSnippet: null,
              tokenIn: 10,
              tokenOut: 10,
              createdAt: "2026-01-01T00:00:01.000Z",
            },
          ],
          phase: "elicit_explanation",
          phaseTitle: "引导费曼复述",
          hintLevel: 0,
          maxHintLevel: 0,
          turnCount: 0,
          completed: false,
          revealUnlocked: false,
          canUnlockReveal: false,
          toolEvents: [],
          summary: null,
          mistakeId: null,
          flawedRule: null,
          invariantRule: null,
          mistakeResolved: false,
          verifiedByAttemptId: null,
          defenseMode: true,
        };
      }
      return undefined;
    });

    renderWithProviders(<KnowledgePointsPanel courseId="c1" />);
    const btn = await screen.findByTestId("kp-transfer-defense-btn-kp_svd_def");
    expect(btn).toHaveTextContent("迁移答辩模式");
    fireEvent.click(btn);

    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    expect(await screen.findByTestId("feynman-defense-mode-badge")).toBeInTheDocument();
    await waitFor(() => expect(startCalls).toHaveLength(1));
    expect(startCalls[0].agentId).toBe("feynman-examiner");
    expect(startCalls[0].defenseMode).toBe(true);
    expect(startCalls[0].kpId).toBe("kp_svd_def");
    expect(startCalls[0].transferContext).toContain("Singular Value Decomposition");
    expect(startCalls[0].transferContext).toContain("Orthogonal Matrices");
  });
});
