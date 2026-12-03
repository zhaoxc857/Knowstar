import { fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ArtifactDetailPage } from "@/features/artifacts/ArtifactDetailPage";
import { CourseDetailPage } from "@/features/courses/CourseDetailPage";
import { MistakesPanel } from "@/features/mistakes/MistakesPanel";
import { PlanDetailPage } from "@/features/plans/PlanDetailPage";
import { MaterialReaderPage } from "@/features/reader/MaterialReaderPage";
import {
  api,
  type ArtifactDetail,
  type Course,
  type Material,
  type MistakeView,
  type StudyPlan,
} from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { renderWithProviders } from "@/test/testUtils";

const SAMPLE_COURSE: Course = {
  id: "c1",
  title: "Linear Algebra",
  description: "Vectors and matrices",
  isImplicit: false,
  materialCount: 1,
  createdAt: 1000,
  updatedAt: 1000,
};

const SAMPLE_MATERIAL: Material = {
  id: "m1",
  courseId: "c1",
  kind: "md",
  title: "Eigen Notes.md",
  filePath: "/tmp/eigen.md",
  sha256: "abc",
  pageCount: 3,
  parseStatus: "ready",
  lang: "en-US",
  visionUsed: false,
  visionSkippedReason: null,
  warnings: [],
  createdAt: 1000,
  updatedAt: 1000,
};

const SAMPLE_PLAN: StudyPlan = {
  id: "p1",
  title: "Midterm Prep",
  goal: "Review eigen decomposition",
  deadline: null,
  courseId: "c1",
  materialIds: ["m1"],
  createdAt: 1000,
  updatedAt: 1000,
};

describe("Tutor context integrations", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    useTutorDrawerStore.setState({
      isOpen: false,
      selectedSessionId: null,
      draftPrompt: "",
      context: {
        scopeType: "global",
        scopeId: null,
        materialId: null,
        kpId: null,
        mistakeId: null,
        artifactId: null,
        page: null,
        sectionTitle: null,
        selectionText: null,
        label: null,
      },
    });
  });

  it("opens TutorDrawer with course context from CourseDetailPage", async () => {
    vi.spyOn(api, "courseList").mockResolvedValue([SAMPLE_COURSE]);
    vi.spyOn(api, "materialList").mockResolvedValue([SAMPLE_MATERIAL]);

    renderWithProviders(<CourseDetailPage />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    const btn = await screen.findByTestId("course-ask-tutor-btn");
    fireEvent.click(btn);

    const state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("course");
    expect(state.context.scopeId).toBe("c1");
    expect(state.context.label).toBe("Linear Algebra");
  });

  it("opens TutorDrawer with plan context from PlanDetailPage", async () => {
    vi.spyOn(api, "planList").mockResolvedValue([SAMPLE_PLAN]);
    vi.spyOn(api, "materialList").mockResolvedValue([SAMPLE_MATERIAL]);
    vi.spyOn(api, "courseList").mockResolvedValue([SAMPLE_COURSE]);

    renderWithProviders(<PlanDetailPage />, {
      route: "/plans/p1",
      path: "/plans/:planId",
    });

    const btn = await screen.findByTestId("plan-ask-tutor-btn");
    fireEvent.click(btn);

    const state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("plan");
    expect(state.context.scopeId).toBe("p1");
    expect(state.context.label).toBe("Midterm Prep");
  });

  it("opens TutorDrawer with material, page, and section context from MaterialReaderPage", async () => {
    vi.spyOn(api, "courseList").mockResolvedValue([SAMPLE_COURSE]);
    vi.spyOn(api, "materialGet").mockResolvedValue({
      material: SAMPLE_MATERIAL,
      sections: [
        {
          id: "sec1",
          materialId: "m1",
          parentId: null,
          ord: 0,
          level: 1,
          title: "Characteristic Polynomial",
          pageStart: 1,
          pageEnd: 3,
        },
      ],
      slideImages: [],
      textContent: "# Eigenvalues\nAv = lambda v",
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m1?page=2",
      path: "/reader/:materialId",
    });

    const btn = await screen.findByTestId("reader-ask-tutor-btn");
    fireEvent.click(btn);

    const state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("material");
    expect(state.context.scopeId).toBe("m1");
    expect(state.context.materialId).toBe("m1");
    expect(state.context.page).toBe(2);
    expect(state.context.sectionTitle).toBe("Characteristic Polynomial");
  });

  it("opens TutorDrawer with artifact context from ArtifactDetailPage", async () => {
    const detail: ArtifactDetail = {
      summary: {
        id: "art1",
        courseId: "c1",
        materialId: "m1",
        planId: null,
        taskId: "t1",
        skillId: "ks.learn.lecture-notes",
        stage: "learn",
        outputType: "notes",
        title: "Eigen Lecture Notes",
        outLang: "en-US",
        detailTier: "standard",
        createdAt: 1000,
        updatedAt: 1000,
      },
      contentMd: "# Notes",
      sectionIds: [],
      citations: {},
      metadataJson: "{}",
    };
    vi.spyOn(api, "artifactGet").mockResolvedValue(detail);

    renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art1",
      path: "/artifacts/:artifactId",
    });

    const btn = await screen.findByTestId("artifact-ask-tutor-btn");
    fireEvent.click(btn);

    const state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("course");
    expect(state.context.scopeId).toBe("c1");
    expect(state.context.materialId).toBe("m1");
    expect(state.context.artifactId).toBe("art1");
  });

  it("opens TutorDrawer with mistake and KP context from MistakesPanel", async () => {
    const mistake: MistakeView = {
      id: "ms1",
      courseId: "c1",
      questionId: "q1",
      attemptId: "att1",
      kpId: "kp1",
      kpTitle: "Eigenvalues",
      status: "open",
      errorType: "concept_unclear",
      errorReason: "Missed determinant step",
      diagnosis: null,
      sourceImagePath: null,
      stem: "Find eigenvalues of I_2",
      notes: null,
      variantQuestionIds: [],
      variantCount: 0,
      createdAt: 1000,
      updatedAt: 1000,
    };
    vi.spyOn(api, "mistakesList").mockResolvedValue([mistake]);
    vi.spyOn(api, "knowledgePointsList").mockResolvedValue([]);
    vi.spyOn(api, "settingsGet").mockResolvedValue({
      uiLang: "en-US",
      outputLang: null,
      theme: "light",
      roles: {},
    });

    renderWithProviders(
      <MistakesPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={[SAMPLE_MATERIAL]}
      />,
      { route: "/courses/c1", path: "/courses/:courseId" },
    );

    const btn = await screen.findByTestId("mistake-ask-tutor-ms1");
    fireEvent.click(btn);

    const state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("course");
    expect(state.context.scopeId).toBe("c1");
    expect(state.context.kpId).toBe("kp1");
    expect(state.context.mistakeId).toBe("ms1");
  });
});
