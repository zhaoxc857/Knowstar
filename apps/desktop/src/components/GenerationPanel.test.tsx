import { useState } from "react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { SingleFilePage } from "@/features/singlefile/SingleFilePage";
import type {
  CostEstimate,
  Material,
  MaterialDetail,
  RunSkillRequest,
  SkillView,
  TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { api } from "@/lib/ipc";
import { GenerationPanel } from "./GenerationPanel";

const SKILLS: SkillView[] = [
  {
    id: "ks.learn.lecture-notes",
    version: "1.0.0",
    source: "builtin",
    stage: "learn",
    scope: ["section", "material", "course", "plan"],
    name: { "zh-CN": "章节讲义", "en-US": "Chapter Lecture Notes" },
    description: { "zh-CN": "生成三档讲义", "en-US": "Generate lecture notes" },
    params: {
      detail: { type: "enum", values: ["brief", "standard", "deep"], default: "standard" },
      out_lang: { type: "lang", default: "@ui" },
    },
    enabled: true,
    outputType: "document",
  },
  {
    id: "ks.learn.extract-kp",
    version: "1.0.0",
    source: "builtin",
    stage: "learn",
    scope: ["section", "material", "course", "plan"],
    name: { "zh-CN": "知识点抽取", "en-US": "Extract Knowledge Points" },
    description: { "zh-CN": "抽取知识点与前置依赖", "en-US": "Extract KPs" },
    params: {
      out_lang: { type: "lang", default: "@ui" },
    },
    enabled: true,
    outputType: "knowledge_points",
  },
];

const MATERIALS: Material[] = [
  {
    id: "m1",
    courseId: "c1",
    kind: "pdf",
    title: "Linear Algebra Textbook.pdf",
    filePath: "/docs/la.pdf",
    sha256: "h1",
    pageCount: 200,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1000,
    updatedAt: 1000,
  },
];

const DETAIL_M1: MaterialDetail = {
  material: MATERIALS[0],
  sections: [
    { id: "sec1", materialId: "m1", parentId: null, ord: 0, level: 1, title: "Chapter 1: Vectors", pageStart: 1, pageEnd: 40 },
    { id: "sec2", materialId: "m1", parentId: null, ord: 1, level: 1, title: "Chapter 2: Eigenvalues", pageStart: 41, pageEnd: 90 },
  ],
  slideImages: [],
  textContent: null,
};

describe("GenerationPanel", () => {
  afterEach(() => {
    clearMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    vi.restoreAllMocks();
  });

  it.each(["ks.review.study-guide","ks.review.cram-sheet"])("routes %s through the shared form", async id=>{
    const calls:string[]=[];
    mockIPC(cmd=>{
      calls.push(cmd);
      if (cmd==="skill_list") return [...SKILLS,{...SKILLS[0], stage:"review",id}];
      if (cmd==="material_get") return DETAIL_M1;
      return [];
    });
    const start = vi.spyOn(api, "reviewStart");
    renderWithProviders(<GenerationPanel scopeKind="course" scopeId="c1" materials={MATERIALS}/>);
    await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    const button=screen.getByTestId("skill-option-"+id);
    fireEvent.click(button);
    fireEvent.click(button);
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    expect(screen.getByTestId(id.endsWith("cram-sheet") ? "review-style-cram" : "review-primary-skill-ks.review.study-guide")).toHaveAttribute("aria-pressed", "true");
    expect(start).not.toHaveBeenCalled();
    expect(calls).not.toContain("task_start_skill");
    expect(calls).not.toContain("skill_recommend_for_review");
  });

  it("retains custom review document skills with a legacy scope notice",async()=>{
    mockIPC(cmd=>{
      if(cmd==="skill_list") return [{...SKILLS[0],id:"custom.abc",source:"custom",stage:"review"}];
      if(cmd==="material_get")return DETAIL_M1;
      return [];
    });
    const launch=vi.spyOn(api,"taskStartSkill").mockRejectedValue(new Error("fixture"));
    renderWithProviders(<GenerationPanel scopeKind="course" scopeId="c1" materials={MATERIALS}/>);
    await screen.findByTestId("generate-legacy-notice");
    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(()=>expect(launch).toHaveBeenCalledWith(expect.objectContaining({skillId:"custom.abc",scopeId:"c1"}),expect.any(Function)));
  });

  it("handles skill selection, detail tier toggle, chapter multi-select, debounced cost estimate, and task start", async () => {
    const estimateCalls: RunSkillRequest[] = [];
    const startedReqs: RunSkillRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return SKILLS;
      if (cmd === "material_get") return DETAIL_M1;
      if (cmd === "skill_estimate_cost") {
        const { req } = args as { req: RunSkillRequest };
        estimateCalls.push(req);
        const est: CostEstimate = {
          promptTokens: req.detail === "deep" ? 12000 : 6000,
          completionTokens: req.detail === "deep" ? 4000 : 2000,
          estimatedCostCny: req.detail === "deep" ? 0.036 : 0.018,
          currency: "CNY",
          stepCount: req.detail === "deep" ? 4 : 2,
          roleUsed: "main",
          modelUsed: "deepseek-chat",
          isDeepseekPricing: true,
        };
        return est;
      }
      if (cmd === "task_start_skill") {
        const { req } = args as { req: RunSkillRequest };
        startedReqs.push(req);
        const task: TaskView = {
          id: "t_new_1",
          kind: "skill",
          skillId: req.skillId,
          scopeKind: req.scopeKind,
          scopeId: req.scopeId,
          title: req.title ?? "Generated Notes",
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
        };
        return task;
      }
      return undefined;
    });

    renderWithProviders(
      <GenerationPanel scopeKind="course" scopeId="c1" materials={MATERIALS} />,
      { route: "/courses/c1", path: "/courses/:courseId" },
    );

    await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    expect(await screen.findByTestId("detail-tier-deep")).toBeInTheDocument();

    // Wait for initial debounced estimate ("All chapters" -> sectionIds: null)
    await waitFor(() => expect(estimateCalls.length).toBeGreaterThanOrEqual(1));
    expect(estimateCalls[estimateCalls.length - 1].sectionIds).toBeNull();
    expect(await screen.findByText("预估费用 ¥0.02")).toBeInTheDocument();
    expect(screen.getByTestId("cost-estimate-box")).not.toHaveTextContent(/tokens|deepseek|步骤|6000|2000/i);

    // Switch to custom chapter selection and uncheck Chapter 1
    fireEvent.click(screen.getByTestId("chapters-mode-custom"));
    const ch1Checkbox = await screen.findByLabelText(/Chapter 1: Vectors/);
    fireEvent.click(ch1Checkbox);
    expect(screen.getByTestId("cost-estimate-box")).not.toHaveTextContent("¥0.02");

    // Switch detail tier to deep & set output language + custom prompt
    fireEvent.click(screen.getByTestId("detail-tier-deep"));
    fireEvent.change(screen.getByLabelText("输出语言"), { target: { value: "en-US" } });
    const options = screen.getByText("更多设置");
    const prompt = screen.getByLabelText("补充要求（可选）");
    expect(prompt).not.toBeVisible();
    fireEvent.click(options);
    expect(prompt).toBeVisible();
    fireEvent.change(prompt, { target: { value: "Include spectral theorem proof" } });
    fireEvent.click(options);
    expect(prompt).not.toBeVisible();
    expect(prompt).toHaveValue("Include spectral theorem proof");
    expect(options).toHaveTextContent("补充要求");
    expect(screen.getByTestId("cost-estimate-box")).toBeVisible();

    await waitFor(() =>
      expect(screen.getByText("预估费用 ¥0.04")).toBeInTheDocument(),
    );

    // Start generation -> sends explicit sectionIds: ["sec2"] and opens TaskDrawer
    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(() => expect(startedReqs).toHaveLength(1));
    expect(startedReqs[0]).toMatchObject({
      skillId: "ks.learn.lecture-notes",
      scopeKind: "course",
      scopeId: "c1",
      sectionIds: ["sec2"],
      detail: "deep",
      outLang: "en-US",
      customPrompt: "Include spectral theorem proof",
    });
    expect(useTaskDrawerStore.getState().isOpen).toBe(true);
    expect(useTaskDrawerStore.getState().selectedTaskId).toBe("t_new_1");

    // Switching to ks.learn.extract-kp hides detail tier selector
    fireEvent.click(screen.getByTestId("skill-option-ks.learn.extract-kp"));
    expect(screen.queryByTestId("detail-tier-deep")).not.toBeInTheDocument();
  });

  it("resets chapter selection when switching standalone materials in SingleFilePage so stale sectionIds never leak", async () => {
    const matA: Material = { ...MATERIALS[0], id: "mA", title: "Material A.pdf" };
    const matB: Material = { ...MATERIALS[0], id: "mB", title: "Material B.pdf" };
    const detailA: MaterialDetail = {
      material: matA,
      sections: [
        { id: "sec_A1", materialId: "mA", parentId: null, ord: 0, level: 1, title: "A Chapter 1", pageStart: 1, pageEnd: 10 },
      ],
      slideImages: [],
      textContent: null,
    };
    const detailB: MaterialDetail = {
      material: matB,
      sections: [
        { id: "sec_B1", materialId: "mB", parentId: null, ord: 0, level: 1, title: "B Chapter 1", pageStart: 1, pageEnd: 10 },
      ],
      slideImages: [],
      textContent: null,
    };
    const startedReqs: RunSkillRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "material_list") return [matA, matB];
      if (cmd === "course_list") return [];
      if (cmd === "skill_list") return SKILLS;
      if (cmd === "material_get") {
        const { id } = args as { id: string };
        return id === "mA" ? detailA : detailB;
      }
      if (cmd === "skill_estimate_cost") {
        return {
          promptTokens: 1000,
          completionTokens: 500,
          estimatedCostCny: 0.005,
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
          id: "t_switch",
          kind: "skill",
          skillId: req.skillId,
          scopeKind: req.scopeKind,
          scopeId: req.scopeId,
          title: "Notes",
          status: "running",
          totalSteps: 1,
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
      return undefined;
    });

    renderWithProviders(<SingleFilePage />, {
      route: "/files?tab=generate",
      path: "/files",
    });

    await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    fireEvent.click(screen.getByTestId("chapters-mode-custom"));
    const aCheckbox = await screen.findByLabelText(/A Chapter 1/);
    expect(aCheckbox).toBeChecked();

    // Switch to Material B
    fireEvent.change(screen.getByLabelText("当前操作的资料"), { target: { value: "mB" } });
    await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    expect(screen.queryByLabelText(/A Chapter 1/)).not.toBeInTheDocument();

    // Verify starting on Material B in default All mode sends sectionIds: null, and Custom mode checks B Chapter 1
    fireEvent.click(screen.getByTestId("chapters-mode-custom"));
    const bCheckbox = await screen.findByLabelText(/B Chapter 1/);
    expect(bCheckbox).toBeChecked();

    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(() => expect(startedReqs).toHaveLength(1));
    expect(startedReqs[0].scopeId).toBe("mB");
    expect(startedReqs[0].sectionIds).toEqual(["sec_B1"]);
  });

  it("uses the logical chapter order for preview and generation without changing reader pages", async () => {
    const estimates: RunSkillRequest[] = [];
    const started: RunSkillRequest[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return SKILLS;
      if (cmd === "material_get") {
        return {
          ...DETAIL_M1,
          sections: [
            { ...DETAIL_M1.sections[0], title: "Chapter 10" },
            { ...DETAIL_M1.sections[1], title: "Chapter 2" },
          ],
          generationOrder: [1, 0],
        };
      }
      if (cmd === "skill_estimate_cost") {
        estimates.push((args as { req: RunSkillRequest }).req);
        return { estimatedCostCny: 0.01, currency: "CNY" };
      }
      if (cmd === "task_start_skill") {
        started.push((args as { req: RunSkillRequest }).req);
        return { id: "ordered-notes" };
      }
      return undefined;
    });
    renderWithProviders(
      <GenerationPanel scopeKind="material" scopeId="m1" materials={MATERIALS} />,
      { route: "/files", path: "/files" },
    );
    await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    fireEvent.click(screen.getByTestId("chapters-mode-custom"));
    const chapterTwo = await screen.findByLabelText(/Chapter 2/);
    expect(chapterTwo.closest("label")).toHaveTextContent("41");
    expect(chapterTwo.compareDocumentPosition(screen.getByLabelText(/Chapter 10/)) &
      Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    fireEvent.click(chapterTwo);
    fireEvent.click(chapterTwo);
    await waitFor(() => expect(estimates.at(-1)?.sectionIds).toEqual(["sec2", "sec1"]));
    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(() => expect(started[0].sectionIds).toEqual(["sec2", "sec1"]));
  });

  it("initializes custom chapter selection once material_get finishes loading", async () => {
    const deferred: { resolve: ((d: MaterialDetail) => void) | null } = { resolve: null };
    mockIPC((cmd) => {
      if (cmd === "skill_list") return SKILLS;
      if (cmd === "material_get") {
        return new Promise<MaterialDetail>((resolve) => {
          deferred.resolve = resolve;
        });
      }
      if (cmd === "skill_estimate_cost") {
        return {
          promptTokens: 1000,
          completionTokens: 500,
          estimatedCostCny: 0.005,
          currency: "CNY",
          stepCount: 2,
          roleUsed: "main",
          modelUsed: "deepseek-chat",
          isDeepseekPricing: true,
        } satisfies CostEstimate;
      }
      return undefined;
    });

    renderWithProviders(
      <GenerationPanel scopeKind="material" scopeId="m1" materials={MATERIALS} />,
      { route: "/files", path: "/files" },
    );

    await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    expect(deferred.resolve).toBeNull();
    fireEvent.click(screen.getByTestId("chapters-mode-custom"));
    expect(screen.getByTestId("start-generation-btn")).toBeDisabled();

    deferred.resolve?.(DETAIL_M1);

    const ch1Checkbox = await screen.findByLabelText(/Chapter 1: Vectors/);
    await waitFor(() => expect(ch1Checkbox).toBeChecked());
    expect(screen.getByLabelText(/Chapter 2: Eigenvalues/)).toBeChecked();
    await waitFor(() => expect(screen.getByTestId("start-generation-btn")).not.toBeDisabled());
  });

  it("prunes and resets selectedSectionIds internally when scopeId or materials prop changes without remount", async () => {
    const matA: Material = { ...MATERIALS[0], id: "mA", title: "Mat A" };
    const matB: Material = { ...MATERIALS[0], id: "mB", title: "Mat B" };
    const detailA: MaterialDetail = {
      material: matA,
      sections: [
        { id: "sec_A1", materialId: "mA", parentId: null, ord: 0, level: 1, title: "A Sec 1", pageStart: 1, pageEnd: 10 },
      ],
      slideImages: [],
      textContent: null,
    };
    const detailB: MaterialDetail = {
      material: matB,
      sections: [
        { id: "sec_B1", materialId: "mB", parentId: null, ord: 0, level: 1, title: "B Sec 1", pageStart: 1, pageEnd: 10 },
      ],
      slideImages: [],
      textContent: null,
    };
    const startedReqs: RunSkillRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return SKILLS;
      if (cmd === "material_get") {
        const { id } = args as { id: string };
        return id === "mA" ? detailA : detailB;
      }
      if (cmd === "skill_estimate_cost") {
        return {
          promptTokens: 500,
          completionTokens: 200,
          estimatedCostCny: 0.002,
          currency: "CNY",
          stepCount: 1,
          roleUsed: "main",
          modelUsed: "deepseek-chat",
          isDeepseekPricing: true,
        } satisfies CostEstimate;
      }
      if (cmd === "task_start_skill") {
        const { req } = args as { req: RunSkillRequest };
        startedReqs.push(req);
        return {
          id: "t_rerender",
          kind: "skill",
          skillId: req.skillId,
          scopeKind: req.scopeKind,
          scopeId: req.scopeId,
          title: "Notes",
          status: "running",
          totalSteps: 1,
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
      return undefined;
    });

    function Harness() {
      const [target, setTarget] = useState({ scopeId: "mA", materials: [matA] });
      return (
        <>
          <button
            type="button"
            data-testid="switch-scope-b"
            onClick={() => setTarget({ scopeId: "mB", materials: [matB] })}
          >
            Switch
          </button>
          <GenerationPanel scopeKind="material" scopeId={target.scopeId} materials={target.materials} />
        </>
      );
    }

    renderWithProviders(<Harness />, { route: "/files", path: "/files" });

    await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    fireEvent.click(screen.getByTestId("chapters-mode-custom"));
    await screen.findByLabelText(/A Sec 1/);

    // Update props on same GenerationPanel instance without remounting
    fireEvent.click(screen.getByTestId("switch-scope-b"));
    await waitFor(() => expect(screen.queryByLabelText(/A Sec 1/)).not.toBeInTheDocument());

    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(() => expect(startedReqs).toHaveLength(1));
    expect(startedReqs[0].scopeId).toBe("mB");
    expect(startedReqs[0].sectionIds).toBeNull();
  });

  it("excludes preview and practice stage skills from GenerationPanel", async () => {
    const mixedSkills: SkillView[] = [
      ...SKILLS,
      {
        id: "ks.preview.guide",
        version: "1.0.0",
        source: "builtin",
        stage: "preview",
        scope: ["course"],
        name: { "zh-CN": "预习导读", "en-US": "Preview Guide" },
        description: { "zh-CN": "生成导读", "en-US": "Preview guide" },
        params: {},
        enabled: true,
        outputType: "document",
      },
      {
        id: "ks.practice.generate",
        version: "1.0.0",
        source: "builtin",
        stage: "practice",
        scope: ["course"],
        name: { "zh-CN": "分层练习题", "en-US": "Practice Questions" },
        description: { "zh-CN": "生成练习题", "en-US": "Generate questions" },
        params: {},
        enabled: true,
        outputType: "questions",
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "skill_list") return mixedSkills;
      if (cmd === "material_get") return DETAIL_M1;
      return undefined;
    });

    renderWithProviders(
      <GenerationPanel scopeKind="course" scopeId="c1" materials={MATERIALS} />,
      { route: "/courses/c1", path: "/courses/:courseId" },
    );

    await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    expect(screen.queryByTestId("skill-option-ks.preview.guide")).not.toBeInTheDocument();
    expect(screen.queryByTestId("skill-option-ks.practice.generate")).not.toBeInTheDocument();
  });

  it("includes enabled custom skills with stage learn or any and executes them, while excluding disabled ones", async () => {
    const startedReqs: RunSkillRequest[] = [];
    const customSkills: SkillView[] = [
      ...SKILLS,
      {
        id: "custom.any-stage-summary",
        version: "1.0.0",
        source: "skill_md",
        stage: "any",
        scope: ["course", "material"],
        name: { "zh-CN": "自定义跨阶段总结", "en-US": "Custom Any Summary" },
        description: { "zh-CN": "来自 SKILL.md", "en-US": "From SKILL.md" },
        params: {},
        enabled: true,
        outputType: "document",
      },
      {
        id: "custom.disabled-skill",
        version: "1.0.0",
        source: "custom",
        stage: "learn",
        scope: ["course", "material"],
        name: { "zh-CN": "已禁用自定义", "en-US": "Disabled Custom" },
        description: { "zh-CN": "不应出现", "en-US": "Should not appear" },
        params: {},
        enabled: false,
        outputType: "document",
      },
    ];

    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return customSkills;
      if (cmd === "material_get") return DETAIL_M1;
      if (cmd === "skill_estimate_cost") {
        return {
          promptTokens: 300,
          completionTokens: 400,
          estimatedCostCny: 0.002,
          currency: "CNY",
          stepCount: 2,
          roleUsed: "main",
          modelUsed: "deepseek-chat",
          isDeepseekPricing: true,
        };
      }
      if (cmd === "task_start_skill") {
        const req = (args as { req: RunSkillRequest }).req;
        startedReqs.push(req);
        return {
          id: "t_custom_1",
          kind: "skill",
          skillId: req.skillId,
          scopeKind: req.scopeKind,
          scopeId: req.scopeId,
          title: req.title ?? "Custom Artifact",
          status: "queued",
          totalSteps: 2,
          completedSteps: 0,
          progressPct: 0,
          actualPromptTokens: 0,
          actualCompletionTokens: 0,
          actualCostCny: 0,
          errorCode: null,
          errorMessage: null,
          artifactId: null,
          createdAt: 1,
          updatedAt: 1,
        };
      }
      return undefined;
    });

    renderWithProviders(
      <GenerationPanel scopeKind="course" scopeId="c1" materials={MATERIALS} />,
      { route: "/courses/c1", path: "/courses/:courseId" },
    );

    const customOption = await screen.findByTestId("skill-option-custom.any-stage-summary");
    expect(screen.getByTestId("skill-custom-badge-custom.any-stage-summary")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-option-custom.disabled-skill")).not.toBeInTheDocument();

    fireEvent.click(customOption);
    fireEvent.click(screen.getByTestId("start-generation-btn"));

    await waitFor(() => expect(startedReqs).toHaveLength(1));
    expect(startedReqs[0].skillId).toBe("custom.any-stage-summary");
  });

  it("renders role=alert when skill_list fails", async () => {
    mockIPC((cmd) => {
      if (cmd === "skill_list") {
        throw { code: "db", message: "sqlite failure" };
      }
      if (cmd === "material_get") return DETAIL_M1;
      return undefined;
    });

    renderWithProviders(
      <GenerationPanel scopeKind="course" scopeId="c1" materials={MATERIALS} />,
      { route: "/courses/c1", path: "/courses/:courseId" },
    );

    const alert = await screen.findByTestId("generate-skills-error");
    expect(alert).toHaveAttribute("role", "alert");
  });

  it("clears selectedSkillId and disables start button when availableSkills becomes empty on scopeKind change", async () => {
    const courseOnlySkills: SkillView[] = [
      {
        ...SKILLS[0],
        scope: ["course"],
      },
    ];
    const startedReqs: RunSkillRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return courseOnlySkills;
      if (cmd === "material_get") return DETAIL_M1;
      if (cmd === "skill_estimate_cost") {
        return {
          promptTokens: 500,
          completionTokens: 200,
          estimatedCostCny: 0.002,
          currency: "CNY",
          stepCount: 2,
          roleUsed: "main",
          modelUsed: "deepseek-chat",
          isDeepseekPricing: true,
        } satisfies CostEstimate;
      }
      if (cmd === "task_start_skill") {
        startedReqs.push((args as { req: RunSkillRequest }).req);
      }
      return undefined;
    });

    function ScopeHarness() {
      const [scopeKind, setScopeKind] = useState<"course" | "material">("course");
      return (
        <>
          <button
            type="button"
            data-testid="switch-to-material-scope"
            onClick={() => setScopeKind("material")}
          >
            Switch to Material
          </button>
          <GenerationPanel scopeKind={scopeKind} scopeId="c1" materials={MATERIALS} />
        </>
      );
    }

    renderWithProviders(<ScopeHarness />, { route: "/courses/c1", path: "/courses/:courseId" });

    const skillBtn = await screen.findByTestId("skill-option-ks.learn.lecture-notes");
    expect(skillBtn).toHaveAttribute("aria-pressed", "true");
    await waitFor(() =>
      expect(screen.getByTestId("start-generation-btn")).not.toBeDisabled(),
    );

    fireEvent.click(screen.getByTestId("switch-to-material-scope"));

    await waitFor(() => {
      expect(screen.queryByTestId("skill-option-ks.learn.lecture-notes")).not.toBeInTheDocument();
    });
    expect(screen.getByTestId("start-generation-btn")).toBeDisabled();
    fireEvent.click(screen.getByTestId("start-generation-btn"));
    expect(startedReqs).toHaveLength(0);
  });

  it("renders community star badge on standalone skill card, passes addonSkillIds to estimate and start when selected, and omits when empty", async () => {
    const communityObsidian: SkillView = {
      id: "community.obsidian-markdown",
      version: "1.0.0",
      source: "community",
      stage: "any",
      scope: ["section", "material", "course", "plan"],
      name: { "zh-CN": "Obsidian 笔记", "en-US": "Obsidian Markdown" },
      description: { "zh-CN": "双链与 Callout", "en-US": "Wikilinks and callouts" },
      params: {},
      enabled: true,
      outputType: "document",
      attribution: {
        repo: "obsidianmd/obsidian-skills",
        repoUrl: "https://github.com/obsidianmd/obsidian-skills",
        url: "https://github.com/obsidianmd/obsidian-skills/blob/9c9560a870fd490b0e1a847f2c8401a50e2d931d/plugins/obsidian/skills/obsidian-markdown/SKILL.md",
        stars: 56284,
        starsVerifiedAt: "2026-12-05",
        license: "MIT",
        author: "Obsidian",
        commitSha: "9c9560a870fd490b0e1a847f2c8401a50e2d931d",
        category: "notes",
        path: "plugins/obsidian/skills/obsidian-markdown/SKILL.md",
        adaptedNote: null,
      },
    };

    const estimateCalls: RunSkillRequest[] = [];
    const startedReqs: RunSkillRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return [...SKILLS, communityObsidian];
      if (cmd === "material_get") return DETAIL_M1;
      if (cmd === "skill_estimate_cost") {
        const { req } = args as { req: RunSkillRequest };
        estimateCalls.push(req);
        const hasAddon = Boolean(req.addonSkillIds && req.addonSkillIds.length > 0);
        return {
          promptTokens: hasAddon ? 7500 : 6000,
          completionTokens: 2000,
          estimatedCostCny: hasAddon ? 0.022 : 0.018,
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
          id: `t_${startedReqs.length}`,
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
      return undefined;
    });

    renderWithProviders(
      <GenerationPanel scopeKind="course" scopeId="c1" materials={MATERIALS} />,
      { route: "/courses/c1", path: "/courses/:courseId" },
    );

    // Standalone community skill card renders community badge + star count
    await screen.findByTestId("skill-option-community.obsidian-markdown");
    expect(
      screen.getByTestId("skill-community-badge-community.obsidian-markdown"),
    ).toBeInTheDocument();
    expect(screen.getByTestId("skill-stars-community.obsidian-markdown").textContent).toContain(
      "56.3k",
    );

    // Initial cost estimate omits addonSkillIds when empty
    await waitFor(() => expect(estimateCalls.length).toBeGreaterThanOrEqual(1));
    expect("addonSkillIds" in estimateCalls[estimateCalls.length - 1]).toBe(false);

    // Start without addons -> omits addonSkillIds
    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(() => expect(startedReqs).toHaveLength(1));
    expect("addonSkillIds" in startedReqs[0]).toBe(false);

    // Select addon skill chip -> updates cost estimate and passes addonSkillIds to task_start_skill
    fireEvent.click(await screen.findByTestId("skill-addon-chip-community.obsidian-markdown"));
    await waitFor(() =>
      expect(estimateCalls[estimateCalls.length - 1].addonSkillIds).toEqual([
        "community.obsidian-markdown",
      ]),
    );

    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(() => expect(startedReqs).toHaveLength(2));
    expect(startedReqs[1].addonSkillIds).toEqual(["community.obsidian-markdown"]);

    // Selecting the community skill as the primary standalone skill prunes it from addonSkillIds
    fireEvent.click(screen.getByTestId("skill-option-community.obsidian-markdown"));
    await waitFor(() =>
      expect(
        screen.queryByTestId("skill-addon-chip-community.obsidian-markdown"),
      ).not.toBeInTheDocument(),
    );
    fireEvent.click(screen.getByTestId("start-generation-btn"));
    await waitFor(() => expect(startedReqs).toHaveLength(3));
    expect(startedReqs[2].skillId).toBe("community.obsidian-markdown");
    expect("addonSkillIds" in startedReqs[2]).toBe(false);
  });
});
