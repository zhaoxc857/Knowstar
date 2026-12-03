import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { screen, waitFor } from "@testing-library/react";
import { Route } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import { CourseDetailPage } from "@/features/courses/CourseDetailPage";
import { PlanDetailPage } from "@/features/plans/PlanDetailPage";
import { SingleFilePage } from "@/features/singlefile/SingleFilePage";
import { api, type Course, type Material, type StudyPlan } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";

const COURSE: Course = {
  id: "c1",
  title: "Algorithms",
  description: null,
  isImplicit: false,
  materialCount: 1,
  createdAt: 1000,
  updatedAt: 1000,
};

const MATERIALS: Material[] = [
  {
    id: "m1",
    courseId: "c1",
    kind: "pdf",
    title: "Graphs.pdf",
    filePath: "/docs/graphs.pdf",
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
    courseId: "c1",
    kind: "md",
    title: "Notes.md",
    filePath: "/docs/notes.md",
    sha256: "h2",
    pageCount: 2,
    parseStatus: "ready",
    lang: "en",
    visionUsed: false,
    visionSkippedReason: null,
    warnings: [],
    createdAt: 1000,
    updatedAt: 1000,
  },
];

const PLAN: StudyPlan = {
  id: "p1",
  title: "Finals Plan",
  goal: null,
  deadline: null,
  courseId: "c1",
  materialIds: ["m1"],
  createdAt: 1000,
  updatedAt: 1000,
};

describe("M3-A IPC wrappers & workspace tabs", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
  });

  it("invokes all 9 M3-A IPC commands with expected camelCase arguments", async () => {
    const calls: Array<{ cmd: string; args: unknown }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "preview_prereq_check") {
        return {
          courseId: "c1",
          overallStatus: "ready",
          targetKpCount: 0,
          masteredCount: 0,
          needsReviewCount: 0,
          untestedCount: 0,
          items: [],
        };
      }
      if (cmd === "questions_list" || cmd === "attempts_list") return [];
      if (cmd === "question_get") return { id: "q1" };
      if (cmd === "question_submit_attempt" || cmd === "attempt_appeal") return { id: "a1" };
      if (cmd === "practice_import_exam") return { importedCount: 0, questions: [] };
      if (cmd === "practice_generate") return { id: "t1" };
      return undefined;
    });

    await api.previewPrereqCheck({ courseId: "c1" });
    await api.questionsList({ courseId: "c1", difficulty: "basic" });
    await api.questionGet("q1");
    await api.questionDelete("q1");
    await api.questionSubmitAttempt("q1", '"A"');
    await api.attemptAppeal("a1", "equivalent");
    await api.attemptsList({ questionId: "q1" });
    await api.practiceImportExam({ courseId: "c1", materialId: "m1" });
    await api.practiceGenerate({ scopeKind: "course", scopeId: "c1", difficulty: "basic" }, () => {});

    expect(calls.map((c) => c.cmd)).toEqual([
      "preview_prereq_check",
      "questions_list",
      "question_get",
      "question_delete",
      "question_submit_attempt",
      "attempt_appeal",
      "attempts_list",
      "practice_import_exam",
      "practice_generate",
    ]);
    expect(calls[1].args).toEqual({
      courseId: "c1",
      materialId: null,
      planId: null,
      kpId: null,
      difficulty: "basic",
      kind: null,
      source: null,
    });
  });

  it("renders preview and practice tabs in CourseDetailPage, PlanDetailPage, and SingleFilePage", async () => {
    mockIPC((cmd) => {
      if (cmd === "course_list") return [COURSE];
      if (cmd === "material_list") return MATERIALS;
      if (cmd === "plan_list") return [PLAN];
      if (cmd === "preview_prereq_check") {
        return {
          courseId: "c1",
          overallStatus: "no_kp_data",
          targetKpCount: 0,
          masteredCount: 0,
          needsReviewCount: 0,
          untestedCount: 0,
          items: [],
        };
      }
      if (cmd === "artifacts_list") return [];
      if (cmd === "questions_list") return [];
      if (cmd === "knowledge_points_list") return [];
      return undefined;
    });

    renderWithProviders(<CourseDetailPage />, {
      route: "/courses/c1?tab=preview",
      path: "/courses/:courseId",
    });
    expect(await screen.findByTestId("preview-panel")).toBeInTheDocument();
    expect(screen.getByTestId("course-tab-practice")).toBeInTheDocument();

    renderWithProviders(<PlanDetailPage />, {
      route: "/plans/p1?tab=practice",
      path: "/plans/:planId",
    });
    expect(await screen.findByTestId("practice-panel")).toBeInTheDocument();

    renderWithProviders(<SingleFilePage />, {
      route: "/files?tab=preview",
      path: "/files",
      extraRoutes: [<Route key="r" path="/reader/:materialId" element={<div />} />],
    });
    await waitFor(() => expect(screen.getAllByTestId("preview-panel").length).toBeGreaterThan(0));
  });
});
