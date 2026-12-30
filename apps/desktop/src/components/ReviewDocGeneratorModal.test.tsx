import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { Route } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { CourseDetailPage } from "@/features/courses/CourseDetailPage";
import { api, type TaskView } from "@/lib/ipc";
import { decodeReviewQuote, decodeSourceList } from "@/lib/reviewIpc";
import source from "@/lib/review-fixtures/source.json";
import quote from "@/lib/review-fixtures/quote.json";
import mixed from "@/lib/review-fixtures/mixed.json";
import personal from "@/lib/review-fixtures/personal.json";
import type { Course, Material, ReviewSkillRecommendation, SkillView } from "@/lib/ipc";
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
    params: {
      detail: { type: "enum", values: ["brief", "standard", "deep"], default: "standard" },
    },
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
    params: {
      detail: { type: "enum", values: ["brief", "standard", "deep"], default: "standard" },
    },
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
      {
        skillId: "ks.review.outline",
        name: "复习大纲",
        source: "builtin",
        enabled: true,
        autoSelected: false,
        reason: "框架速览",
        score: 62,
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

  it("waits for every outline, then submits chapters in course order after rechecking a parent", async () => {
    let finishSecond!: () => void;
    const started: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return SAMPLE_SKILLS.map((s) => ({ ...s, enabled: true }));
      if (cmd === "skill_recommend_for_review") return makeRecommendation(false);
      if (cmd === "skill_estimate_cost") return { estimatedCostCny: 0.012, currency: "CNY", isDeepseekPricing: true, chapterQuoteId: "valid-quote" };
      if (cmd === "material_get") {
        const id = (args as { id: string }).id;
        const chapter = { id, materialId: id, parentId: null, ord: 0, level: 1, title: "Unit " + id, pageStart: 1, pageEnd: 8 };
        if (id === "m2") {
          return new Promise((resolve) => {
            finishSecond = () => resolve({ sections: [chapter] });
          });
        }
        return { sections: [chapter, { ...chapter, id: "child", parentId: id, ord: 1, level: 2, title: "Subsection" }] };
      }
      if (cmd === "task_start_skill") {
        started.push((args as { req: unknown }).req);
        return { id: "ordered-guide" };
      }
      return undefined;
    });
    renderWithProviders(
      <ReviewDocGeneratorModal
        isOpen onClose={vi.fn()} scopeKind="course" scopeId="c1"
        scopeLabel="Algorithms" materials={SAMPLE_MATERIALS}
      />,
      { route: "/courses/c1", path: "/courses/:courseId" },
    );
    fireEvent.click(screen.getByTestId("review-mode-chapters"));
    await screen.findByTestId("review-primary-skill-ks.review.study-guide");
    fireEvent.click(screen.getByTestId("review-scope-custom-btn"));
    const first = await screen.findByLabelText(/Unit m1/);
    expect(screen.getByTestId("review-doc-start-btn")).toBeDisabled();
    finishSecond();
    expect(await screen.findByLabelText(/Unit m2/)).toBeChecked();
    expect(first).toBeChecked();
    fireEvent.click(first);
    expect(screen.getByLabelText(/Subsection/)).not.toBeChecked();
    fireEvent.click(first);
    expect(screen.getByLabelText(/Subsection/)).toBeChecked();
    fireEvent.click(screen.getByLabelText(/Subsection/));
    expect(first).not.toBeChecked();
    expect(screen.getByLabelText(/Unit m2/)).toBeChecked();
    fireEvent.click(first);
    await waitFor(() => expect(screen.getByTestId("review-doc-start-btn")).toBeEnabled());
    fireEvent.click(screen.getByTestId("review-doc-start-btn"));
    await waitFor(() => expect(started[0]).toMatchObject({ sectionIds: ["m1", "child", "m2"], chapterQuoteId: "valid-quote" }));
  });

  it("retries a failed outline without silently dropping its chapters", async () => {
    let available = false;
    mockIPC((cmd) => {
      if (cmd === "skill_list") return SAMPLE_SKILLS.map((s) => ({ ...s, enabled: true }));
      if (cmd === "skill_recommend_for_review") return makeRecommendation(false);
      if (cmd === "skill_estimate_cost") return { estimatedCostCny: 0.012, currency: "CNY", isDeepseekPricing: true, chapterQuoteId: "valid-quote" };
      if (cmd === "material_get") {
        if (!available) throw new Error("temporary error");
        return { sections: [{ id: "one", parentId: null, ord: 0, level: 1, title: "Recovered", pageStart: 1, pageEnd: 8 }] };
      }
      return undefined;
    });
    renderWithProviders(
      <ReviewDocGeneratorModal
        isOpen onClose={vi.fn()} scopeKind="course" scopeId="c1"
        scopeLabel="Algorithms" materials={[SAMPLE_MATERIALS[0]]}
      />,
      { route: "/courses/c1", path: "/courses/:courseId" },
    );
    fireEvent.click(screen.getByTestId("review-mode-chapters"));
    await screen.findByTestId("review-primary-skill-ks.review.study-guide");
    fireEvent.click(screen.getByTestId("review-scope-custom-btn"));
    const retry = await screen.findByText(/部分目录加载失败/);
    expect(screen.queryByText(/资料暂无目录/)).toBeNull();
    expect(screen.getByTestId("review-doc-start-btn")).toBeDisabled();
    available = true;
    fireEvent.click(retry);
    expect(await screen.findByLabelText(/Recovered/)).toBeChecked();
    await waitFor(() => expect(screen.getByTestId("review-doc-start-btn")).toBeEnabled());
  });

  it("loads smart review skill recommendations, adapts to goal presets, explicitly enables recommended community addons, and starts task", async () => {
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
          chapterQuoteId: "addon-quote",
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

    fireEvent.click(screen.getByTestId("review-mode-chapters"));

    // 1. Displays scope summary & recommends ks.review.study-guide + 2 community addons
    const summary = await screen.findByTestId("review-doc-scope-summary");
    expect(summary).toHaveTextContent("2");
    expect(summary).toHaveTextContent("54");

    const studyGuideBtn = await screen.findByTestId("review-primary-skill-ks.review.study-guide");
    expect(studyGuideBtn).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("review-primary-recommended-ks.review.study-guide")).toBeInTheDocument();

    const skillToggle = screen.getByTestId("review-primary-toggle");
    expect(screen.queryByTestId("review-primary-skill-ks.review.cram-sheet")).toBeNull();
    fireEvent.click(skillToggle);
    expect(screen.getByTestId("review-primary-skill-ks.review.cram-sheet")).toBeVisible();
    fireEvent.click(skillToggle);
    const addons = screen.getByTestId("review-addon-toggle");
    expect(addons).toHaveTextContent("Mermaid");
    expect(screen.getByTestId("review-doc-auto-enable-notice")).toBeVisible();
    fireEvent.click(addons);
    const mermaidBtn = await screen.findByTestId("review-addon-rec-community.markdown-mermaid-writing");
    expect(mermaidBtn).toBeVisible();
    expect(mermaidBtn).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(addons);
    expect(mermaidBtn).not.toBeVisible();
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

    // An explicit enable action is separate from submitting the final quote.
    expect(toggledSlugs).toEqual([]);
    expect(startedReqs).toEqual([]);
    expect(screen.getByTestId("review-doc-start-btn")).toBeDisabled();
    fireEvent.click(screen.getByTestId("review-enable-recommended"));
    const preview = await screen.findByTestId("review-doc-cost-estimate");
    await waitFor(() => expect(preview).toHaveTextContent(/^预估费用 ¥0\.01$/));
    expect(preview).not.toHaveTextContent(/tokens|deepseek|步骤|3200|1600/i);
    expect(startedReqs).toEqual([]);
    await waitFor(() => expect(screen.getByTestId("review-doc-start-btn")).toBeEnabled());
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
      chapterQuoteId: "addon-quote",
    });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(useTaskDrawerStore.getState().isOpen).toBe(true);
    expect(useTaskDrawerStore.getState().selectedTaskId).toBe("task_rev_1");
  });


  it("requotes chapter edits, sends only the matching quote, and never starts the page writer", async () => {
    const requests: unknown[] = [];
    const starts: unknown[] = [];
    const newStart = vi.spyOn(api, "reviewStart");
    mockIPC((cmd, args) => {
      if (cmd === "skill_list") return SAMPLE_SKILLS.map((skill) => ({ ...skill, enabled: true }));
      if (cmd === "skill_recommend_for_review") return makeRecommendation(false);
      if (cmd === "skill_estimate_cost") {
        requests.push((args as { req: unknown }).req);
        return { chapterQuoteId: "chapter-" + requests.length, estimatedCostCny: 0.06, currency: "CNY", isDeepseekPricing: true };
      }
      if (cmd === "task_start_skill") {
        starts.push((args as { req: unknown }).req);
        return { id: "chapters" };
      }
      return [];
    });
    renderWithProviders(
      <ReviewDocGeneratorModal isOpen onClose={vi.fn()} scopeKind="course" scopeId="c1" materials={SAMPLE_MATERIALS} />,
    );
    expect(screen.getByTestId("review-mode-pages")).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByTestId("review-mode-chapters"));
    const start = screen.getByTestId("review-doc-start-btn");
    await waitFor(() => expect(start).toBeEnabled());
    expect(requests).toHaveLength(1);
    fireEvent.click(screen.getByTestId("review-detail-tier-deep"));
    expect(start).toBeDisabled();
    fireEvent.click(start);
    expect(starts).toHaveLength(0);
    await waitFor(() => expect(start).toBeEnabled());
    expect(requests).toHaveLength(2);
    expect(requests[1]).toMatchObject({ detail: "deep", skillId: "ks.review.study-guide" });
    fireEvent.click(start);
    await waitFor(() => expect(starts).toEqual([{ ...requests[1] as object, chapterQuoteId: "chapter-2" }]));
    expect(newStart).not.toHaveBeenCalled();
  });

  it("discloses chapter recommendations first and recovers from an estimate failure without sending", async () => {
    const commands: string[] = [];
    let attempts = 0;
    mockIPC((cmd) => {
      commands.push(cmd);
      if (cmd === "skill_list") return SAMPLE_SKILLS.map((skill) => ({ ...skill, enabled: true }));
      if (cmd === "skill_recommend_for_review") return makeRecommendation(true);
      if (cmd === "skill_estimate_cost") {
        if (++attempts === 1) throw { code: "review_source_stale", message: "" };
        return { chapterQuoteId: "fresh", estimatedCostCny: 0.007, currency: "CNY", isDeepseekPricing: true };
      }
      return [];
    });
    renderWithProviders(
      <ReviewDocGeneratorModal isOpen onClose={vi.fn()} scopeKind="course" scopeId="c1" materials={SAMPLE_MATERIALS} />,
    );
    expect(screen.getByText(i18n.t("review.v1.chapterModeHint"))).toBeVisible();
    expect(commands).not.toContain("skill_recommend_for_review");
    fireEvent.click(screen.getByTestId("review-mode-chapters"));
    const start = screen.getByTestId("review-doc-start-btn");
    const retry = await screen.findByText(i18n.t("review.v1.retry"));
    expect(start).toBeDisabled();
    fireEvent.click(start);
    fireEvent.click(retry);
    await waitFor(() => expect(start).toBeEnabled());
    expect(screen.getByTestId("review-doc-cost-estimate")).toHaveTextContent("预估费用 < ¥0.01");
    expect(attempts).toBe(2);
    expect(commands).not.toContain("task_start_skill");
    expect(commands).not.toContain("review_start");
    fireEvent.click(screen.getByTestId("review-mode-pages"));
    expect(screen.queryByTestId("review-doc-cost-estimate")).toBeNull();
    expect(screen.getByTestId("review-model-select")).toBeVisible();
  });

  function setupStyles(rows = decodeSourceList(source)) {
    const materials = rows.map((row, i) => ({
      ...SAMPLE_MATERIALS[i],
      courseId: "digital",
      id: row.materialId,
      pageCount: row.pageCount,
    }));
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
    const start = vi.spyOn(api, "reviewStart");
    const estimate = vi.spyOn(api, "reviewEstimate").mockImplementation(async (draft) => {
      const reusedUnits = draft.forceReanalysis ? 0 : 4;
      return decodeReviewQuote({
        ...quote,
        lines: [{ ...quote.lines[0], reusedUnits }, ...quote.lines.slice(1)],
      });
    });
    const modal = (isOpen: boolean, initialStyle?: "cram" | "layered") => (
      <ReviewDocGeneratorModal
        isOpen={isOpen}
        onClose={() => {}}
        scopeKind="course"
        scopeId="digital"
        initialStyle={initialStyle}
        materials={materials}
      />
    );
    const { rerender } = renderWithProviders(modal(true));
    const get = (id: string) => screen.getByTestId("review-" + id);
    const click = (id: string) => fireEvent.click(get(id));
    const change = (id: string, value: string) => fireEvent.change(get(id), { target: { value } });
    const latest = async () => {
      await waitFor(() => expect(get("doc-start-btn")).toBeEnabled());
      return estimate.mock.calls.at(-1)![0];
    };
    const reopen = (style?: "cram" | "layered") => {
      rerender(modal(false));
      rerender(modal(true, style));
    };
    return { get, click, change, start, latest, estimate, reopen };
  }

  it("starts a fresh full-course preview after outline revision if the previous preview was untouched", async () => {
    const rows = decodeSourceList(source);
    const { latest, reopen, start } = setupStyles(rows);
    await latest();
    const updated = rows.map((row) => ({ ...row, revision: row.revision + "-outline" }));
    vi.mocked(api.reviewSourceList).mockResolvedValue(updated);
    reopen();
    await waitFor(() => expect(screen.queryByTestId("review-changed-alpha")).toBeNull());
    await waitFor(() => expect(vi.mocked(api.reviewEstimate).mock.calls.at(-1)?.[0].parts.map((p) => p.range.revision)).toEqual(updated.map((r) => r.revision)));
    expect((await latest()).parts.map((p) => p.range.endPage)).toEqual(updated.map((row) => row.pageCount));
    expect(start).not.toHaveBeenCalled();
  });

  it("keeps edited ranges locked until updated sources are explicitly confirmed, then re-quotes without widening", async () => {
    const rows = decodeSourceList(source);
    const { click, latest, reopen, get, start } = setupStyles(rows);
    await latest();
    click("scope-custom-btn");
    click("file-alpha");
    click("chapter-alpha-alpha-c");
    const before = await latest();
    const updated = rows.map((row) => ({ ...row, revision: row.revision + "-outline" }));
    vi.mocked(api.reviewSourceList).mockResolvedValue(updated);
    reopen();
    await screen.findByTestId("review-changed-alpha");
    expect(get("doc-start-btn")).toBeDisabled();
    click("keep-all");
    expect((await latest()).parts).toEqual(before.parts.map((p) => ({
      ...p, range: { ...p.range, revision: p.range.revision + "-outline" },
    })));
    expect(start).not.toHaveBeenCalled();
  });

  it("never clamps an invalid old range to a shorter updated file during bulk confirmation", async () => {
    const rows = decodeSourceList(source);
    const { latest, click, reopen, get, start } = setupStyles(rows);
    await latest();
    click("scope-custom-btn");
    click("file-beta");
    click("chapter-beta-beta-c");
    await latest();
    vi.mocked(api.reviewSourceList).mockResolvedValue(rows.map((row, i) => ({
      ...row,
      revision: row.revision + "-short",
      ...(i === 0 ? { pageCount: row.pageCount - 1, pages: row.pages.slice(0, -1) } : {}),
    })));
    reopen();
    await screen.findByTestId("review-changed-alpha");
    expect(get("keep-all")).toBeDisabled();
    click("keep-all");
    expect(get("doc-start-btn")).toBeDisabled();
    expect(start).not.toHaveBeenCalled();
  });

  it("does not count per-slide navigation as an outline, but counts prepared chapters", async () => {
    const rows = decodeSourceList(source);
    for (const row of rows) {
      row.chapters = row.pages.map(({ page }) => ({
        id: row.materialId + page, title: String(page), origin: "local", startPage: page, endPage: page,
      }));
    }
    const { get, latest } = setupStyles(rows);
    await latest();
    expect(get("doc-scope-summary")).toHaveTextContent("2 份资料 · 64 页");
    expect(get("doc-scope-summary")).not.toHaveTextContent("个章节");
  });

  it("counts the refined outline once when the local slide entries are also present", async () => {
    const rows = decodeSourceList(source);
    for (const row of rows) {
      row.chapters = [
        ...row.pages.map(({ page }) => ({
          id: row.materialId + page, title: String(page), origin: "local" as const, startPage: page, endPage: page,
        })),
        { id: row.materialId + "-ai", title: "提炼", origin: "ai", startPage: 1, endPage: row.pageCount },
      ];
    }
    const { get, latest } = setupStyles(rows);
    await latest();
    expect(get("doc-scope-summary")).toHaveTextContent("2 份资料 · 64 页 · 2 个章节");
    fireEvent.click(get("scope-custom-btn"));
    expect(get("chapter-alpha-alpha-ai")).toBeInTheDocument();
    expect(screen.queryByTestId("review-chapter-alpha-alpha1")).toBeNull();
    expect(get("from-alpha")).toBeInTheDocument();
  });

  it("counts multi-page sections together with genuine single-page sections", async () => {
    const { get, latest } = setupStyles();
    await latest();
    expect(get("doc-scope-summary")).toHaveTextContent("2 份资料 · 64 页 · 2 个章节");
  });

  it("separates vector notices, received readings and unresolved pages with a visible preview entry", async () => {
    const rows = decodeSourceList(source);
    const file = rows[0];
    file.pdfPreview = true;
    Object.assign(file.pages[0], { state: "partial", warnings: ["pdf_page_render", "vector_graphics"] });
    Object.assign(file.pages[1], { state: "partial", warnings: ["vector_graphics", "image_mask", "pdf_page_render"] });
    Object.assign(file.pages[2], { state: "partial", recognized: true, warnings: ["vector_graphics", "pdf_page_render"] });
    const { get, click, latest, estimate, start } = setupStyles(rows);
    estimate.mockResolvedValueOnce(decodeReviewQuote({
      ...quote,
      warnings: ["alpha 第 1 页仅部分可读", "alpha p.2: partial", "alpha p.3: partial", "beta p.9: unreadable"],
    }));
    await latest();
    expect(get("more")).not.toHaveAttribute("open");
    expect(get("prepare-open")).toBeVisible();
    expect(get("price-toggle")).toHaveTextContent("1 页含矢量图，已提取文字");
    expect(get("price-toggle")).toHaveTextContent("1 页已识别，仍需核对");
    expect(get("price-toggle")).toHaveTextContent("1 页的图文或公式待核对");
    expect(get("price-toggle")).toHaveTextContent("1 页无可读正文");
    click("price-toggle");
    expect(get("price-details")).toHaveTextContent("已提取文字，含矢量图 · 1");
    click("scope-custom-btn");
    expect(get("vectorRead-alpha")).toHaveTextContent("· 1");
    expect(get("partial-alpha")).toHaveTextContent("· 2");
    expect(get("readCheck-alpha")).toHaveTextContent("· 3");
    click("prepare-open");
    click("prepare-priority");
    expect(get("prepare-page-alpha-2")).toBeChecked();
    expect(get("prepare-page-alpha-1")).not.toBeChecked();
    expect(get("prepare-page-alpha-3")).not.toBeChecked();
    expect(start).not.toHaveBeenCalled();
  });

  it("shows a compact estimate and requotes same-name models from separate providers", async () => {
    const caps = { vision: false, json: true, tools: false, reasoning: false };
    const providers = ["First", "Second"].map((name) => ({
      id: "private-" + name, name, kind: "local" as const, hasKey: false, baseUrl: "",
      models: [{ id: "writer", displayName: "Writer", caps }],
    }));
    vi.spyOn(api, "providersList").mockResolvedValue(providers);
    const { get, latest, estimate, change, click, start } = setupStyles();
    expect(await latest()).toMatchObject({ directSource: true, forceReanalysis: false });
    expect(get("more")).not.toHaveAttribute("open");
    expect(get("price-details")).not.toHaveAttribute("open");
    expect(get("prepare-open")).not.toBeVisible();
    expect(get("model-select")).toBeVisible();
    expect(get("model-select")).toHaveTextContent("Second · Writer");
    const id = "01a2b7c3-861b-7774-8ea3-fd51cb403e43";
    for (const provider of providers) {
      const modelOverride = { providerId: provider.id, model: "writer" };
      estimate.mockResolvedValueOnce(decodeReviewQuote({
        ...quote,
        targets: quote.targets.map((row) => ({ ...row, providerId: provider.id, modelId: "writer" })),
        warnings: [...Array.from({ length: 165 }, (_, i) => id + " 第 " + (i + 1) + " 页仅部分可读"),
          "alpha 第 9 页无可读正文", "beta p.3: unreadable"],
      }));
      change("model-select", JSON.stringify([provider.id, "writer"]));
      expect(get("doc-start-btn")).toBeDisabled();
      expect((await latest()).modelOverride).toEqual(modelOverride);
      expect(get("doc-cost-estimate")).toHaveTextContent("165 页的图文或公式待核对");
      expect(get("doc-cost-estimate")).toHaveTextContent("2 页无可读正文");
      expect(get("doc-cost-estimate")).not.toHaveTextContent(id);
      expect(get("doc-cost-estimate")).not.toHaveTextContent(provider.id);
    }
    click("price-toggle");
    expect(get("doc-cost-estimate")).toHaveTextContent("1–165");
    expect(get("doc-cost-estimate")).toHaveTextContent(source[0].title);
    change("model-select", "");
    expect(await latest()).not.toHaveProperty("modelOverride");
    expect(start).not.toHaveBeenCalled();
  });

  it("allows retests without records and clears both explicit permissions on reopening", async () => {
    const { get, click, latest, estimate, reopen, start } = setupStyles();
    await latest();
    expect(get("prepare-retests")).not.toBeChecked();
    click("more-toggle");
    expect(screen.getByText(i18n.t("review.v1.retestHint"))).toBeVisible();
    estimate.mockResolvedValueOnce(
      decodeReviewQuote({
        ...personal.quote,
        lines: personal.quote.lines.filter((line) => !line.kind.startsWith("personal_")),
        targets: personal.quote.targets.filter((line) => !line.kind.startsWith("personal_")),
      }),
    );
    click("prepare-retests");
    expect(await latest()).toMatchObject({ personal: null, prepareRetests: true });
    click("price-toggle");
    expect(get("unknown-retest")).toBeVisible();
    click("personal-options");
    click("personal-notes-alpha-alpha-c");
    expect((await latest()).personal?.selections[0].recordType).toBe("notes");
    reopen();
    expect(await latest()).toMatchObject({ personal: null, prepareRetests: false });
    expect(get("prepare-retests")).not.toBeChecked();
    expect(screen.queryByTestId("review-personal-grants")).toBeNull();
    expect(start).not.toHaveBeenCalled();
  });

  it("pairs each deep writing charge with its own model after an entirely reused analysis", async () => {
    const { get, click, latest, estimate, start } = setupStyles();
    await latest();
    const [analysis, compose, overview] = quote.lines;
    const main = { providerId: "subscription", modelId: "writer" };
    const verifier = { providerId: "metered", modelId: "checker" };
    const warning = "部分价格未知或使用套餐额度，请核对供应商用量。";
    estimate.mockResolvedValueOnce(
      decodeReviewQuote({
        ...quote,
        lines: [
          { ...analysis, promptTokens: 0, completionTokens: 0, costCny: 0, reusedUnits: 64 },
          { ...overview, costCny: null },
          { ...compose, promptTokens: 2100, completionTokens: 810, costCny: null },
          { ...compose, promptTokens: 3300, completionTokens: 420, costCny: 0.1234 },
        ],
        targets: [
          { kind: "overview", ...main },
          { kind: "compose", ...main },
          { kind: "compose", ...verifier },
        ],
        warnings: [warning],
      }),
    );
    click("detail-tier-deep");
    expect((await latest()).detail).toBe("deep");
    const writer = get("unknown-compose").parentElement;
    const checker = screen.getByText(
      i18n.t("generate.estimateCostCny", { cost: "¥0.1234" }),
    ).parentElement;
    expect(writer).toHaveTextContent("writer");
    expect(writer).not.toHaveTextContent("subscription");
    expect(writer).toHaveTextContent(/2100.*810/);
    expect(writer).toHaveTextContent(i18n.t("review.v1.unknown"));
    expect(writer).not.toHaveTextContent("checker");
    expect(checker).toHaveTextContent("checker");
    expect(checker).not.toHaveTextContent("metered");
    expect(checker).toHaveTextContent(/3300.*420/);
    expect(checker).not.toHaveTextContent("writer");
    expect(checker).not.toHaveTextContent(i18n.t("review.v1.unknown"));
    const estimateBox = get("doc-cost-estimate");
    expect(estimateBox.textContent?.match(/writer/g)).toHaveLength(2);
    expect(estimateBox.textContent?.match(/checker/g)).toHaveLength(1);
    expect(get("analysis-reused").parentElement).not.toHaveTextContent(/writer|checker/);
    expect(get("known-subtotal")).toHaveTextContent("0.1234");
    expect(estimateBox).toHaveTextContent(warning);
    expect(start).not.toHaveBeenCalled();
  });

  it("quotes the same pages in all four styles, then adds one physical page, removes beta and requotes every forced analysis", async () => {
    const { get, click, change, latest, estimate, start, reopen } = setupStyles();
    await latest();
    click("scope-custom-btn");
    click("file-alpha");
    click("chapter-alpha-alpha-c");
    click("file-beta");
    click("chapter-beta-beta-c");
    click("detail-tier-deep");
    estimate.mockClear();
    for (const style of ["layered", "primer", "cram", "exam"]) {
      click(style === "layered" ? "primary-skill-ks.review.study-guide" : "style-" + style);
      expect(get("doc-start-btn")).toBeDisabled();
      expect(await latest()).toMatchObject({
        detail: "deep",
        forceReanalysis: false,
        parts: mixed.parts.map((p) => ({ ...p, style })),
      });
      expect(get("analysis-reused")).toHaveTextContent("4");
      expect(get("unknown-analysis")).toBeInTheDocument();
      expect(get("known-subtotal")).toHaveTextContent("0.2000");
    }
    expect(estimate).toHaveBeenCalledTimes(4);
    change("from-alpha", "48");
    change("to-alpha", "48");
    click("add-alpha");
    expect((await latest()).parts.map((p) => p.range.startPage)).toEqual([8, 48, 14]);
    click("chapter-beta-beta-c");
    const remaining = (await latest()).parts;
    expect(remaining.map((p) => p.range.materialId)).toEqual(["alpha", "alpha"]);
    for (const force of [true, false, true]) {
      click("force");
      expect(get("doc-start-btn")).toBeDisabled();
      expect(await latest()).toMatchObject({ parts: remaining, forceReanalysis: force });
      expect(get("analysis-reused")).toHaveTextContent(force ? "0" : "4");
    }
    reopen();
    expect(await latest()).toMatchObject({ parts: remaining, forceReanalysis: false });
    expect(start).not.toHaveBeenCalled();
  });

  it("overrides a file, chapter and temporary range without widening gaps or losing mixed styles on reopen", async () => {
    const { click, change, get, latest, reopen } = setupStyles();
    await latest();
    click("scope-custom-btn");
    click("file-alpha");
    click("chapter-alpha-alpha-c");
    click("file-beta");
    click("chapter-beta-beta-c");
    change("chapter-style-alpha-alpha-c", "primer");
    change("file-style-beta", "exam");
    click("force");
    expect(await latest()).toEqual(mixed);
    change("from-alpha", "9");
    change("to-alpha", "9");
    change("range-style-alpha", "cram");
    click("add-alpha");
    const split = (await latest()).parts;
    expect(split.map((p) => [p.range.startPage, p.range.endPage, p.style])).toEqual([
      [8, 8, "primer"],
      [9, 9, "cram"],
      [10, 10, "primer"],
      [14, 14, "exam"],
    ]);
    expect(get("chapter-alpha-alpha-c")).toBeChecked();
    expect(get("chapter-style-alpha-alpha-c")).toHaveValue("mixed");
    reopen();
    expect((await latest()).parts).toEqual(split);
    click("scope-all-btn");
    expect((await latest()).parts).toContainEqual(split[1]);
    click("scope-custom-btn");
    expect(get("file-alpha")).toBeChecked();
    click("file-alpha");
    expect((await latest()).parts.every((p) => p.range.materialId === "beta")).toBe(true);
  });

  it("honors the visible style when adding a gap after changing the default", async () => {
    const { click, change, get, latest } = setupStyles();
    await latest();
    click("scope-custom-btn");
    click("file-alpha");
    click("chapter-alpha-alpha-c");
    change("from-alpha", "9");
    change("to-alpha", "12");
    change("range-style-alpha", "exam");
    click("style-primer");
    expect(get("range-style-alpha")).toHaveValue("primer");
    click("add-alpha");
    const parts = (await latest()).parts;
    expect(parts.filter((p) => p.range.materialId === "alpha")).toEqual([
      { range: { ...mixed.parts[0].range, endPage: 12 }, style: "primer" },
    ]);
  });

  it("preselects only cram for quick review and keeps the previous physical ranges without starting", async () => {
    const { click, get, latest, reopen, start } = setupStyles();
    await latest();
    click("scope-custom-btn");
    click("file-alpha");
    click("chapter-alpha-alpha-c");
    const parts = (await latest()).parts;
    reopen("cram");
    expect(await latest()).toMatchObject({
      parts: parts.map((p) => ({ ...p, style: "cram" })),
      customPrompt: null,
      personal: null,
      forceReanalysis: false,
    });
    expect(get("style-cram")).toHaveAttribute("aria-pressed", "true");
    expect(start).not.toHaveBeenCalled();
  });

  it("never reads history or enables skills implicitly and keeps goal presets local", async () => {
    const skills = SAMPLE_SKILLS.map((s) => ({ ...s }));
    const recommendation = vi
      .spyOn(api, "skillRecommendForReview")
      .mockResolvedValue(makeRecommendation());
    const legacy = vi.spyOn(api, "taskStartSkill");
    const start = vi.spyOn(api, "reviewStart");
    vi.spyOn(api, "skillList").mockImplementation(async () => skills.slice());
    const toggle = vi.spyOn(api, "skillToggle").mockImplementation(async (slug, enabled) => {
      const i = skills.findIndex((s) => s.id === slug);
      return (skills[i] = { ...skills[i], enabled });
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
    );
    const summary = await screen.findByTestId("review-doc-scope-summary");
    expect(summary).toHaveTextContent("2");
    expect(summary).toHaveTextContent("54");
    const study = await screen.findByTestId("review-primary-skill-ks.review.study-guide");
    expect(study).toHaveAttribute("aria-pressed", "true");
    fireEvent.click(screen.getByTestId("review-goal-preset-cram"));
    expect(screen.getByTestId("review-doc-goal-input")).toHaveValue(
      i18n.t("review.studyGuide.presets.cramHint"),
    );
    fireEvent.click(screen.getByTestId("review-goal-preset-comprehensive"));
    expect(study).toHaveAttribute("aria-pressed", "true");
    expect(recommendation).not.toHaveBeenCalled();
    expect(toggle).not.toHaveBeenCalled();
    const id = "community.markdown-mermaid-writing";
    const addon = await screen.findByTestId("review-addon-rec-" + id);
    expect(addon).toHaveAttribute("aria-pressed", "false");
    expect(addon).toBeDisabled();
    toggle.mockRejectedValueOnce({ code: "invalid_input", message: "disabled" });
    fireEvent.click(screen.getByTestId("review-enable-" + id));
    await screen.findByRole("alert");
    expect(addon).toBeDisabled();
    fireEvent.click(screen.getByTestId("review-enable-" + id));
    await waitFor(() => expect(addon).toBeEnabled());
    expect(toggle.mock.calls).toEqual([
      [id, true],
      [id, true],
    ]);
    expect(addon).toHaveAttribute("aria-pressed", "false");
    fireEvent.click(addon);
    expect(addon).toHaveAttribute("aria-pressed", "true");
    expect(start).not.toHaveBeenCalled();
    expect(legacy).not.toHaveBeenCalled();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
  });

  it("confirms only manually enabled and selected skills and opens the accepted task in the drawer", async () => {
    const skills = SAMPLE_SKILLS.map((s) => ({ ...s }));
    vi.spyOn(api, "skillList").mockImplementation(async () => skills.slice());
    const toggle = vi.spyOn(api, "skillToggle").mockImplementation(async (slug, enabled) => {
      const i = skills.findIndex((s) => s.id === slug);
      return (skills[i] = { ...skills[i], enabled });
    });
    const rows = decodeSourceList(source);
    const materials = rows.map((row, i) => ({ ...SAMPLE_MATERIALS[i], id: row.materialId }));
    vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
    const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
    const start = vi
      .spyOn(api, "reviewStart")
      .mockResolvedValue({ id: "task_rev_1", status: "running" } as TaskView);
    const onClose = vi.fn();
    const onTaskStarted = vi.fn();
    renderWithProviders(
      <ReviewDocGeneratorModal
        isOpen
        onClose={onClose}
        scopeKind="course"
        scopeId="c1"
        materials={materials}
        onTaskStarted={onTaskStarted}
      />,
    );
    const ids = ["community.markdown-mermaid-writing", "community.i-have-adhd"];
    for (const id of ids) {
      const enable = await screen.findByTestId("review-enable-" + id);
      await waitFor(() => expect(enable).toBeEnabled());
      fireEvent.click(enable);
      const select = screen.getByTestId("review-addon-rec-" + id);
      await waitFor(() => expect(select).toBeEnabled());
      fireEvent.click(select);
    }
    const confirm = screen.getByTestId("review-doc-start-btn");
    await waitFor(() => expect(confirm).toBeEnabled());
    expect(estimate.mock.calls.at(-1)?.[0]).toMatchObject({
      scopeKind: "course",
      scopeId: "c1",
      personal: null,
      addonSkillIds: ids,
    });
    fireEvent.click(confirm);
    await waitFor(() => expect(onClose).toHaveBeenCalledOnce());
    expect(toggle.mock.calls).toEqual(ids.map((id) => [id, true]));
    expect(start).toHaveBeenCalledOnce();
    expect(start.mock.calls[0][0]).toEqual({
      quoteId: "q1",
      digest: "quote-1",
      requestId: expect.any(String),
    });
    expect(onTaskStarted).toHaveBeenCalledWith(expect.objectContaining({ id: "task_rev_1" }));
    expect(useTaskDrawerStore.getState().isOpen).toBe(true);
    expect(useTaskDrawerStore.getState().selectedTaskId).toBe("task_rev_1");
  });

  it("clears stale prices, locks controls and replays only the confirmed request even after reopening", async () => {
    const rows = decodeSourceList(source);
    const materials = rows.map((row, i) => ({ ...SAMPLE_MATERIALS[i], id: row.materialId }));
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
    vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
    let reject!: (error: Error) => void;
    const start = vi
      .spyOn(api, "reviewStart")
      .mockImplementationOnce(
        () =>
          new Promise((_, fail) => {
            reject = fail;
          }),
      )
      .mockResolvedValue({ id: "accepted", status: "running" } as TaskView);
    const close = vi.fn();
    const modal = (isOpen: boolean) => (
      <ReviewDocGeneratorModal
        isOpen={isOpen}
        scopeKind="course"
        scopeId="c1"
        materials={materials}
        onClose={close}
      />
    );
    const { rerender } = renderWithProviders(modal(true));
    const button = screen.getByTestId("review-doc-start-btn");
    await waitFor(() => expect(button).toBeEnabled());
    const price = screen.getByTestId("review-doc-cost-estimate");
    expect(price).toHaveTextContent("fixture");
    expect(price).not.toHaveTextContent("synthetic");
    expect(screen.getByTestId("review-known-subtotal")).toBeInTheDocument();
    expect(screen.getByTestId("review-unknown-analysis")).toBeInTheDocument();
    const detail = screen.getByTestId("review-detail-tier-deep");
    fireEvent.click(detail);
    expect(button).toBeDisabled();
    expect(price).not.toHaveTextContent("fixture");
    await waitFor(() => expect(button).toBeEnabled());
    button.focus();
    fireEvent.click(button, { detail: 0 });
    fireEvent.click(button);
    expect(start).toHaveBeenCalledOnce();
    expect(detail).toBeDisabled();
    expect(screen.getByTestId("review-mode-chapters")).toBeDisabled();
    expect(document.getElementById("review-doc-out-lang")).toBeDisabled();
    expect(screen.getByTestId("review-goal-preset-cram")).toBeDisabled();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(close).not.toHaveBeenCalled();
    await act(async () => reject(new Error("lost response")));
    await screen.findByTestId("review-replay");
    expect(screen.getByTestId("review-mode-chapters")).toBeDisabled();
    rerender(modal(false));
    rerender(modal(true));
    expect(screen.getByTestId("review-doc-start-btn")).toBeDisabled();
    expect(start).toHaveBeenCalledOnce();
    fireEvent.click(await screen.findByTestId("review-replay"));
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    expect(start.mock.calls[1][0]).toEqual(start.mock.calls[0][0]);
    expect(start).toHaveBeenCalledTimes(2);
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
