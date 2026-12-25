import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { Route } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { CourseDetailPage } from "@/features/courses/CourseDetailPage";
import type {
  Course,
  Material,
  ReviewSkillRecommendation,
  SkillView,
  TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";

const SAMPLE_MATERIALS: Material[] = [
  {
    id: "m1",
    courseId: "c1",
    kind: "pptx",
    title: "Lecture01-Sorting.pptx",
    filePath: "/docs/Lecture01.pptx",
    sha256: "h1",
    pageCount: 24,
    parseStatus: "ready",
    lang: "zh",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1000,
    updatedAt: 1000,
  },
  {
    id: "m2",
    courseId: "c1",
    kind: "pptx",
    title: "Lecture02-DP.pptx",
    filePath: "/docs/Lecture02.pptx",
    sha256: "h2",
    pageCount: 30,
    parseStatus: "ready",
    lang: "zh",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1001,
    updatedAt: 1001,
  },
];

const SAMPLE_SKILLS: SkillView[] = [
  {
    id: "ks.review.study-guide",
    version: "1.0.0",
    source: "builtin",
    stage: "review",
    scope: ["course", "material", "plan", "section"],
    name: { "zh-CN": "全套资料系统复习文档", "en-US": "Comprehensive Review Study Guide" },
    description: { "zh-CN": "全套课本与课件复习文档", "en-US": "Full review guide" },
    params: { detail: { type: "enum", values: ["brief", "standard", "deep"], default: "standard" } },
    enabled: true,
    outputType: "document",
  },
  {
    id: "ks.review.cram-sheet",
    version: "1.0.0",
    source: "builtin",
    stage: "review",
    scope: ["course", "material", "plan", "section"],
    name: { "zh-CN": "考前速记一页纸", "en-US": "Exam Cram Sheet" },
    description: { "zh-CN": "考前高密度速记", "en-US": "Exam cram sheet" },
    params: { detail: { type: "enum", values: ["brief", "standard", "deep"], default: "standard" } },
    enabled: true,
    outputType: "document",
  },
  {
    id: "community.markdown-mermaid-writing",
    version: "1.3",
    source: "community",
    stage: "any",
    scope: ["section", "material", "course", "plan"],
    name: { "zh-CN": "Mermaid 结构化图表写作", "en-US": "Markdown & Mermaid Writing" },
    description: { "zh-CN": "Mermaid 图表", "en-US": "Mermaid diagrams" },
    params: {},
    enabled: false,
    outputType: "document",
    attribution: {
      repo: "K-Dense-AI/scientific-agent-skills",
      repoUrl: "https://github.com/K-Dense-AI/scientific-agent-skills",
      url: "https://github.com/K-Dense-AI/scientific-agent-skills",
      stars: 59598,
      starsVerifiedAt: "2026-12-05",
      license: "Apache-2.0",
      author: "K-Dense Team",
      commitSha: "abc",
      category: "diagrams",
      path: "skills/markdown-mermaid-writing/SKILL.md",
      adaptedNote: null,
    },
  },
  {
    id: "community.i-have-adhd",
    version: "1.0.0",
    source: "community",
    stage: "any",
    scope: ["section", "material", "course", "plan"],
    name: { "zh-CN": "ADHD 友好结构化输出", "en-US": "ADHD-Friendly Output" },
    description: { "zh-CN": "分段结构化输出", "en-US": "Structured chunking" },
    params: {},
    enabled: false,
    outputType: "document",
    attribution: {
      repo: "ayghri/i-have-adhd",
      repoUrl: "https://github.com/ayghri/i-have-adhd",
      url: "https://github.com/ayghri/i-have-adhd",
      stars: 64429,
      starsVerifiedAt: "2026-12-05",
      license: "MIT",
      author: "Ayoub Ghriss",
      commitSha: "def",
      category: "accessibility",
      path: "skills/i-have-adhd/SKILL.md",
      adaptedNote: null,
    },
  },
];

function makeRecommendation(wantsCram = false): ReviewSkillRecommendation {
  return {
    primarySkillId: wantsCram ? "ks.review.cram-sheet" : "ks.review.study-guide",
    primaryReason: wantsCram
      ? "契合考前速记冲刺需求"
      : "检测到 2 份课件（共 54 页），分单元 Map-Reduce 全面覆盖",
    recommendedDetail: wantsCram ? "brief" : "standard",
    primaryCandidates: [
      {
        skillId: "ks.review.study-guide",
        name: "全套资料系统复习文档",
        source: "builtin",
        enabled: true,
        autoSelected: !wantsCram,
        reason: "覆盖全部 2 份课件，带全局知识导图、公式表与主动回忆自测。",
        score: wantsCram ? 82 : 114,
      },
      {
        skillId: "ks.review.cram-sheet",
        name: "考前速记一页纸",
        source: "builtin",
        enabled: true,
        autoSelected: wantsCram,
        reason: "考前高密度速记一页纸，聚焦公式与避坑清单。",
        score: wantsCram ? 120 : 74,
      },
    ],
    addonCandidates: [
      {
        skillId: "community.markdown-mermaid-writing",
        name: "Mermaid 结构化图表写作",
        source: "community",
        enabled: false,
        autoSelected: true,
        reason: "绘制跨章节知识脉络图与概念对比流程。",
        score: 94,
      },
      {
        skillId: "community.i-have-adhd",
        name: "ADHD 友好结构化输出",
        source: "community",
        enabled: false,
        autoSelected: true,
        reason: "结论先行与微步骤分段，降低复习记忆负担。",
        score: 90,
      },
    ],
    scopeStats: {
      materialCount: 2,
      totalPages: 54,
      sectionCount: 4,
      kinds: ["pptx"],
      hasFormulas: true,
      weakKpCount: 1,
      openMistakeCount: 2,
    },
  };
}

describe("ReviewDocGeneratorModal & CourseDetailPage review doc flow", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("loads smart review skill recommendations, adapts to goal presets, auto-enables community addons, and starts task", async () => {
    const toggledSlugs: string[] = [];
    const startedReqs: unknown[] = [];
    const skillsState = SAMPLE_SKILLS.map((s) => ({ ...s }));

    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return skillsState.map((s) => ({ ...s }));
      if (cmd === "skill_recommend_for_review") {
        const req = (args as { req?: { goalHint?: string | null } }).req ?? {};
        const goal = String(req.goalHint ?? "");
        return makeRecommendation(goal.includes("速记") || goal.includes("冲刺"));
      }
      if (cmd === "material_get") {
        const id = (args as { id: string }).id;
        const m = SAMPLE_MATERIALS.find((item) => item.id === id) ?? SAMPLE_MATERIALS[0];
        return {
          material: m,
          sections: [
            {
              id: `sec_${m.id}`,
              materialId: m.id,
              parentId: null,
              ord: 0,
              level: 1,
              title: m.title,
              pageStart: 1,
              pageEnd: m.pageCount,
            },
          ],
          chunkCount: 12,
        };
      }
      if (cmd === "skill_estimate_cost") {
        return {
          promptTokens: 3200,
          completionTokens: 1600,
          estimatedCostCny: 0.0124,
          currency: "CNY",
          stepCount: 7,
          roleUsed: "main",
          modelUsed: "deepseek-chat",
          isDeepseekPricing: true,
        };
      }
      if (cmd === "skill_toggle") {
        const { slug, enabled } = args as { slug: string; enabled: boolean };
        toggledSlugs.push(slug);
        const found = skillsState.find((s) => s.id === slug);
        if (found) found.enabled = enabled;
        return found ? { ...found } : undefined;
      }
      if (cmd === "task_start_skill") {
        const req = (args as { req: unknown }).req;
        startedReqs.push(req);
        const task: TaskView = {
          id: "task_rev_1",
          kind: "skill",
          skillId: (req as { skillId: string }).skillId,
          scopeKind: "course",
          scopeId: "c1",
          title: "Algorithms — Study Guide",
          status: "running",
          totalSteps: 7,
          completedSteps: 0,
          progressPct: 0,
          actualPromptTokens: 0,
          actualCompletionTokens: 0,
          actualCostCny: 0,
          errorCode: null,
          errorMessage: null,
          artifactId: null,
          createdAt: 2000,
          updatedAt: 2000,
        };
        return task;
      }
      return undefined;
    });

    const onClose = vi.fn();
    renderWithProviders(
      <ReviewDocGeneratorModal
        isOpen
        onClose={onClose}
        scopeKind="course"
        scopeId="c1"
        scopeLabel="Algorithms"
        materials={SAMPLE_MATERIALS}
      />,
      { route: "/courses/c1", path: "/courses/:courseId" },
    );

    // 1. Displays scope summary & recommends ks.review.study-guide + 2 community addons
    const summary = await screen.findByTestId("review-doc-scope-summary");
    expect(summary).toHaveTextContent("2");
    expect(summary).toHaveTextContent("54");

    const studyGuideBtn = await screen.findByTestId("review-primary-skill-ks.review.study-guide");
    expect(studyGuideBtn).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("review-primary-recommended-ks.review.study-guide")).toBeInTheDocument();

    const mermaidBtn = await screen.findByTestId("review-addon-rec-community.markdown-mermaid-writing");
    expect(mermaidBtn).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("review-doc-auto-enable-notice")).toHaveTextContent("2");

    // 2. Switching to cram preset updates recommendation to ks.review.cram-sheet
    fireEvent.click(screen.getByTestId("review-goal-preset-cram"));
    await waitFor(() =>
      expect(screen.getByTestId("review-primary-skill-ks.review.cram-sheet")).toHaveAttribute(
        "aria-pressed",
        "true",
      ),
    );

    // 3. Switch back to comprehensive study guide
    fireEvent.click(screen.getByTestId("review-goal-preset-comprehensive"));
    await waitFor(() =>
      expect(screen.getByTestId("review-primary-skill-ks.review.study-guide")).toHaveAttribute(
        "aria-pressed",
        "true",
      ),
    );

    // 4. Start generation -> auto-enables both recommended community skills before task_start_skill
    fireEvent.click(screen.getByTestId("review-doc-start-btn"));

    await waitFor(() => expect(startedReqs).toHaveLength(1));
    expect(toggledSlugs).toEqual([
      "community.markdown-mermaid-writing",
      "community.i-have-adhd",
    ]);
    expect(startedReqs[0]).toMatchObject({
      skillId: "ks.review.study-guide",
      scopeKind: "course",
      scopeId: "c1",
      addonSkillIds: ["community.markdown-mermaid-writing", "community.i-have-adhd"],
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(useTaskDrawerStore.getState().isOpen).toBe(true);
    expect(useTaskDrawerStore.getState().selectedTaskId).toBe("task_rev_1");
  });

  it("exposes direct review doc banner on CourseDetailPage materials tab and opens ReviewDocGeneratorModal", async () => {
    const courses: Course[] = [
      {
        id: "c1",
        title: "Algorithms",
        description: "CS 101",
        isImplicit: false,
        materialCount: 2,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "course_list") return courses;
      if (cmd === "material_list") return SAMPLE_MATERIALS;
      if (cmd === "skill_list") return SAMPLE_SKILLS;
      if (cmd === "skill_recommend_for_review") return makeRecommendation(false);
      if (cmd === "material_get") {
        return { material: SAMPLE_MATERIALS[0], sections: [], chunkCount: 4 };
      }
      if (cmd === "skill_estimate_cost") {
        return {
          promptTokens: 1000,
          completionTokens: 500,
          estimatedCostCny: 0.004,
          currency: "CNY",
          stepCount: 5,
          roleUsed: "main",
          modelUsed: "deepseek-chat",
          isDeepseekPricing: true,
        };
      }
      return undefined;
    });

    renderWithProviders(<CourseDetailPage />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
      extraRoutes: [<Route key="skills" path="/skills" element={<div>Skills</div>} />],
    });

    const generate = await screen.findByTestId("course-generate-review-doc-btn");
    expect(generate).toBeEnabled();
    fireEvent.click(generate);
    await screen.findByTestId("review-doc-generator-modal");
  });
});
