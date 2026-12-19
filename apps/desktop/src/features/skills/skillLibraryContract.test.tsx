import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GenerationPanel } from "@/components/GenerationPanel";
import { ResearchProjectPage } from "@/features/research/ResearchProjectPage";
import { ResearchProjectReadingTab } from "@/features/research/project/ResearchProjectReadingTab";
import { SkillsPage } from "@/features/skills/SkillsPage";
import i18n from "@/i18n";
import type {
  CostEstimate,
  Material,
  MaterialDetail,
  PaperView,
  ResearchProjectView,
  RunSkillCommandArgs,
  RunSkillRequest,
  SaveCustomSkillInput,
  SkillDetail,
  SkillView,
  TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";

const PROJECT_ID = "proj_skill_contract";

const PAPER_ALPHA: PaperView = {
  id: "paper_alpha",
  title: "FlashAttention-3: Fast and Accurate Attention with Asynchrony",
  authors: ["Jay Shah", "Tri Dao"],
  abstractText: "Hopper WGMMA and TMA asynchronous attention kernels.",
  year: 2024,
  venue: "NeurIPS",
  doi: "10.48550/arxiv.2407.08608",
  arxivId: "2407.08608",
  openalexId: null,
  s2Id: null,
  url: "https://arxiv.org/abs/2407.08608",
  pdfUrl: "https://arxiv.org/pdf/2407.08608.pdf",
  isOpenAccess: true,
  citationCount: 420,
  referenceCount: 45,
  bibtexRaw: null,
  materialId: "mat_alpha",
  materialParseStatus: "ready",
  readStatus: "reading",
  rating: 5,
  tags: ["attention", "systems"],
  tldrJson: null,
  reproChecklistJson: null,
  sourceProvider: "arxiv",
  projectIds: [PROJECT_ID],
  projectRoles: { [PROJECT_ID]: "core" },
  noteCount: 0,
  createdAt: 1700000000000,
  updatedAt: 1700000000000,
};

const PAPER_BETA: PaperView = {
  ...PAPER_ALPHA,
  id: "paper_beta",
  title: "Ring Attention with Blockwise Transformers for Near-Infinite Context",
  materialId: "mat_beta",
};

const DETAIL_PARAM_SCHEMA = {
  detail: {
    type: "enum",
    values: ["brief", "standard", "deep"],
    default: "standard",
  },
  out_lang: {
    type: "lang",
    default: "@ui",
  },
};

const RESEARCH_READING_SKILLS: SkillView[] = [
  {
    id: "ks.research.quick-card",
    version: "1.1.0",
    source: "research",
    stage: "research",
    scope: ["paper", "material"],
    name: { "zh-CN": "论文快读卡", "en-US": "Paper Quick Card" },
    description: {
      "zh-CN": "提炼 8 维结构化快读卡片与 TL;DR JSON",
      "en-US": "Extract a concise 8-section quick card and TL;DR JSON",
    },
    params: DETAIL_PARAM_SCHEMA,
    enabled: true,
    outputType: "document",
  },
  {
    id: "ks.research.three-pass",
    version: "1.1.0",
    source: "research",
    stage: "research",
    scope: ["paper", "material"],
    name: { "zh-CN": "三遍精读报告", "en-US": "Three-Pass Deep Reading" },
    description: {
      "zh-CN": "按 Keshav 三遍阅读法分层精读",
      "en-US": "Keshav three-pass tier-gated paper digest",
    },
    params: DETAIL_PARAM_SCHEMA,
    enabled: true,
    outputType: "document",
  },
  {
    id: "ks.research.bilingual-digest",
    version: "1.1.0",
    source: "research",
    stage: "research",
    scope: ["paper", "material"],
    name: { "zh-CN": "双语核心精要", "en-US": "Bilingual Core Digest" },
    description: {
      "zh-CN": "中英核心论断对照、公式符号表与规范术语卡",
      "en-US": "Bilingual claim cards, formula symbol sheet, and glossary table",
    },
    params: DETAIL_PARAM_SCHEMA,
    enabled: true,
    outputType: "document",
  },
  {
    id: "community.paper-addon-style",
    version: "1.0.0",
    source: "community",
    stage: "any",
    scope: ["paper", "research_project", "material", "course"],
    name: { "zh-CN": "紧凑学术卡片风格", "en-US": "Compact Academic Card Style" },
    description: { "zh-CN": "强化结论前置", "en-US": "Enforce answer-first cards" },
    params: {},
    enabled: true,
    outputType: "document",
  },
];

describe("Skill Library Refactor Frontend Contracts (Detail Wiring & Param UI)", () => {
  afterEach(async () => {
    cleanup();
    clearMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    vi.restoreAllMocks();
    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
  });

  it("ResearchProjectReadingTab controlled component forwards readingDetail across brief/standard/deep to quick-card, three-pass, and bilingual-digest", async () => {
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });

    mockIPC((cmd) => {
      if (cmd === "skill_list") return RESEARCH_READING_SKILLS;
      return undefined;
    });

    const onReadingDetailChange = vi.fn();
    const onRunSkill = vi.fn<(req: RunSkillCommandArgs) => void>();

    const { rerender } = renderWithProviders(
      <ResearchProjectReadingTab
        projectId={PROJECT_ID}
        projectPapers={[PAPER_ALPHA, PAPER_BETA]}
        readingPaper={PAPER_ALPHA}
        readingDetail="brief"
        readingAddons={["community.paper-addon-style"]}
        readingArtifacts={[]}
        effectiveSelectedArtifactId={null}
        activeArtifactDetail={undefined}
        startingSkill={null}
        onReadingPaperIdChange={vi.fn()}
        onReadingDetailChange={onReadingDetailChange}
        onReadingAddonsChange={vi.fn()}
        onSelectArtifact={vi.fn()}
        onRunSkill={onRunSkill}
        onOpenExportModal={vi.fn()}
      />,
    );

    const detailSelect = screen.getByTestId("reading-detail-select") as HTMLSelectElement;
    expect(detailSelect.value).toBe("brief");

    fireEvent.change(detailSelect, { target: { value: "deep" } });
    expect(onReadingDetailChange).toHaveBeenCalledWith("deep");

    // Verify all 3 reading skills forward detail="brief", paper scope, outLang, and addons
    fireEvent.click(screen.getByTestId("reading-run-quick-card"));
    fireEvent.click(screen.getByTestId("reading-run-three-pass"));
    fireEvent.click(screen.getByTestId("reading-run-bilingual"));

    expect(onRunSkill).toHaveBeenCalledTimes(3);
    expect(onRunSkill.mock.calls.map(([arg]) => arg)).toEqual([
      {
        skillId: "ks.research.quick-card",
        scopeKind: "paper",
        scopeId: PAPER_ALPHA.id,
        paperId: PAPER_ALPHA.id,
        detail: "brief",
        outLang: "zh-CN",
        addonSkillIds: ["community.paper-addon-style"],
      },
      {
        skillId: "ks.research.three-pass",
        scopeKind: "paper",
        scopeId: PAPER_ALPHA.id,
        paperId: PAPER_ALPHA.id,
        detail: "brief",
        outLang: "zh-CN",
        addonSkillIds: ["community.paper-addon-style"],
      },
      {
        skillId: "ks.research.bilingual-digest",
        scopeKind: "paper",
        scopeId: PAPER_ALPHA.id,
        paperId: PAPER_ALPHA.id,
        detail: "brief",
        outLang: "zh-CN",
        addonSkillIds: ["community.paper-addon-style"],
      },
    ]);

    // Rerender with startingSkill active -> all 3 skill buttons disable cleanly
    rerender(
      <ResearchProjectReadingTab
        projectId={PROJECT_ID}
        projectPapers={[PAPER_ALPHA, PAPER_BETA]}
        readingPaper={PAPER_ALPHA}
        readingDetail="deep"
        readingAddons={[]}
        readingArtifacts={[]}
        effectiveSelectedArtifactId={null}
        activeArtifactDetail={undefined}
        startingSkill="ks.research.quick-card"
        onReadingPaperIdChange={vi.fn()}
        onReadingDetailChange={onReadingDetailChange}
        onReadingAddonsChange={vi.fn()}
        onSelectArtifact={vi.fn()}
        onRunSkill={onRunSkill}
        onOpenExportModal={vi.fn()}
      />,
    );

    expect(screen.getByTestId("reading-run-quick-card")).toBeDisabled();
    expect(screen.getByTestId("reading-run-three-pass")).toBeDisabled();
    expect(screen.getByTestId("reading-run-bilingual")).toBeDisabled();
  });

  it("ResearchProjectPage (?tab=reading) integrates readingDetail state and dispatches brief, standard, and deep to task_start_skill for all reading skills", async () => {
    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    const project: ResearchProjectView = {
      id: PROJECT_ID,
      title: "Attention Kernel Compression",
      description: "Verify reading tab detail tier wiring end-to-end",
      field: "ML Systems",
      tags: ["kernels"],
      status: "active",
      paperCount: 2,
      finishedCount: 0,
      createdAt: 1700000000000,
      updatedAt: 1700000000000,
    };

    const startedSkillReqs: RunSkillRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "research_project_list") return [project];
      if (cmd === "research_paper_list") {
        return { items: [PAPER_ALPHA, PAPER_BETA], total: 2 };
      }
      if (cmd === "research_artifacts_list") return [];
      if (cmd === "skill_list") return RESEARCH_READING_SKILLS;
      if (cmd === "task_list") return [];
      if (cmd === "research_charter_get") return null;
      if (cmd === "research_dataset_specs_list") return [];
      if (cmd === "research_result_facts_list") return [];
      if (cmd === "research_experiment_plans_list") return [];
      if (cmd === "research_claim_audits_list") return [];
      if (cmd === "task_start_skill") {
        const { req } = args as { req: RunSkillRequest };
        startedSkillReqs.push(req);
        const task: TaskView = {
          id: `task_read_${startedSkillReqs.length}`,
          kind: "skill",
          skillId: req.skillId,
          scopeKind: req.scopeKind,
          scopeId: req.scopeId,
          title: `${req.skillId} (${req.detail ?? "none"})`,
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
          createdAt: 1700000000000,
          updatedAt: 1700000000000,
        };
        return task;
      }
      return undefined;
    });

    renderWithProviders(<ResearchProjectPage />, {
      route: `/research/${PROJECT_ID}?tab=reading`,
      path: "/research/:projectId",
    });

    const detailSelect = (await screen.findByTestId(
      "reading-detail-select",
    )) as HTMLSelectElement;
    expect(detailSelect.value).toBe("standard");

    // 1. Default "standard" tier forwarded for quick-card & bilingual-digest
    fireEvent.click(screen.getByTestId("reading-run-quick-card"));
    await waitFor(() => expect(startedSkillReqs).toHaveLength(1));
    expect(startedSkillReqs[0]).toMatchObject({
      skillId: "ks.research.quick-card",
      scopeKind: "paper",
      scopeId: PAPER_ALPHA.id,
      paperId: PAPER_ALPHA.id,
      detail: "standard",
      outLang: "en-US",
    });

    fireEvent.click(screen.getByTestId("reading-run-bilingual"));
    await waitFor(() => expect(startedSkillReqs).toHaveLength(2));
    expect(startedSkillReqs[1]).toMatchObject({
      skillId: "ks.research.bilingual-digest",
      scopeKind: "paper",
      scopeId: PAPER_ALPHA.id,
      paperId: PAPER_ALPHA.id,
      detail: "standard",
      outLang: "en-US",
    });

    // 2. Switch to "brief" and second paper -> forwards detail="brief" across all 3 buttons
    fireEvent.change(screen.getByTestId("reading-paper-select"), {
      target: { value: PAPER_BETA.id },
    });
    fireEvent.change(detailSelect, { target: { value: "brief" } });
    expect(detailSelect.value).toBe("brief");

    fireEvent.click(screen.getByTestId("reading-run-quick-card"));
    await waitFor(() => expect(startedSkillReqs).toHaveLength(3));
    fireEvent.click(screen.getByTestId("reading-run-three-pass"));
    await waitFor(() => expect(startedSkillReqs).toHaveLength(4));
    fireEvent.click(screen.getByTestId("reading-run-bilingual"));
    await waitFor(() => expect(startedSkillReqs).toHaveLength(5));

    expect(startedSkillReqs.slice(2, 5)).toEqual([
      expect.objectContaining({
        skillId: "ks.research.quick-card",
        scopeId: PAPER_BETA.id,
        paperId: PAPER_BETA.id,
        detail: "brief",
      }),
      expect.objectContaining({
        skillId: "ks.research.three-pass",
        scopeId: PAPER_BETA.id,
        paperId: PAPER_BETA.id,
        detail: "brief",
      }),
      expect.objectContaining({
        skillId: "ks.research.bilingual-digest",
        scopeId: PAPER_BETA.id,
        paperId: PAPER_BETA.id,
        detail: "brief",
      }),
    ]);

    // 3. Switch to "deep" and select an addon chip -> forwards detail="deep" + addonSkillIds
    fireEvent.change(detailSelect, { target: { value: "deep" } });
    fireEvent.click(
      await screen.findByTestId("skill-addon-chip-community.paper-addon-style"),
    );

    fireEvent.click(screen.getByTestId("reading-run-quick-card"));
    await waitFor(() => expect(startedSkillReqs).toHaveLength(6));
    fireEvent.click(screen.getByTestId("reading-run-bilingual"));
    await waitFor(() => expect(startedSkillReqs).toHaveLength(7));

    expect(startedSkillReqs[5]).toMatchObject({
      skillId: "ks.research.quick-card",
      scopeId: PAPER_BETA.id,
      paperId: PAPER_BETA.id,
      detail: "deep",
      addonSkillIds: ["community.paper-addon-style"],
    });
    expect(startedSkillReqs[6]).toMatchObject({
      skillId: "ks.research.bilingual-digest",
      scopeId: PAPER_BETA.id,
      paperId: PAPER_BETA.id,
      detail: "deep",
      addonSkillIds: ["community.paper-addon-style"],
    });
  });

  it("GenerationPanel and SkillsPage enforce params.detail enum contract (default standard) and research skill duplication", async () => {
    const material: Material = {
      id: "mat_1",
      courseId: "course_1",
      kind: "pdf",
      title: "Convex Optimization Notes.pdf",
      filePath: "/docs/convex.pdf",
      sha256: "sha_convex",
      pageCount: 36,
      parseStatus: "ready",
      lang: "zh",
      visionUsed: false,
      visionSkippedReason: null,
      warnings: [],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const matDetail: MaterialDetail = {
      material,
      sections: [
        {
          id: "sec_kkt",
          materialId: "mat_1",
          parentId: null,
          ord: 0,
          level: 1,
          title: "KKT Optimality",
          pageStart: 1,
          pageEnd: 36,
        },
      ],
      slideImages: [],
      textContent: null,
    };

    const learnSkills: SkillView[] = [
      {
        id: "ks.learn.lecture-notes",
        version: "1.1.0",
        source: "builtin",
        stage: "learn",
        scope: ["section", "material", "course", "plan"],
        name: { "zh-CN": "章节讲义", "en-US": "Chapter Lecture Notes" },
        description: {
          "zh-CN": "模块化高密度概念与公式卡片讲义",
          "en-US": "Modular high-density concept and formula cards",
        },
        params: DETAIL_PARAM_SCHEMA,
        enabled: true,
        outputType: "document",
      },
      {
        id: "ks.learn.extract-kp",
        version: "1.1.0",
        source: "builtin",
        stage: "learn",
        scope: ["section", "material", "course", "plan"],
        name: { "zh-CN": "知识点抽取", "en-US": "Extract Knowledge Points" },
        description: {
          "zh-CN": "抽取核心考点与单句定义",
          "en-US": "Extract exam-weighted knowledge points",
        },
        params: { out_lang: { type: "lang", default: "@ui" } },
        enabled: true,
        outputType: "knowledge_points",
      },
    ];

    const quickCardDetail: SkillDetail = {
      ...RESEARCH_READING_SKILLS[0],
      definitionYaml: [
        "id: ks.research.quick-card",
        'version: "1.1.0"',
        "name:",
        "  zh-CN: 论文快读卡",
        "  en-US: Paper Quick Card",
        "params:",
        "  detail:",
        "    type: enum",
        "    values: [brief, standard, deep]",
        "    default: standard",
      ].join("\n"),
      steps: [
        { id: "ctx", use: "retrieve", with: { top_k: 24 } },
        { id: "card", use: "llm", role: "main", prompt: "prompts/{{ out_lang }}.md.j2" },
      ],
      output: { type: "document", from: "{{ card.output }}" },
      promptTemplates: {
        "prompts/zh-CN.md.j2":
          "<!-- SYSTEM -->\n{{ detail_instructions }}\n## 研究问题\n<!-- USER -->\n{{ ctx.output.formattedContext }}",
        "prompts/en-US.md.j2":
          "<!-- SYSTEM -->\n{{ detail_instructions }}\n## Research Question\n<!-- USER -->\n{{ ctx.output.formattedContext }}",
      },
      skillMd: "---\nid: custom.research.quick-card\n---\n\nQuick card prompt",
      createdAt: 1000,
      updatedAt: 1000,
    };

    const startedReqs: RunSkillRequest[] = [];
    const savedCustomInputs: SaveCustomSkillInput[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return [...learnSkills, RESEARCH_READING_SKILLS[0]];
      if (cmd === "skill_get") return quickCardDetail;
      if (cmd === "material_get") return matDetail;
      if (cmd === "skill_estimate_cost") {
        return {
          promptTokens: 2400,
          completionTokens: 900,
          estimatedCostCny: 0.008,
          currency: "CNY",
          stepCount: 2,
          roleUsed: "main",
          modelUsed: "deepseek-chat",
          isDeepseekPricing: true,
        } satisfies CostEstimate;
      }
      if (cmd === "task_start_skill") {
        const { req } = args as { req: RunSkillRequest };
        startedReqs.push(req);
        return {
          id: `t_gen_${startedReqs.length}`,
          kind: "skill",
          skillId: req.skillId,
          scopeKind: req.scopeKind,
          scopeId: req.scopeId,
          title: "Generated",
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
        } satisfies TaskView;
      }
      if (cmd === "skill_save_custom") {
        const input = (args as { input: SaveCustomSkillInput }).input;
        savedCustomInputs.push(input);
        return {
          ...quickCardDetail,
          id: "custom.research.quick-card-custom",
          source: "custom",
          definitionYaml: input.definitionYaml ?? quickCardDetail.definitionYaml,
        };
      }
      return undefined;
    });

    const genView = renderWithProviders(
      <GenerationPanel scopeKind="course" scopeId="course_1" materials={[material]} />,
      { route: "/courses/course_1", path: "/courses/:courseId" },
    );

    await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    expect(screen.getByTestId("detail-tier-standard")).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("detail-tier-brief")).toHaveAttribute("aria-pressed", "false");
    expect(screen.getByTestId("detail-tier-deep")).toHaveAttribute("aria-pressed", "false");

    // Select brief -> sends detail: "brief"
    fireEvent.click(screen.getByTestId("detail-tier-brief"));
    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(() => expect(startedReqs).toHaveLength(1));
    expect(startedReqs[0].detail).toBe("brief");

    // Switch to non-detail JSON skill ks.learn.extract-kp -> hides tier buttons and sends detail: null
    fireEvent.click(screen.getByTestId("skill-option-ks.learn.extract-kp"));
    expect(screen.queryByTestId("detail-tier-brief")).not.toBeInTheDocument();
    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(() => expect(startedReqs).toHaveLength(2));
    expect(startedReqs[1].skillId).toBe("ks.learn.extract-kp");
    expect(startedReqs[1].detail).toBeNull();
    genView.unmount();

    // Verify SkillsPage research filter & duplicating research quick-card preserves detail YAML
    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    fireEvent.change(await screen.findByTestId("skills-source-filter"), {
      target: { value: "research" },
    });
    await screen.findByTestId("skill-card-ks.research.quick-card");
    expect(screen.queryByTestId("skill-edit-btn")).not.toBeInTheDocument();

    fireEvent.click(await screen.findByTestId("skill-duplicate-btn"));
    const yamlBox = (await screen.findByTestId(
      "skill-editor-yaml-textarea",
    )) as HTMLTextAreaElement;
    expect(yamlBox.value).toContain('id: "custom.research.quick-card-custom"');
    expect(yamlBox.value).toContain("values: [brief, standard, deep]");
    expect(yamlBox.value).toContain("default: standard");

    fireEvent.click(screen.getByTestId("skill-editor-save"));
    await waitFor(() => expect(savedCustomInputs).toHaveLength(1));
  });
});
