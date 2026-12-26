import { clearMocks } from "@tauri-apps/api/mocks";
import { open } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { Route } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import {
  api,
  type ArtifactDetail,
  type ArtifactSummary,
  type Course,
  type Material,
  type ReviewSkillRecommendation,
  type SkillView,
  type TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { ReviewStudioPage } from "./ReviewStudioPage";

const SKILLS: SkillView[] = [
  {
    id: "ks.review.study-guide",
    version: "1.0.0",
    source: "builtin",
    stage: "review",
    scope: ["course", "plan", "material"],
    name: { "zh-CN": "全套复习文档", "en-US": "Comprehensive Study Guide" },
    description: { "zh-CN": "系统汇总复习文档", "en-US": "Structured study guide" },
    params: { detail: { values: ["brief", "standard", "deep"] } },
    outputType: "document",
    enabled: true,
  },
  {
    id: "ks.community.mermaid-diagrams",
    version: "1.0.0",
    source: "community",
    stage: "any",
    scope: ["course", "plan", "material"],
    name: { "zh-CN": "Mermaid 知识图谱", "en-US": "Mermaid Diagrams" },
    description: { "zh-CN": "自动绘制知识导图", "en-US": "Visual concept maps" },
    params: {},
    outputType: "document",
    enabled: true,
  },
];

const RECOMMENDATION: ReviewSkillRecommendation = {
  primarySkillId: "ks.review.study-guide",
  primaryReason: "最适合多份课件综合复习",
  recommendedDetail: "standard",
  primaryCandidates: [
    {
      skillId: "ks.review.study-guide",
      name: "全套复习文档",
      source: "builtin",
      enabled: true,
      autoSelected: true,
      reason: "最适合多份课件综合复习",
      score: 100,
    },
  ],
  addonCandidates: [
    {
      skillId: "ks.community.mermaid-diagrams",
      name: "Mermaid 知识图谱",
      source: "community",
      enabled: true,
      autoSelected: true,
      reason: "串联跨章节知识脉络",
      score: 90,
    },
  ],
  scopeStats: {
    materialCount: 2,
    totalPages: 64,
    sectionCount: 8,
    kinds: ["pptx"],
    hasFormulas: true,
    weakKpCount: 0,
    openMistakeCount: 0,
  },
};

const SAMPLE_ARTIFACT_SUMMARY: ArtifactSummary = {
  id: "art_rev_1",
  taskId: "task_1",
  courseId: "c_new",
  materialId: null,
  planId: null,
  skillId: "ks.review.study-guide",
  stage: "review",
  outputType: "document",
  title: "计算机网络期末复习文档",
  outLang: "zh-CN",
  detailTier: "standard",
  createdAt: 2000,
  updatedAt: 2000,
};

const SAMPLE_ARTIFACT_DETAIL: ArtifactDetail = {
  summary: SAMPLE_ARTIFACT_SUMMARY,
  contentMd: "# 计算机网络核心复习\n\nTCP 三次握手与拥塞控制要点总结。",
  sectionIds: [],
  citations: {},
  metadataJson: "{}",
};

describe("ReviewStudioPage", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("auto-creates a review workspace on folder import, recommends Skills inline, starts generation, and previews artifacts", async () => {
    const courses: Course[] = [];
    const materialsByCourse: Record<string, Material[]> = {};
    const artifactsByCourse: Record<string, ArtifactSummary[]> = {};

    vi.spyOn(api, "courseList").mockImplementation(async () => [...courses]);
    const createCourseSpy = vi.spyOn(api, "courseCreate").mockImplementation(async (title) => {
      const created: Course = {
        id: "c_new",
        title,
        description: null,
        isImplicit: false,
        materialCount: 0,
        createdAt: 1000,
        updatedAt: 1000,
      };
      courses.push(created);
      materialsByCourse[created.id] = [];
      artifactsByCourse[created.id] = [SAMPLE_ARTIFACT_SUMMARY];
      return created;
    });
    vi.spyOn(api, "materialList").mockImplementation(async (params) => {
      const cid = params?.courseId ?? "";
      return [...(materialsByCourse[cid] ?? [])];
    });
    vi.spyOn(api, "materialGet").mockImplementation(async (id) => ({
      material: (materialsByCourse["c_new"] ?? []).find((m) => m.id === id)!,
      sections: [],
      slideImages: [],
    }));
    vi.spyOn(api, "materialScanPaths").mockResolvedValue([
      "C:\\slides\\cn\\Lecture01.pptx",
      "C:\\slides\\cn\\Lecture02.pptx",
    ]);
    vi.spyOn(api, "materialImport").mockImplementation(async (params) => {
      const cid = params.courseId ?? "c_new";
      const list = materialsByCourse[cid] ?? [];
      const idx = list.length + 1;
      const mat: Material = {
        id: `mat_${idx}`,
        courseId: cid,
        kind: "pptx",
        title: `Lecture0${idx}.pptx`,
        filePath: params.path,
        sha256: `sha_${idx}`,
        pageCount: 32,
        parseStatus: "ready",
        lang: "zh",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1000 + idx,
        updatedAt: 1000 + idx,
      };
      materialsByCourse[cid] = [...list, mat];
      return mat;
    });
    vi.spyOn(api, "skillList").mockResolvedValue(SKILLS);
    vi.spyOn(api, "skillRecommendForReview").mockResolvedValue(RECOMMENDATION);
    vi.spyOn(api, "skillEstimateCost").mockResolvedValue({
      promptTokens: 2000,
      completionTokens: 1500,
      estimatedCostCny: 0.012,
      currency: "CNY",
      stepCount: 3,
      roleUsed: "generation",
      modelUsed: "deepseek-chat",
      isDeepseekPricing: true,
    });
    const startSkillSpy = vi.spyOn(api, "taskStartSkill").mockResolvedValue({
      id: "task_1",
      kind: "skill",
      skillId: "ks.review.study-guide",
      scopeKind: "course",
      scopeId: "c_new",
      title: "计算机网络期末复习文档",
      status: "running",
      totalSteps: 3,
      completedSteps: 0,
      progressPct: 0,
      actualPromptTokens: 0,
      actualCompletionTokens: 0,
      actualCostCny: 0,
      errorCode: null,
      errorMessage: null,
      artifactId: null,
      createdAt: 1500,
      updatedAt: 1500,
    } as TaskView);
    vi.spyOn(api, "artifactsList").mockImplementation(async (params) => {
      const cid = params?.courseId ?? "";
      return [...(artifactsByCourse[cid] ?? [])];
    });
    vi.spyOn(api, "artifactGet").mockResolvedValue(SAMPLE_ARTIFACT_DETAIL);
    vi.spyOn(api, "exportCheckTools").mockResolvedValue({
      pandocAvailable: true,
      pandocPath: "pandoc",
      pandocVersion: "3.1",
      typstAvailable: true,
      typstPath: "typst",
      typstVersion: "0.11",
      fontsAvailable: true,
      cjkFonts: [],
    });

    vi.mocked(open).mockResolvedValueOnce("C:\\slides\\cn");

    renderWithProviders(<ReviewStudioPage />, {
      route: "/review-studio",
      path: "/review-studio",
      extraRoutes: [
        <Route key="reader" path="/reader/:materialId" element={<div>Reader</div>} />,
        <Route key="artifact" path="/artifacts/:artifactId" element={<div>Artifact</div>} />,
        <Route key="course" path="/courses/:courseId" element={<div>Course</div>} />,
      ],
    });

    // Until there is content to act on, the next steps are compact, unboxed hints.
    for (const step of ["generator", "artifacts"]) {
      const hint = await screen.findByTestId(`review-studio-${step}-empty`);
      expect(hint).toBeVisible();
      expect(hint.closest("section")).not.toBeNull();
      expect(hint.closest(".ks-glass-chrome, .ks-glass-surface, .border-dashed")).toBeNull();
    }

    // Type workspace title and click one-click folder import
    fireEvent.change(screen.getByTestId("review-studio-new-name-input"), {
      target: { value: "计算机网络期末复习" },
    });
    fireEvent.click(screen.getByTestId("import-browse-folder-btn"));

    await waitFor(() => expect(createCourseSpy).toHaveBeenCalledWith("计算机网络期末复习", null));
    expect(await screen.findByTestId("review-studio-materials-list")).toHaveTextContent(
      "Lecture01.pptx",
    );
    expect(screen.getByTestId("review-studio-materials-list")).toHaveTextContent("Lecture02.pptx");

    // Step 2 inline generator renders smart skill recommendation automatically
    expect(await screen.findByTestId("review-doc-scope-summary")).toHaveTextContent("64");
    expect(await screen.findByTestId("review-primary-skill-ks.review.study-guide")).toHaveAttribute(
      "aria-pressed",
      "true",
    );

    // Start review document generation
    fireEvent.click(screen.getByTestId("review-doc-start-btn"));
    await waitFor(() => expect(startSkillSpy).toHaveBeenCalledTimes(1));
    expect(startSkillSpy.mock.calls[0][0]).toMatchObject({
      skillId: "ks.review.study-guide",
      scopeKind: "course",
      scopeId: "c_new",
      addonSkillIds: ["ks.community.mermaid-diagrams"],
    });

    // Step 3 displays generated review artifact preview & export button
    const preview = await screen.findByTestId("review-studio-artifact-preview");
    expect(preview).toHaveTextContent("TCP 三次握手与拥塞控制要点总结");
    expect(screen.getByTestId("review-studio-export-btn")).toBeInTheDocument();
  });

  it("auto-collapses Step 1 Smart Import Capsule when opening with pre-existing ready courseware and supports manual toggle & dragover auto-expand", async () => {
    const existingCourse: Course = {
      id: "c_os",
      title: "操作系统期末复习",
      description: null,
      isImplicit: false,
      materialCount: 2,
      createdAt: 1000,
      updatedAt: 1000,
    };
    const existingMaterials: Material[] = [
      {
        id: "m_os_1",
        courseId: "c_os",
        kind: "pdf",
        title: "OS_Ch1.pdf",
        filePath: "C:\\os\\OS_Ch1.pdf",
        sha256: "os1",
        pageCount: 40,
        parseStatus: "ready",
        lang: "zh",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1000,
        updatedAt: 1000,
      },
      {
        id: "m_os_2",
        courseId: "c_os",
        kind: "pptx",
        title: "OS_Ch2.pptx",
        filePath: "C:\\os\\OS_Ch2.pptx",
        sha256: "os2",
        pageCount: 35,
        parseStatus: "ready",
        lang: "zh",
        visionUsed: false,
        visionSkippedReason: null,
        warnings: [],
        createdAt: 1001,
        updatedAt: 1001,
      },
    ];

    vi.spyOn(api, "courseList").mockResolvedValue([existingCourse]);
    vi.spyOn(api, "materialList").mockResolvedValue(existingMaterials);
    vi.spyOn(api, "skillList").mockResolvedValue(SKILLS);
    vi.spyOn(api, "skillRecommendForReview").mockResolvedValue({
      ...RECOMMENDATION,
      scopeStats: {
        ...RECOMMENDATION.scopeStats,
        materialCount: 2,
        totalPages: 75,
      },
    });
    vi.spyOn(api, "skillEstimateCost").mockResolvedValue({
      promptTokens: 2000,
      completionTokens: 1500,
      estimatedCostCny: 0.012,
      currency: "CNY",
      stepCount: 3,
      roleUsed: "generation",
      modelUsed: "deepseek-chat",
      isDeepseekPricing: true,
    });
    vi.spyOn(api, "artifactsList").mockResolvedValue([]);

    renderWithProviders(<ReviewStudioPage />, {
      route: "/review-studio",
      path: "/review-studio",
    });

    // Step 2 inline skill generator renders immediately for pre-existing ready materials
    expect(await screen.findByTestId("review-doc-scope-summary")).toHaveTextContent("75");

    const heading = screen.getByRole("heading", { level: 1 });
    expect(heading.closest("header")).not.toBeNull();
    expect(heading.closest(".ks-glass-header-plinth, .ks-glass-chrome")).toBeNull();

    // Step 1 Smart Import Capsule starts collapsed while keeping MaterialImportPanel mounted
    const capsule = screen.getByTestId("review-studio-import-capsule");
    const toggle = screen.getByTestId("review-studio-import-toggle");
    expect(capsule).toHaveAttribute("data-collapsed", "true");
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(capsule).toHaveTextContent("75");
    expect(screen.getByTestId("material-import-panel")).toBeInTheDocument();

    // Manual toggle expand -> collapse
    fireEvent.click(toggle);
    expect(capsule).toHaveAttribute("data-collapsed", "false");
    expect(toggle).toHaveAttribute("aria-expanded", "true");

    fireEvent.click(toggle);
    expect(capsule).toHaveAttribute("data-collapsed", "true");
    expect(toggle).toHaveAttribute("aria-expanded", "false");

    // Cost estimate box reserves stable height so Step 3 does not jump vertically
    const costBox = await screen.findByTestId("review-doc-cost-estimate");
    expect(costBox.className).toContain("min-h-[66px]");

    // DragEnter auto-expands
    fireEvent.dragEnter(capsule);
    expect(capsule).toHaveAttribute("data-collapsed", "false");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
  });
});
