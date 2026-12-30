import { clearMocks } from "@tauri-apps/api/mocks";
import { open } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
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
import { ReviewDocGeneratorForm } from "@/components/ReviewDocGeneratorForm";
import { ReviewDocGeneratorModal } from "@/components/ReviewDocGeneratorModal";
import { decodeSourceList, decodeReviewQuote, decodeGuideCards } from "@/lib/reviewIpc";
import cards from "@/lib/review-fixtures/cards.json";
import source from "@/lib/review-fixtures/source.json";
import quote from "@/lib/review-fixtures/quote.json";
import artifact from "@/lib/review-fixtures/artifact.json";
import mixed from "@/lib/review-fixtures/mixed.json";
import personalFixture from "@/lib/review-fixtures/personal.json";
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
  metadataJson: JSON.stringify({
    guideCoverage: [{ id: "kp1", title: "TCP 慢启动", source: null, cited: false }],
  }),
};

function mockSources() {
  vi.spyOn(api, "reviewSourceList").mockImplementation(async ({ materialIds }) =>
    materialIds.map((materialId, i) => ({
      ...decodeSourceList(source)[i],
      materialId,
    })),
  );
  return vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
}
const rows = decodeSourceList(source);
const materials = rows.map(
  (row) =>
    ({
      id: row.materialId,
      courseId: "c1",
      title: row.title,
      parseStatus: "ready",
      pageCount: row.pageCount,
    }) as Material,
);
const testId = (id: string) => screen.getByTestId("review-" + id);
describe("ReviewStudioPage", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  function generalVersion(parts?: typeof artifact.parts, contentMd = "Published general version") {
    const summary = {
      ...SAMPLE_ARTIFACT_SUMMARY,
      id: "published",
      outLang: "en-US",
      detailTier: "deep",
    };
    vi.spyOn(api, "courseList").mockResolvedValue([{ id: "c_new", title: "Course" } as Course]);
    vi.spyOn(api, "materialList").mockResolvedValue([]);
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    vi.spyOn(api, "artifactsList").mockResolvedValue([summary]);
    vi.spyOn(api, "artifactGet").mockResolvedValue({
      ...SAMPLE_ARTIFACT_DETAIL,
      summary,
      contentMd,
      metadataJson: JSON.stringify({ reviewV1: { ...artifact, parts } }),
    });
    const estimate = mockSources();
    const start = vi.spyOn(api, "reviewStart");
    renderWithProviders(<ReviewStudioPage />);
    return { estimate, start, summary };
  }

  it("keeps the sprint and export available without mounting a distant full course until the learner reaches it", async () => {
    const read = vi.spyOn(api, "reviewGuideState").mockResolvedValue([]);
    let listener: IntersectionObserverCallback | undefined;
    const disconnect = vi.fn();
    class Observer {
      constructor(callback: IntersectionObserverCallback) { listener = callback; }
      observe = vi.fn();
      disconnect = disconnect;
      unobserve = vi.fn();
    }
    vi.stubGlobal("IntersectionObserver", Observer);
    try {
      generalVersion(artifact.parts, "底稿".repeat(41000) +
        '\n\n:::question\n{"cardKey":"key-3","type":"mcq","stem":"$Q_0^n$","options":["A","B"]}\n:::');
      const preview = await screen.findByTestId("review-studio-artifact-preview");
      expect(screen.getByTestId("review-studio-export-btn")).toBeEnabled();
      expect(within(preview).queryByTestId("doc-renderer")).toBeNull();
      expect(read).not.toHaveBeenCalled();
      act(() => listener!([{ isIntersecting: true } as IntersectionObserverEntry], {} as IntersectionObserver));
      await waitFor(() => expect(read).toHaveBeenCalledOnce());
      expect(preview.querySelector("msubsup")).not.toBeNull();
      expect(disconnect).toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("restores the guide submission in place and links practice only for its course", async () => {
    const read = vi
      .spyOn(api, "reviewGuideState")
      .mockResolvedValue(decodeGuideCards([cards.submitted]));
    const { start } = generalVersion(
      artifact.parts,
      ':::question\n{"cardKey":"key-3","type":"short_answer","difficulty":"basic","stem":"Why?","options":[]}\n:::',
    );
    expect(await screen.findByTestId("guide-original-1")).toHaveTextContent("C");
    expect(read.mock.calls).toEqual([[{ artifactId: "published" }]]);
    expect(screen.getByTestId("guide-retest")).toHaveAttribute(
      "href",
      "/courses/c_new?tab=practice",
    );
    expect(screen.getByTestId("guide-self-1")).toBeDisabled();
    expect(start).not.toHaveBeenCalled();
  });

  it("keeps a completed general artifact and retries only the personal addition at its original settings", async () => {
    const { estimate, start, summary } = generalVersion(mixed.parts);
    await screen.findByText("Published general version");
    const append = testId("append-personal");
    fireEvent.click(append);
    const modal = within(screen.getByRole("dialog"));
    const check = await modal.findByTestId("review-personal-notes-beta-beta-c");
    const submit = modal.getByTestId("review-doc-start-btn");
    expect(submit).toBeDisabled();
    expect(estimate).not.toHaveBeenCalled();
    expect(modal.getByTestId("review-append-ranges")).toHaveTextContent(/数电甲.*8.*10/);
    expect(modal.getByTestId("review-append-ranges")).toHaveTextContent(i18n.t("review.v1.exam"));
    for (const field of [
      "force",
      "prepare-retests",
      "scope-custom-btn",
      "style-cram",
      "doc-goal-input",
    ])
      expect(modal.queryByTestId("review-" + field)).toBeNull();
    const expected = {
      ...personalFixture.draft,
      scopeId: summary.courseId,
      parts: mixed.parts,
      detail: "deep",
      outLang: "en-US",
      prepareRetests: false,
      personal: {
        baseArtifactId: summary.id,
        selections: [personalFixture.draft.personal.selections[1]],
      },
    };
    const { lines, targets } = personalFixture.quote;
    estimate.mockResolvedValue(
      decodeReviewQuote({
        ...quote,
        lines: lines.filter((l) => l.kind === "personal_notes"),
        targets: targets.filter((l) => l.kind === "personal_notes"),
      }),
    );
    fireEvent.click(check);
    await waitFor(() => expect(submit).toBeEnabled());
    expect(estimate.mock.calls).toEqual([[expected]]);
    expect(modal.queryByTestId("review-analysis-reused")).toBeNull();
    start.mockRejectedValueOnce({ code: "review_history_denied", message: "" });
    fireEvent.click(submit);
    await modal.findByTestId("review-doc-start-error");
    expect(screen.getByText("Published general version")).toBeVisible();
    await waitFor(() => expect(submit).toBeEnabled());
    expect(estimate.mock.calls.at(-1)).toEqual([expected]);
    start.mockResolvedValueOnce({ id: "retry-personal" } as TaskView);
    fireEvent.click(submit);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(start).toHaveBeenCalledTimes(2);
    expect(screen.getByText("Published general version")).toBeVisible();
  });

  it("blocks an empty personal-only addition but permits a zero-price model with eligible records", async () => {
    const { estimate, start } = generalVersion(mixed.parts);
    const line = personalFixture.quote.lines.find((l) => l.kind === "personal_notes")!;
    const warning = "Notes: no records with verified sources in this selection.";
    estimate.mockResolvedValueOnce(
      decodeReviewQuote({
        ...quote,
        targets: [],
        warnings: [warning],
        lines: [{ ...line, promptTokens: 0, completionTokens: 0, costCny: 0 }],
      }),
    );
    await screen.findByText("Published general version");
    fireEvent.click(testId("append-personal"));
    const modal = within(screen.getByRole("dialog"));
    const check = await modal.findByTestId("review-personal-notes-beta-beta-c");
    fireEvent.click(check);
    await modal.findByText(warning);
    const submit = modal.getByTestId("review-doc-start-btn");
    expect(submit).toBeDisabled();
    expect(start).not.toHaveBeenCalled();
    estimate.mockResolvedValueOnce(
      decodeReviewQuote({
        ...quote,
        targets: personalFixture.quote.targets.filter((t) => t.kind === "personal_notes"),
        lines: [{ ...line, costCny: 0 }],
      }),
    );
    fireEvent.click(check);
    fireEvent.click(check);
    await waitFor(() => expect(submit).toBeEnabled());
  });

  it("keeps legacy content readable and explains why unverifiable ranges cannot be appended", async () => {
    const { estimate } = generalVersion();
    await screen.findByText("Published general version");
    expect(testId("append-personal")).toBeDisabled();
    expect(screen.getByText(i18n.t("review.v1.appendUnavailable"))).toBeVisible();
    expect(estimate).not.toHaveBeenCalled();
  });

  it("respects a backend refusal of forged metadata without starting or replacing the current artifact", async () => {
    const parts = mixed.parts.map((p, index) =>
      index ? p : { ...p, range: { ...p.range, startPage: 7 } },
    );
    const { estimate, start } = generalVersion(parts);
    estimate.mockImplementation(async (draft) => {
      if (draft.parts[0].range.startPage !== mixed.parts[0].range.startPage)
        throw { code: "review_history_denied", message: "" };
      return decodeReviewQuote(quote);
    });
    await screen.findByText("Published general version");
    fireEvent.click(testId("append-personal"));
    const modal = within(screen.getByRole("dialog"));
    fireEvent.click(await modal.findByTestId("review-personal-notes-beta-beta-c"));
    await modal.findByText(i18n.t("review.v1.retry"));
    expect(modal.getByTestId("review-doc-start-btn")).toBeDisabled();
    expect(start).not.toHaveBeenCalled();
    expect(screen.getByText("Published general version")).toBeVisible();
  });

  it("retains the last readable version after a failed switch, without loading a sibling implicitly", async () => {
    const personal = { ...SAMPLE_ARTIFACT_SUMMARY, id: "personal-id" };
    const general = { ...SAMPLE_ARTIFACT_SUMMARY, id: "base-id" };
    vi.spyOn(api, "courseList").mockResolvedValue([{ id: "c_new", title: "Course" } as Course]);
    vi.spyOn(api, "materialList").mockResolvedValue([]);
    vi.spyOn(api, "artifactsList").mockResolvedValue([personal, general]);
    let fail = true;
    const get = vi.spyOn(api, "artifactGet").mockImplementation(async (id) => {
      if (id === general.id && fail) throw new Error("cannot read");
      const individual = id === personal.id;
      return {
        ...SAMPLE_ARTIFACT_DETAIL,
        summary: individual ? personal : general,
        contentMd: individual ? "Personal notes" : "General notes",
        metadataJson: JSON.stringify({
          reviewV1: individual
            ? { ...artifact, kind: "personal", baseArtifactId: general.id }
            : artifact,
        }),
      };
    });
    renderWithProviders(<ReviewStudioPage />);
    await screen.findByText("Personal notes");
    expect(get.mock.calls).toEqual([[personal.id]]);
    expect(testId("studio-artifact-" + general.id)).toHaveTextContent(general.id);
    expect(testId("studio-artifact-" + personal.id)).toHaveTextContent(personal.id);
    expect(testId("version")).toHaveTextContent(i18n.t("review.v1.personalVersion"));
    expect(testId("version-base")).toHaveTextContent(general.id);
    fireEvent.click(testId("version-base"));
    await screen.findByTestId("review-version-error");
    expect(testId("studio-artifact-" + personal.id)).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByText("Personal notes")).toBeVisible();
    fail = false;
    fireEvent.click(testId("studio-artifact-" + general.id));
    await screen.findByText("General notes");
    expect(testId("version")).toHaveTextContent(i18n.t("review.v1.generalVersion"));
    expect(screen.queryByText("Personal notes")).toBeNull();
    expect(get.mock.calls).toEqual([[personal.id], [general.id], [general.id]]);
  });

  it("remembers exact page gaps, excludes new files, and flags only changed sources", async () => {
    let current = rows;
    vi.spyOn(api, "reviewSourceList").mockImplementation(async () => current);
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
    const modal = (isOpen: boolean, items = materials) => (
      <ReviewDocGeneratorModal
        isOpen={isOpen}
        onClose={() => {}}
        scopeKind="course"
        scopeId="c1"
        materials={items}
      />
    );
    const { rerender } = renderWithProviders(modal(true));
    await waitFor(() => expect(testId("doc-start-btn")).toBeEnabled());
    fireEvent.click(testId("scope-custom-btn"));
    expect(testId("hidden-beta")).toHaveTextContent("2");
    fireEvent.change(testId("from-alpha"), { target: { value: "21" } });
    fireEvent.change(testId("to-alpha"), { target: { value: "34" } });
    fireEvent.click(testId("remove-alpha"));
    fireEvent.click(testId("file-beta"));
    fireEvent.click(testId("chapter-beta-beta-c"));
    const expected = [
      { materialId: "alpha", startPage: 1, endPage: 20 },
      { materialId: "alpha", startPage: 35, endPage: 50 },
      { materialId: "beta", startPage: 14, endPage: 14 },
    ];
    const ranges = () => estimate.mock.calls.at(-1)?.[0].parts.map((p) => p.range);
    await waitFor(() => expect(ranges()).toMatchObject(expected));
    rerender(modal(false));
    current = [...rows, { ...rows[1], materialId: "extra" }];
    const more = [...materials, { ...materials[1], id: "extra" }];
    estimate.mockClear();
    rerender(modal(true, more));
    await waitFor(() => expect(ranges()).toMatchObject(expected));
    rerender(modal(false));
    current = [{ ...current[0], revision: "a2" }, ...current.slice(1)];
    estimate.mockClear();
    rerender(modal(true, more));
    await screen.findByTestId("review-changed-alpha");
    expect(screen.queryByTestId("review-changed-beta")).toBeNull();
    expect(testId("doc-start-btn")).toBeDisabled();
    expect(estimate).not.toHaveBeenCalled();
    fireEvent.click(testId("file-alpha"));
    await waitFor(() =>
      expect(ranges()).toMatchObject([{ materialId: "alpha", revision: "a2" }, expected[2]]),
    );
  });
  it("requires explicit consent to skip unready and unindexed materials, preserves empty selection", async () => {
    vi.spyOn(api, "reviewSourceList").mockResolvedValue([
      rows[0],
      { ...rows[1], pageCount: 0, revision: "", pages: [], chapters: [] },
    ]);
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
    const props = {
      scopeKind: "course" as const,
      scopeId: "c1",
      materials: [
        ...materials,
        { ...materials[1], id: "other", courseId: "c2" },
        { ...materials[0], id: "pending", parseStatus: "pending" as const },
      ] as Material[],
    };
    const { rerender } = renderWithProviders(<ReviewDocGeneratorForm {...props} />);
    await screen.findByTestId("review-use-ready");
    expect(api.reviewSourceList).toHaveBeenCalledWith({ materialIds: ["alpha", "beta"] });
    expect(testId("rebuild-beta")).toHaveAttribute("href", "/reader/beta");
    expect(estimate).not.toHaveBeenCalled();
    fireEvent.click(testId("use-ready"));
    await waitFor(() => expect(testId("doc-start-btn")).toBeEnabled());
    expect(estimate.mock.calls[0][0].parts).toHaveLength(1);
    fireEvent.click(testId("file-alpha"));
    expect(testId("doc-start-btn")).toBeDisabled();
    rerender(<ReviewDocGeneratorForm {...props} active={false} />);
    rerender(<ReviewDocGeneratorForm {...props} />);
    await screen.findByTestId("review-use-ready");
    expect(testId("use-ready")).not.toBeChecked();
    expect(testId("file-alpha")).not.toBeChecked();
  });
  it("confirms plan selections one course at a time, never adding unlinked materials", async () => {
    vi.spyOn(api, "reviewSourceList").mockImplementation(async ({ materialIds }) =>
      rows.filter((row) => materialIds.includes(row.materialId)),
    );
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    vi.spyOn(api, "courseList").mockResolvedValue([]);
    const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
    renderWithProviders(
      <ReviewDocGeneratorForm
        scopeKind="plan"
        scopeId="plan1"
        materials={[materials[0], { ...materials[1], courseId: "c2" }]}
      />,
    );
    await waitFor(() => expect(testId("doc-start-btn")).toBeEnabled());
    expect(estimate.mock.calls.at(-1)?.[0]).toMatchObject({
      scopeKind: "plan",
      scopeId: "plan1",
      parts: [{ range: { materialId: "alpha" } }],
    });
    fireEvent.change(testId("plan-course"), { target: { value: "c2" } });
    expect(testId("doc-start-btn")).toBeDisabled();
    await waitFor(() =>
      expect(estimate.mock.calls.at(-1)?.[0].parts).toMatchObject([
        { range: { materialId: "beta" } },
      ]),
    );
    expect(api.reviewSourceList).toHaveBeenLastCalledWith({ materialIds: ["beta"] });
  });

  it("does not quote only hidden pages or invalid temporary page bounds", async () => {
    vi.spyOn(api, "reviewSourceList").mockResolvedValue([rows[1]]);
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    const estimate = vi.spyOn(api, "reviewEstimate").mockResolvedValue(decodeReviewQuote(quote));
    renderWithProviders(
      <ReviewDocGeneratorForm scopeKind="material" scopeId="beta" materials={materials} />,
    );
    await waitFor(() => expect(testId("doc-start-btn")).toBeEnabled());
    fireEvent.click(testId("scope-custom-btn"));
    fireEvent.change(testId("from-beta"), { target: { value: "17" } });
    expect(testId("doc-start-btn")).toBeDisabled();
    fireEvent.change(testId("from-beta"), { target: { value: "2" } });
    fireEvent.change(testId("to-beta"), { target: { value: "2" } });
    fireEvent.click(testId("file-beta"));
    estimate.mockClear();
    fireEvent.click(testId("add-beta"));
    expect(testId("doc-start-btn")).toBeDisabled();
    expect(estimate).not.toHaveBeenCalled();
  });

  it("auto-creates a review workspace on folder import, selects skills explicitly, starts generation, and previews artifacts", async () => {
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
    const estimate = mockSources();
    const startSkillSpy = vi.spyOn(api, "reviewStart").mockResolvedValue({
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

    // Step 2 keeps the same inline editor
    expect(await screen.findByTestId("review-doc-scope-summary")).toHaveTextContent("64");
    expect(await screen.findByTestId("review-primary-skill-ks.review.study-guide")).toHaveAttribute(
      "aria-pressed",
      "true",
    );

    fireEvent.click(await screen.findByTestId("review-addon-rec-ks.community.mermaid-diagrams"));
    await waitFor(() => expect(screen.getByTestId("review-doc-start-btn")).toBeEnabled());
    expect(estimate.mock.calls.at(-1)?.[0]).toMatchObject({
      scopeKind: "course",
      scopeId: "c_new",
      addonSkillIds: ["ks.community.mermaid-diagrams"],
      parts: [{ range: { materialId: "mat_1" } }, { range: { materialId: "mat_2" } }],
    });
    expect(api.skillRecommendForReview).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("review-doc-start-btn"));
    await waitFor(() => expect(startSkillSpy).toHaveBeenCalledTimes(1));
    expect(startSkillSpy.mock.calls[0][0]).toEqual({
      quoteId: "q1",
      digest: "quote-1",
      requestId: expect.any(String),
    });
    expect(createCourseSpy).toHaveBeenCalledOnce();

    // Step 3 displays generated review artifact preview & export button
    const preview = await screen.findByTestId("review-studio-artifact-preview");
    expect(preview).toHaveTextContent("TCP 三次握手与拥塞控制要点总结");
    fireEvent.click(screen.getByRole("button", { name: /知识点引用/ }));
    expect(preview).toHaveTextContent("TCP 慢启动");
    expect(preview).toHaveTextContent("暂无关联原文");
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
    mockSources();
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

    // The compact quote shares the action row without exposing model or usage details.
    vi.spyOn(api, "skillEstimateCost").mockResolvedValue({
      chapterQuoteId: "studio-guide",
      promptTokens: 3200,
      completionTokens: 1600,
      estimatedCostCny: 0.0124,
      currency: "CNY",
      stepCount: 7,
      roleUsed: "main",
      modelUsed: "deepseek-chat",
      isDeepseekPricing: true,
    });
    fireEvent.click(screen.getByTestId("review-mode-chapters"));
    const costBox = await screen.findByTestId("review-doc-cost-estimate");
    expect(costBox.parentElement).toContainElement(screen.getByTestId("review-doc-start-btn"));
    await waitFor(() => expect(costBox).toHaveTextContent(/^预估费用 ¥0\.01$/));
    expect(costBox).not.toHaveTextContent(/deepseek|tokens|步骤/i);
    fireEvent.click(screen.getByTestId("review-mode-pages"));
    expect(screen.getByTestId("review-model-select")).toBeVisible();

    // DragEnter auto-expands
    fireEvent.dragEnter(capsule);
    expect(capsule).toHaveAttribute("data-collapsed", "false");
    expect(toggle).toHaveAttribute("aria-expanded", "true");

    const create = vi.spyOn(api, "courseCreate");
    vi.mocked(open).mockResolvedValueOnce("C:\\os");
    vi.spyOn(api, "materialScanPaths").mockResolvedValue(["C:\\os\\OS3.pdf"]);
    const add = vi
      .spyOn(api, "materialImport")
      .mockResolvedValue({ ...existingMaterials[0], id: "os3" });
    fireEvent.click(screen.getByTestId("import-browse-folder-btn"));
    await waitFor(() =>
      expect(add).toHaveBeenCalledWith(
        expect.objectContaining({ courseId: "c_os", enableVision: false }),
        expect.any(Function),
      ),
    );
    expect(create).not.toHaveBeenCalled();
  });
});
