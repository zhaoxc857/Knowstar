import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type {
  ArtifactDetail,
  ArtifactSummary,
  Material,
  PrereqCheckReport,
  QuestionView,
  RunSkillRequest,
  TaskView,
} from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { PreviewPanel } from "./PreviewPanel";

const READY_MATERIAL: Material = {
  id: "mat-1",
  courseId: "c1",
  kind: "pdf",
  title: "Calculus.pdf",
  filePath: "/docs/calc.pdf",
  sha256: "abc",
  pageCount: 25,
  parseStatus: "ready",
  lang: "en",
  visionUsed: false,
  visionSkippedReason: null,
  warnings: [],
  createdAt: 1000,
  updatedAt: 1000,
};

const PREREQ_REPORT: PrereqCheckReport = {
  courseId: "c1",
  overallStatus: "needs_review",
  targetKpCount: 2,
  masteredCount: 1,
  needsReviewCount: 1,
  untestedCount: 0,
  items: [
    {
      kpId: "kp-alg",
      kpTitle: "Algebraic Factoring",
      requiredByKpIds: ["kp-lim"],
      requiredByTitles: ["Limits and Continuity"],
      status: "needs_review",
      pastAttempts: 2,
      pastAccuracy: 0.5,
      chunkIds: ["ck-1"],
    },
    {
      kpId: "kp-trig",
      kpTitle: "Trig Identities",
      requiredByKpIds: ["kp-lim"],
      requiredByTitles: ["Limits and Continuity"],
      status: "mastered",
      pastAttempts: 4,
      pastAccuracy: 1.0,
      chunkIds: [],
    },
  ],
};

const PREVIEW_SUMMARY: ArtifactSummary = {
  id: "art-prev-1",
  courseId: "c1",
  materialId: null,
  planId: null,
  taskId: "t-prev",
  skillId: "ks.preview.guide",
  stage: "preview",
  outputType: "document",
  title: "Calculus Preview Guide",
  outLang: "zh-CN",
  detailTier: null,
  createdAt: 1000,
  updatedAt: 1000,
};

const PREVIEW_DETAIL: ArtifactDetail = {
  summary: PREVIEW_SUMMARY,
  contentMd: "# 预习导读\n\n极限核心概念说明 [[cite:ck-1|p.3]]。",
  sectionIds: ["sec-1"],
  citations: {
    "ck-1": {
      chunkId: "ck-1",
      materialId: "mat-1",
      materialTitle: "Calculus.pdf",
      sectionId: "sec-1",
      sectionTitle: "Chapter 1",
      pageStart: 3,
      pageEnd: 3,
      bboxJson: null,
      snippet: "lim sin(x)/x = 1",
    },
  },
  metadataJson: "{}",
};

const DIAGNOSTIC_Q: QuestionView = {
  id: "q-diag-1",
  courseId: "c1",
  materialId: "mat-1",
  sectionId: "sec-1",
  kpId: "kp-alg",
  kpIds: ["kp-alg"],
  source: "diagnostic",
  kind: "single_choice",
  difficulty: "basic",
  stem: "Factor x^2 - 1",
  options: ["(x-1)(x+1)", "(x-1)^2"],
  answerKey: "(x-1)(x+1)",
  rubric: null,
  explanation: null,
  tags: ["diagnostic"],
  sourceTaskId: null,
  createdAt: 1000,
  updatedAt: 1000,
};

function makeTask(id: string, skillId: string): TaskView {
  return {
    id,
    kind: "skill",
    skillId,
    scopeKind: "course",
    scopeId: "c1",
    title: skillId,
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
}

describe("PreviewPanel", () => {
  afterEach(() => {
    clearMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    vi.restoreAllMocks();
  });

  it("renders prerequisite readiness, triggers guide/remediation/diagnostic skills, and opens Practice", async () => {
    const startedReqs: RunSkillRequest[] = [];
    const onOpenPractice = vi.fn();

    mockIPC((cmd, args) => {
      if (cmd === "preview_prereq_check") return PREREQ_REPORT;
      if (cmd === "artifacts_list") return [PREVIEW_SUMMARY];
      if (cmd === "artifact_get") return PREVIEW_DETAIL;
      if (cmd === "questions_list") return [DIAGNOSTIC_Q];
      if (cmd === "task_start_skill") {
        const { req } = args as { req: RunSkillRequest };
        startedReqs.push(req);
        return makeTask(`t-${startedReqs.length}`, req.skillId);
      }
      return undefined;
    });

    renderWithProviders(
      <PreviewPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[READY_MATERIAL]}
        onOpenPractice={onOpenPractice}
      />,
      { route: "/courses/c1?tab=preview", path: "/courses/:courseId" },
    );

    expect(await screen.findByText("Algebraic Factoring")).toBeInTheDocument();
    expect(screen.getByText(/50%（2 次作答）/)).toBeInTheDocument();
    expect(screen.getByTestId("prereq-overall-status")).toHaveTextContent("建议巩固");

    expect(await screen.findByTestId("preview-guide-viewer")).toBeInTheDocument();
    expect(screen.getByText(/极限核心概念说明/)).toBeInTheDocument();

    fireEvent.click(screen.getByTestId("preview-generate-guide-btn"));
    await waitFor(() =>
      expect(startedReqs.some((r) => r.skillId === "ks.preview.guide")).toBe(true),
    );

    fireEvent.click(screen.getByTestId("prereq-remediate-kp-alg"));
    await waitFor(() =>
      expect(
        startedReqs.some(
          (r) =>
            r.skillId === "ks.preview.prereq-check" &&
            r.customPrompt?.includes("Algebraic Factoring"),
        ),
      ).toBe(true),
    );

    fireEvent.click(screen.getByTestId("preview-generate-diagnostic-btn"));
    await waitFor(() =>
      expect(startedReqs.some((r) => r.skillId === "ks.preview.diagnostic-quiz")).toBe(true),
    );

    const startQuizBtn = await screen.findByTestId("preview-start-diagnostic-btn");
    fireEvent.click(startQuizBtn);
    expect(onOpenPractice).toHaveBeenCalledWith("diagnostic");
  });

  it("surfaces localized error when starting a preview skill fails", async () => {
    mockIPC((cmd) => {
      if (cmd === "preview_prereq_check") {
        return { ...PREREQ_REPORT, overallStatus: "no_kp_data", items: [] };
      }
      if (cmd === "artifacts_list") return [];
      if (cmd === "questions_list") return [];
      if (cmd === "task_start_skill") {
        throw { code: "role_not_configured", message: "main" };
      }
      return undefined;
    });

    renderWithProviders(
      <PreviewPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[READY_MATERIAL]}
      />,
      { route: "/courses/c1?tab=preview", path: "/courses/:courseId" },
    );

    fireEvent.click(await screen.findByTestId("preview-generate-guide-btn"));
    const alert = await screen.findByTestId("preview-action-error");
    expect(alert).toHaveTextContent("该角色尚未配置模型");
  });
});
