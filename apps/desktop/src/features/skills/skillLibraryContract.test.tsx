import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { GenerationPanel } from "@/components/GenerationPanel";
import { SkillsPage } from "@/features/skills/SkillsPage";
import i18n from "@/i18n";
import type {
  CostEstimate,
  Material,
  MaterialDetail,
  RunSkillRequest,
  SaveCustomSkillInput,
  SkillDetail,
  SkillView,
  TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";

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

  it("uses the standard detail tier and preserves the enum while duplicating a built-in skill", async () => {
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

    const lectureNotesDetail: SkillDetail = {
      ...learnSkills[0],
      definitionYaml: [
        "id: ks.learn.lecture-notes",
        'version: "1.1.0"',
        "name:",
        "  zh-CN: 章节讲义",
        "  en-US: Chapter Lecture Notes",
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
          "<!-- SYSTEM -->\n{{ detail_instructions }}\n## 本章要点\n<!-- USER -->\n{{ ctx.output.formattedContext }}",
        "prompts/en-US.md.j2":
          "<!-- SYSTEM -->\n{{ detail_instructions }}\n## Chapter Highlights\n<!-- USER -->\n{{ ctx.output.formattedContext }}",
      },
      skillMd: "---\nid: custom.learn.lecture-notes\n---\n\nLecture notes prompt",
      createdAt: 1000,
      updatedAt: 1000,
    };

    const startedReqs: RunSkillRequest[] = [];
    const savedCustomInputs: SaveCustomSkillInput[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return learnSkills;
      if (cmd === "skill_get") return lectureNotesDetail;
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
          ...lectureNotesDetail,
          id: "custom.learn.lecture-notes-custom",
          source: "custom",
          definitionYaml: input.definitionYaml ?? lectureNotesDetail.definitionYaml,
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

    // Duplicating the built-in lecture notes skill preserves the detail enum.
    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    fireEvent.change(await screen.findByTestId("skills-source-filter"), {
      target: { value: "builtin" },
    });
    await screen.findByTestId("skill-card-ks.learn.lecture-notes");
    expect(screen.queryByTestId("skill-edit-btn")).not.toBeInTheDocument();

    fireEvent.click(await screen.findByTestId("skill-duplicate-btn"));
    const yamlBox = (await screen.findByTestId(
      "skill-editor-yaml-textarea",
    )) as HTMLTextAreaElement;
    expect(yamlBox.value).toContain('id: "custom.learn.lecture-notes-custom"');
    expect(yamlBox.value).toContain("values: [brief, standard, deep]");
    expect(yamlBox.value).toContain("default: standard");

    fireEvent.click(screen.getByTestId("skill-editor-save"));
    await waitFor(() => expect(savedCustomInputs).toHaveLength(1));
  });
});
