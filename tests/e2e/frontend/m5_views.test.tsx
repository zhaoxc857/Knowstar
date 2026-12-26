import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { RouterProvider } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import {
  mockCreateObjectURL,
  mockDialogOpen,
  mockDialogSave,
  mockInvoke,
  mockRevokeObjectURL,
  mockState,
  resetMockState,
  type MockCourse,
  type MockMaterial,
  type MockSkill,
} from "./setup";

async function renderApp(initialRoute = "/") {
  cleanup();
  window.location.hash = `#${initialRoute}`;
  await act(async () => {
    await preloadRouteForPathname(initialRoute);
    await router.navigate(initialRoute);
  });
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

function make12BuiltinSkills(): MockSkill[] {
  const specs: Array<[string, string, string[], string, string, string]> = [
    ["ks.preview.guide", "preview", ["course", "plan", "material"], "document", "预习导读", "Preview Study Guide"],
    ["ks.preview.prereq-check", "preview", ["course", "plan", "material"], "prereq_check", "前置知识诊断", "Prerequisite Readiness"],
    ["ks.preview.diagnostic-quiz", "preview", ["course", "plan", "material"], "questions_v1", "诊断自测题", "Diagnostic Quiz"],
    ["ks.learn.extract-kp", "learn", ["course", "plan", "material", "section"], "kp_list", "知识点提取", "Extract Knowledge Points"],
    ["ks.learn.lecture-notes", "learn", ["course", "plan", "material", "section"], "document", "章节讲义", "Lecture Notes"],
    ["ks.practice.generate", "practice", ["course", "plan", "material"], "questions_v1", "分层练习生成", "Generate Practice Questions"],
    ["ks.practice.parse-exam", "practice", ["course", "material"], "questions_v1", "真题解析", "Parse Exam Paper"],
    ["ks.practice.grade-subjective", "practice", ["course", "mistake"], "grading_v1", "主观题批改", "Grade Subjective Answer"],
    ["ks.mistakes.classify", "mistakes", ["course", "mistake"], "mistake_classify", "错因归类", "Classify Mistakes"],
    ["ks.mistakes.variant", "mistakes", ["course", "mistake"], "questions_v1", "错题变式生成", "Generate Mistake Variant"],
    ["ks.review.cram-sheet", "review", ["course", "plan", "material"], "document", "考前速记单", "Exam Cram Sheet"],
    ["ks.review.flashcards", "review", ["course", "plan", "material"], "flashcards_v1", "复习闪卡", "Review Flashcards"],
  ];
  return specs.map(([id, stage, scope, outputType, nameZh, nameEn]) => ({
    id,
    version: "1.0.0",
    source: "builtin",
    stage,
    scope,
    name: { "zh-CN": nameZh, "en-US": nameEn },
    description: { "zh-CN": `${nameZh}描述`, "en-US": `${nameEn} description` },
    params:
      id === "ks.learn.lecture-notes"
        ? { detail: { type: "enum", values: ["brief", "standard", "deep"], default: "standard" } }
        : {},
    enabled: true,
    outputType,
  }));
}

function seedSkillsBase(uiLang: "zh-CN" | "en-US" = "en-US") {
  const now = Date.now();
  const builtins = make12BuiltinSkills();
  const course: MockCourse = {
    id: "c-m5",
    title: "Algorithms 101",
    description: "Graph algorithms and dynamic programming",
    isImplicit: false,
    materialCount: 1,
    createdAt: now,
    updatedAt: now,
  };
  const mat: MockMaterial = {
    id: "mat-m5",
    courseId: course.id,
    kind: "md",
    title: "Dynamic Programming.md",
    filePath: "C:\\fixtures\\dp.md",
    sha256: "f".repeat(64),
    pageCount: 4,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: now,
    updatedAt: now,
  };
  const implicitCourse: MockCourse = {
    id: "c-m5-imp",
    title: "Standalone Notes",
    description: null,
    isImplicit: true,
    materialCount: 1,
    createdAt: now,
    updatedAt: now,
  };
  const implicitMat: MockMaterial = {
    ...mat,
    id: "mat-sf-m5",
    courseId: implicitCourse.id,
    title: "Quick Note.md",
  };

  resetMockState({
    settings: {
      uiLang,
      outputLang: null,
      theme: "light",
      roles: {
        main: { providerId: "prov-ds", model: "deepseek-chat" },
      },
    },
    providers: [
      {
        id: "prov-ds",
        name: "DeepSeek",
        kind: "deepseek",
        baseUrl: "https://api.deepseek.com",
        hasKey: true,
        models: [
          {
            id: "deepseek-chat",
            caps: { vision: false, json: true, tools: true, reasoning: false, contextWindow: 64_000 },
          },
        ],
      },
    ],
    courses: [course, implicitCourse],
    materials: [mat, implicitMat],
    details: {
      [mat.id]: {
        material: mat,
        sections: [
          {
            id: "sec-dp-1",
            materialId: mat.id,
            parentId: null,
            ord: 0,
            level: 1,
            title: "Memoization",
            pageStart: 1,
            pageEnd: 4,
          },
        ],
        textContent: "# Memoization",
        slideImages: [],
      },
      [implicitMat.id]: {
        material: implicitMat,
        sections: [],
        textContent: "# Quick Note",
        slideImages: [],
      },
    },
    skills: builtins,
    skillDetails: {},
  });

  return { builtins, course, mat, implicitMat };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("M5 Skills Manager & SKILL.md Frontend E2E (M5-01, M5-02, M5-03)", () => {
  it("T1-M5-01-3: SkillsPage lists 12 builtins and filters by source, stage, and search", async () => {
    seedSkillsBase("en-US");
    mockState.skills.push({
      id: "custom.study-guide",
      version: "1.0.0",
      source: "custom",
      stage: "learn",
      scope: ["course", "material"],
      name: { "zh-CN": "自定义导学", "en-US": "Custom Study Guide" },
      description: { "zh-CN": "导学描述", "en-US": "Custom guide description" },
      params: {},
      enabled: true,
      outputType: "document",
    });

    await initI18n("en-US");
    await renderApp("/");

    fireEvent.click(await screen.findByRole("link", { name: "Skills" }));
    expect(await screen.findByTestId("skills-page")).toBeInTheDocument();

    const list = await screen.findByTestId("skills-list");
    expect(list.querySelectorAll('[data-testid^="skill-card-"]').length).toBe(13);

    fireEvent.change(screen.getByTestId("skills-source-filter"), { target: { value: "builtin" } });
    expect(list.querySelectorAll('[data-testid^="skill-card-"]').length).toBe(12);

    fireEvent.change(screen.getByTestId("skills-source-filter"), { target: { value: "custom" } });
    expect(list.querySelectorAll('[data-testid^="skill-card-"]').length).toBe(1);
    expect(screen.getByTestId("skill-card-custom.study-guide")).toBeInTheDocument();

    fireEvent.change(screen.getByTestId("skills-source-filter"), { target: { value: "all" } });
    fireEvent.change(screen.getByTestId("skills-stage-filter"), { target: { value: "practice" } });
    expect(list.querySelectorAll('[data-testid^="skill-card-"]').length).toBe(3);

    fireEvent.change(screen.getByTestId("skills-stage-filter"), { target: { value: "all" } });
    fireEvent.change(screen.getByTestId("skills-search-input"), {
      target: { value: "Lecture Notes" },
    });
    expect(list.querySelectorAll('[data-testid^="skill-card-"]').length).toBe(1);
    expect(screen.getByTestId("skill-card-ks.learn.lecture-notes")).toBeInTheDocument();
  });

  it("T1-M5-01-4: SkillsPage inspector switches across Overview, Prompts, and YAML/SKILL.md tabs", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skill-card-ks.learn.lecture-notes"));
    const inspector = await screen.findByTestId("skill-inspector");

    expect(await within(inspector).findByText("Execution Pipeline")).toBeInTheDocument();
    expect(within(inspector).getByText("Output Mapping")).toBeInTheDocument();

    fireEvent.click(within(inspector).getByTestId("skill-tab-prompts"));
    expect(await within(inspector).findByText("prompts/main.en-US.md.j2")).toBeInTheDocument();

    fireEvent.click(within(inspector).getByTestId("skill-tab-yaml"));
    expect(await within(inspector).findByText("Definition YAML")).toBeInTheDocument();
    expect(within(inspector).getByText("SKILL.md")).toBeInTheDocument();
  });

  it("T1-M5-01-5: Skill toggle switch invokes skill_toggle and updates UI state", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    const toggle = await screen.findByTestId("skill-toggle-ks.learn.lecture-notes");
    expect(toggle).toHaveAttribute("aria-checked", "true");
    expect(toggle).toHaveTextContent("Enabled");

    fireEvent.click(toggle);
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("skill_toggle", {
        slug: "ks.learn.lecture-notes",
        enabled: false,
      }),
    );
    await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "false"));
    expect(toggle).toHaveTextContent("Disabled");

    fireEvent.click(toggle);
    await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "true"));
  });

  it("T2-M5-01-3: Built-in skill inspector displays read-only hint and hides edit/delete controls", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skill-card-ks.learn.lecture-notes"));
    const inspector = await screen.findByTestId("skill-inspector");
    expect(
      await within(inspector).findByText(/Built-in skills cannot be overwritten or deleted/i),
    ).toBeInTheDocument();
    expect(within(inspector).getByTestId("skill-duplicate-btn")).toBeInTheDocument();
    expect(within(inspector).getByTestId("skill-export-md-btn")).toBeInTheDocument();
    expect(within(inspector).queryByTestId("skill-edit-btn")).not.toBeInTheDocument();
    expect(
      within(inspector).queryByTestId("skill-delete-ks.learn.lecture-notes"),
    ).not.toBeInTheDocument();
  });

  it("T2-M5-01-4: Empty filter state and skill_toggle failure surface clean UI and alert banner", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    const search = await screen.findByTestId("skills-search-input");
    fireEvent.change(search, { target: { value: "nonexistent-skill-xyz" } });
    expect(await screen.findByText("No matching skills")).toBeInTheDocument();

    fireEvent.change(search, { target: { value: "" } });
    const toggle = await screen.findByTestId("skill-toggle-ks.learn.lecture-notes");

    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "skill_toggle") {
        throw { code: "db", message: "toggle failed" };
      }
      return baseImpl(cmd, args);
    });

    try {
      fireEvent.click(toggle);
      const alert = await screen.findByTestId("skills-error-alert");
      expect(alert).toHaveTextContent(/Database error: toggle failed/i);
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  it("T2-M5-01-5: skill_get skill_not_found renders localized alert in inspector without crashing", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");

    const baseImpl = mockInvoke.getMockImplementation()!;
    mockInvoke.mockImplementation(async (cmd, args) => {
      if (cmd === "skill_get") {
        throw { code: "skill_not_found", message: "ks.missing" };
      }
      return baseImpl(cmd, args);
    });

    try {
      await renderApp("/skills");
      const inspector = await screen.findByTestId("skill-inspector");
      const alert = await within(inspector).findByRole("alert");
      expect(alert).toHaveTextContent(/Skill not found: ks\.missing/i);
    } finally {
      mockInvoke.mockImplementation(baseImpl);
    }
  });

  it("T1-M5-02-3: SkillEditorModal creates visual custom skill with detail toggle", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skills-create-btn"));
    await screen.findByTestId("skill-editor-modal");

    fireEvent.change(screen.getByTestId("skill-editor-slug"), {
      target: { value: "custom.exam-cheat" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-zh"), {
      target: { value: "考前速查" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-en"), {
      target: { value: "Exam Cheat Sheet" },
    });
    fireEvent.click(screen.getByTestId("skill-editor-detail-toggle"));
    fireEvent.click(screen.getByTestId("skill-editor-save"));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "skill_save_custom",
        expect.objectContaining({
          input: expect.objectContaining({
            id: "custom.exam-cheat",
            detailEnabled: true,
          }),
        }),
      ),
    );
    await waitFor(() => expect(screen.queryByTestId("skill-editor-modal")).not.toBeInTheDocument());
    expect(await screen.findByTestId("skill-card-custom.exam-cheat")).toBeInTheDocument();
  });

  it("T1-M5-02-4: Duplicate builtin as custom, edit custom skill, and delete via ConfirmModal", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skill-card-ks.learn.lecture-notes"));
    fireEvent.click(await screen.findByTestId("skill-duplicate-btn"));
    await screen.findByTestId("skill-editor-modal");

    fireEvent.change(screen.getByTestId("skill-editor-slug"), {
      target: { value: "custom.lecture-v2" },
    });
    fireEvent.click(screen.getByTestId("skill-editor-save"));

    expect(await screen.findByTestId("skill-card-custom.lecture-v2")).toBeInTheDocument();
    expect(await screen.findByTestId("skill-edit-btn")).toBeInTheDocument();

    // Edit custom skill
    fireEvent.click(screen.getByTestId("skill-edit-btn"));
    await screen.findByTestId("skill-editor-modal");
    fireEvent.change(screen.getByTestId("skill-editor-name-en"), {
      target: { value: "Lecture Notes V2" },
    });
    fireEvent.click(screen.getByTestId("skill-editor-save"));
    expect(
      await within(screen.getByTestId("skill-inspector")).findByText("Lecture Notes V2"),
    ).toBeInTheDocument();

    // Delete custom skill via ConfirmModal
    fireEvent.click(screen.getByTestId("skill-delete-custom.lecture-v2"));
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("skill_delete_custom", {
        slug: "custom.lecture-v2",
      }),
    );
    await waitFor(() =>
      expect(screen.queryByTestId("skill-card-custom.lecture-v2")).not.toBeInTheDocument(),
    );
  });

  it("T1-M5-02-5: GenerationPanel lists custom & SKILL.md skills with badges and executes selected skill", async () => {
    const { course } = seedSkillsBase("en-US");
    mockState.skills.push(
      {
        id: "custom.cheat-sheet",
        version: "1.0.0",
        source: "custom",
        stage: "learn",
        scope: ["course", "material"],
        name: { "zh-CN": "速查表", "en-US": "Cheat Sheet" },
        description: { "zh-CN": "自定义", "en-US": "Custom cheat sheet" },
        params: {},
        enabled: true,
        outputType: "document",
      },
      {
        id: "custom.md-notes",
        version: "1.0.0",
        source: "skill_md",
        stage: "any",
        scope: ["course"],
        name: { "zh-CN": "MD 笔记", "en-US": "MD Notes" },
        description: { "zh-CN": "导入技能", "en-US": "Imported markdown skill" },
        params: {},
        enabled: true,
        outputType: "document",
      },
    );

    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=generate`);

    expect(await screen.findByTestId("skill-option-custom.cheat-sheet")).toBeInTheDocument();
    expect(screen.getByTestId("skill-custom-badge-custom.cheat-sheet")).toHaveTextContent("Custom");
    const mdOpt = screen.getByTestId("skill-option-custom.md-notes");
    expect(screen.getByTestId("skill-custom-badge-custom.md-notes")).toHaveTextContent("SKILL.md");

    fireEvent.click(mdOpt);
    fireEvent.click(screen.getByRole("button", { name: "Start generation" }));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith(
        "task_start_skill",
        expect.objectContaining({
          req: expect.objectContaining({
            skillId: "custom.md-notes",
            scopeKind: "course",
            scopeId: course.id,
          }),
        }),
      ),
    );
  });

  it("T2-M5-02-2: SkillEditorModal YAML mode surfaces validation error on invalid YAML or builtin ID", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skills-create-btn"));
    await screen.findByTestId("skill-editor-modal");

    fireEvent.click(screen.getByTestId("skill-editor-yaml-toggle"));
    const yamlBox = await screen.findByTestId("skill-editor-yaml-textarea");
    fireEvent.change(yamlBox, {
      target: {
        value: 'id: "ks.learn.lecture-notes"\nversion: "1.0.0"\nstage: "learn"\nsteps:\n  - id: run\n    use: llm',
      },
    });
    fireEvent.click(screen.getByTestId("skill-editor-save"));

    const errBox = await screen.findByTestId("skill-editor-error");
    expect(errBox).toHaveAttribute("role", "alert");
    expect(errBox).toHaveTextContent(/Cannot overwrite builtin skill|Invalid skill/i);
    expect(screen.getByTestId("skill-editor-modal")).toBeInTheDocument();
  });

  it("T2-M5-02-3: Cancelling ConfirmModal on custom skill delete keeps the skill intact", async () => {
    seedSkillsBase("en-US");
    mockState.skills.push({
      id: "custom.keep-me",
      version: "1.0.0",
      source: "custom",
      stage: "learn",
      scope: ["course"],
      name: { "zh-CN": "保留技能", "en-US": "Keep Me Skill" },
      description: { "zh-CN": "描述", "en-US": "Desc" },
      params: {},
      enabled: true,
      outputType: "document",
    });

    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skill-card-custom.keep-me"));
    fireEvent.click(await screen.findByTestId("skill-delete-custom.keep-me"));
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-cancel"));

    await waitFor(() => expect(screen.queryByTestId("confirm-modal")).not.toBeInTheDocument());
    expect(mockInvoke).not.toHaveBeenCalledWith("skill_delete_custom", expect.anything());
    expect(screen.getByTestId("skill-card-custom.keep-me")).toBeInTheDocument();
  });

  it("T2-M5-02-4: Disabled custom skill is excluded from GenerationPanel", async () => {
    const { course } = seedSkillsBase("en-US");
    mockState.skills.push({
      id: "custom.disabled-skill",
      version: "1.0.0",
      source: "custom",
      stage: "learn",
      scope: ["course", "material"],
      name: { "zh-CN": "已禁用", "en-US": "Disabled Custom" },
      description: { "zh-CN": "描述", "en-US": "Disabled" },
      params: {},
      enabled: false,
      outputType: "document",
    });

    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=generate`);

    expect(await screen.findByTestId("skill-option-ks.learn.lecture-notes")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-option-custom.disabled-skill")).not.toBeInTheDocument();
  });

  it("T2-M5-02-5: Scope-incompatible custom skill is excluded from course and single-file GenerationPanel", async () => {
    const { course, implicitMat } = seedSkillsBase("en-US");
    mockState.skills.push({
      id: "custom.mistake-only",
      version: "1.0.0",
      source: "custom",
      stage: "any",
      scope: ["mistake"],
      name: { "zh-CN": "仅错题", "en-US": "Mistake Only Skill" },
      description: { "zh-CN": "仅错题范围", "en-US": "Mistake scope only" },
      params: {},
      enabled: true,
      outputType: "document",
    });

    await initI18n("en-US");
    await renderApp(`/courses/${course.id}?tab=generate`);
    expect(await screen.findByTestId("skill-option-ks.learn.lecture-notes")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-option-custom.mistake-only")).not.toBeInTheDocument();

    cleanup();
    await renderApp(`/files?tab=generate&materialId=${implicitMat.id}`);
    expect(await screen.findByTestId("skill-option-ks.learn.lecture-notes")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-option-custom.mistake-only")).not.toBeInTheDocument();
  });

  it("T1-M5-03-3: SkillImportModal pastes SKILL.md and imports runnable skill_md skill", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skills-import-btn"));
    await screen.findByTestId("skill-import-modal");

    const md = [
      "---",
      "name: Pasted Derivation Helper",
      "description: Step-by-step math derivations",
      "stage: learn",
      "scope:",
      "  - material",
      "  - course",
      "---",
      "",
      "# Derivation Helper",
      "Show every algebraic step clearly.",
    ].join("\n");

    fireEvent.change(screen.getByTestId("skill-import-textarea"), { target: { value: md } });
    fireEvent.click(screen.getByTestId("skill-import-submit"));

    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("skill_import_md", {
        markdown: md,
        filename: null,
      }),
    );
    await waitFor(() => expect(screen.queryByTestId("skill-import-modal")).not.toBeInTheDocument());
    const card = await screen.findByTestId("skill-card-custom.pasted-derivation-helper");
    expect(within(card).getByText("SKILL.md")).toBeInTheDocument();
  });

  it("T1-M5-03-4: SkillImportModal .md file upload populates filename and imports skill", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skills-import-btn"));
    await screen.findByTestId("skill-import-modal");

    const md = "---\nname: Formula Master\nstage: learn\n---\n\n# Formula Master\nDerive equations.";
    const file = new File([md], "formula-master.md", { type: "text/markdown" });
    if (typeof file.text !== "function") {
      Object.defineProperty(file, "text", { value: async () => md });
    }

    const fileInput = screen.getByTestId("skill-import-file-input");
    fireEvent.change(fileInput, { target: { files: [file] } });

    expect(await screen.findByText("Loaded file: formula-master.md")).toBeInTheDocument();
    expect((screen.getByTestId("skill-import-filename") as HTMLInputElement).value).toBe(
      "formula-master.md",
    );

    fireEvent.click(screen.getByTestId("skill-import-submit"));
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("skill_import_md", {
        markdown: md,
        filename: "formula-master.md",
      }),
    );
    expect(await screen.findByTestId("skill-card-custom.formula-master")).toBeInTheDocument();
  });

  it("T1-M5-03-5: Export SKILL.md triggers Blob download and Copy SKILL.md copies to clipboard", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");

    const writeTextMock = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText: writeTextMock },
      configurable: true,
    });
    const anchorClickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});

    await renderApp("/skills");
    fireEvent.click(await screen.findByTestId("skill-card-ks.learn.lecture-notes"));

    const exportBtn = await screen.findByTestId("skill-export-md-btn");
    fireEvent.click(exportBtn);
    expect(mockCreateObjectURL).toHaveBeenCalled();
    expect(anchorClickSpy).toHaveBeenCalled();
    expect(mockRevokeObjectURL).toHaveBeenCalled();

    const copyBtn = screen.getByTestId("skill-copy-md-btn");
    fireEvent.click(copyBtn);
    await waitFor(() => expect(writeTextMock).toHaveBeenCalled());
    expect(writeTextMock.mock.calls[0]?.[0]).toContain("custom.learn.lecture-notes");
    expect(await screen.findByText("Copied")).toBeInTheDocument();
  });

  it("T2-M5-03-2: SkillImportModal displays localized skill_invalid on missing frontmatter", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skills-import-btn"));
    fireEvent.change(await screen.findByTestId("skill-import-textarea"), {
      target: { value: "# Just markdown without frontmatter" },
    });
    fireEvent.click(screen.getByTestId("skill-import-submit"));

    const err = await screen.findByTestId("skill-import-error");
    expect(err).toHaveAttribute("role", "alert");
    expect(err).toHaveTextContent(/Invalid skill definition or template/i);
    expect(screen.getByTestId("skill-import-modal")).toBeInTheDocument();
  });

  it("T2-M5-03-3: SkillImportModal rejects empty or missing-body SKILL.md", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skills-import-btn"));
    fireEvent.change(await screen.findByTestId("skill-import-textarea"), {
      target: { value: "---\nname: Empty Body\n---\n   \n" },
    });
    fireEvent.click(screen.getByTestId("skill-import-submit"));

    const err = await screen.findByTestId("skill-import-error");
    expect(err).toHaveTextContent(/instruction body cannot be empty/i);
    expect(screen.getByTestId("skill-import-modal")).toBeInTheDocument();
  });

  it("T2-M5-03-4: SkillImportModal rejects builtin slug collision on import", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skills-import-btn"));
    fireEvent.change(await screen.findByTestId("skill-import-textarea"), {
      target: { value: "---\nid: ks.learn.lecture-notes\nname: Hijack\n---\nBody content" },
    });
    fireEvent.click(screen.getByTestId("skill-import-submit"));

    const err = await screen.findByTestId("skill-import-error");
    expect(err).toHaveTextContent(/Cannot overwrite builtin skill/i);
    expect(screen.getByTestId("skill-import-modal")).toBeInTheDocument();
  });

  it("T2-M5-03-5: Escape and backdrop clicks close SkillImportModal and SkillEditorModal cleanly when idle", async () => {
    seedSkillsBase("en-US");
    await initI18n("en-US");
    await renderApp("/skills");

    // Import modal: Escape + backdrop
    fireEvent.click(await screen.findByTestId("skills-import-btn"));
    await screen.findByTestId("skill-import-modal");
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("skill-import-modal")).not.toBeInTheDocument());

    fireEvent.click(screen.getByTestId("skills-import-btn"));
    fireEvent.click(await screen.findByTestId("skill-import-backdrop"));
    await waitFor(() => expect(screen.queryByTestId("skill-import-modal")).not.toBeInTheDocument());

    // Editor modal: Escape + backdrop
    fireEvent.click(screen.getByTestId("skills-create-btn"));
    await screen.findByTestId("skill-editor-modal");
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("skill-editor-modal")).not.toBeInTheDocument());

    fireEvent.click(screen.getByTestId("skills-create-btn"));
    fireEvent.click(await screen.findByTestId("skill-editor-backdrop"));
    await waitFor(() => expect(screen.queryByTestId("skill-editor-modal")).not.toBeInTheDocument());
  });

  it("T3-M5-03: Bilingual zh-CN <-> en-US and dark theme persist across SkillsPage, modals, and HomePage", async () => {
    seedSkillsBase("zh-CN");
    await initI18n("zh-CN");
    await renderApp("/");

    expect(
      await screen.findByText("今日任务"),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("link", { name: "Skills" }));
    expect(
      await screen.findByText("管理内置技能、自定义学习工作流与 SKILL.md 导入导出。"),
    ).toBeInTheDocument();

    const langBtn = screen.getByTitle("切换语言");
    await waitFor(() => expect(langBtn).toBeEnabled());
    fireEvent.click(langBtn);
    expect(
      await screen.findByText("Manage built-in skills, custom study workflows, and SKILL.md import/export."),
    ).toBeInTheDocument();

    fireEvent.click(screen.getByTitle("Toggle theme"));
    await waitFor(() => expect(document.documentElement.classList.contains("dark")).toBe(true));
    expect(mockState.settings.uiLang).toBe("en-US");
    expect(mockState.settings.theme).toBe("dark");

    // Open SkillEditorModal and toggle YAML mode
    fireEvent.click(screen.getByTestId("skills-create-btn"));
    const editorModal = await screen.findByTestId("skill-editor-modal");
    expect(within(editorModal).getByText("New Custom Skill")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("skill-editor-yaml-toggle"));
    expect(await screen.findByTestId("skill-editor-yaml-textarea")).toBeInTheDocument();
    fireEvent.keyDown(window, { key: "Escape" });

    // Open SkillImportModal
    fireEvent.click(screen.getByTestId("skills-import-btn"));
    expect(await screen.findByText("Import Skill")).toBeInTheDocument();
    fireEvent.keyDown(window, { key: "Escape" });

    // Verify HomePage reflects updated en-US Today's Tasks and dark theme persists
    fireEvent.click(screen.getByRole("link", { name: "Home" }));
    expect(
      await screen.findByText("Today's Tasks"),
    ).toBeInTheDocument();
    expect(document.documentElement.classList.contains("dark")).toBe(true);
  });

  it("T1-M5-03-6: SkillsPage exports .ksskill and SkillImportModal imports .ksskill with script-disabled warning", async () => {
    seedSkillsBase("zh-CN");
    mockDialogSave.mockResolvedValue("C:\\tmp\\lecture-notes.ksskill");
    mockDialogOpen.mockResolvedValue("C:\\tmp\\scripted.ksskill");
    mockState.ksskillImportConfig = {
      slug: "custom.e2e-ksskill",
      warnings: ["附带脚本已默认禁用"],
      skippedScripts: ["scripts/helper.py"],
    };

    await initI18n("zh-CN");
    await renderApp("/skills");

    fireEvent.click(await screen.findByTestId("skill-export-ksskill-btn"));
    await waitFor(() => expect(mockState.ksskillExports).toHaveLength(1));

    fireEvent.click(screen.getByTestId("skills-import-btn"));
    fireEvent.click(await screen.findByTestId("skill-import-ksskill-btn"));

    const warn = await screen.findByTestId("skill-import-warnings");
    expect(warn).toHaveTextContent("附带脚本已默认禁用");
    expect(warn).toHaveTextContent("scripts/helper.py");
  });

  it("T1-M5-02-6: PlaygroundPage toggles smart-skill-toggle and renders auto-selected-skills-badge", async () => {
    seedSkillsBase("en-US");
    window.localStorage.removeItem("knowstar.smartSkillMode");
    mockState.tutorAutoSelectedSkills = ["custom.smart-helper"];

    await initI18n("en-US");
    await renderApp("/playground");

    const textarea = await screen.findByPlaceholderText(/Ask something/i);
    expect(screen.queryByTestId("smart-skill-toggle")).toBeNull();
    expect(screen.queryByTestId("smart-skill-chip")).toBeNull();
    fireEvent.change(textarea, { target: { value: "/smart" } });
    fireEvent.click(await screen.findByTestId("smart-skill-toggle"));
    expect(screen.getByTestId("smart-skill-chip")).toBeInTheDocument();
    expect(textarea).toHaveValue("");
    fireEvent.change(textarea, { target: { value: "Explain DP memoization" } });
    fireEvent.click(screen.getByTestId("tutor-send-btn"));

    const badge = await screen.findByTestId("auto-selected-skills-badge");
    expect(badge).toHaveTextContent("custom.smart-helper");
  });
});
