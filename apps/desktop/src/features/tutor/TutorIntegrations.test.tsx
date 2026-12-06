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

  it("opens TutorDrawer with paper scope from MaterialReaderPage header button when viewing a research paper", async () => {
    const paperMat: Material = {
      ...SAMPLE_MATERIAL,
      id: "m_paper_1",
      courseId: "__research_library__",
      title: "Attention.pdf",
    };
    vi.spyOn(api, "materialGet").mockResolvedValue({
      material: paperMat,
      sections: [
        {
          id: "s1",
          materialId: "m_paper_1",
          parentId: null,
          ord: 0,
          level: 1,
          title: "Introduction",
          pageStart: 1,
          pageEnd: 3,
        },
      ],
      textContent: "# Introduction\nScaled dot-product attention.",
      slideImages: [],
    });
    vi.spyOn(api, "courseList").mockResolvedValue([]);
    vi.spyOn(api, "researchPaperGetByMaterial").mockResolvedValue({
      id: "paper_42",
      materialId: "m_paper_1",
      materialParseStatus: "ready",
      title: "Attention Is All You Need",
      authors: ["Ashish Vaswani"],
      year: 2017,
      venue: "NeurIPS",
      abstractText: "Transformers",
      doi: "10.48550/arXiv.1706.03762",
      arxivId: "1706.03762",
      s2Id: null,
      openalexId: null,
      url: null,
      pdfUrl: null,
      isOpenAccess: true,
      citationCount: 1000,
      referenceCount: 40,
      bibtexRaw: null,
      tags: [],
      readStatus: "reading",
      rating: 0,
      tldrJson: null,
      reproChecklistJson: null,
      sourceProvider: "arxiv",
      projectIds: [],
      noteCount: 0,
      createdAt: 1000,
      updatedAt: 1000,
    });
    vi.spyOn(api, "researchNoteList").mockResolvedValue([]);

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_paper_1?page=1",
      path: "/reader/:materialId",
    });

    await screen.findByTestId("reader-tab-notes");
    fireEvent.click(screen.getByTestId("reader-ask-tutor-btn"));

    const state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("paper");
    expect(state.context.scopeId).toBe("paper_42");
    expect(state.context.materialId).toBe("m_paper_1");
    expect(state.context.label).toBe("Attention Is All You Need");
  });

  it("opens TutorDrawer with paper or research_project scope from ArtifactDetailPage for research artifacts", async () => {
    const paperArtifact: ArtifactDetail = {
      summary: {
        id: "art_paper",
        courseId: "__research_library__",
        materialId: "m_paper_1",
        planId: null,
        taskId: "t_r1",
        skillId: "ks.research.quick-card",
        stage: "research",
        outputType: "document",
        title: "Quick Card: Attention",
        outLang: "en-US",
        detailTier: "standard",
        createdAt: 1000,
        updatedAt: 1000,
      },
      contentMd: "# Quick Card",
      sectionIds: [],
      citations: {},
      metadataJson: JSON.stringify({ paperId: "paper_42", researchProjectId: "proj_9" }),
    };
    vi.spyOn(api, "artifactGet").mockResolvedValue(paperArtifact);

    const first = renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art_paper",
      path: "/artifacts/:artifactId",
    });

    fireEvent.click(await screen.findByTestId("artifact-ask-tutor-btn"));
    let state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("paper");
    expect(state.context.scopeId).toBe("paper_42");
    expect(state.context.artifactId).toBe("art_paper");
    first.unmount();

    const projArtifact: ArtifactDetail = {
      ...paperArtifact,
      summary: {
        ...paperArtifact.summary,
        id: "art_proj",
        courseId: null,
        materialId: null,
        skillId: "ks.research.compare-matrix",
        title: "Compare Matrix",
      },
      metadataJson: JSON.stringify({ researchProjectId: "proj_9", paperIds: ["p1", "p2"] }),
    };
    vi.spyOn(api, "artifactGet").mockResolvedValue(projArtifact);

    renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art_proj",
      path: "/artifacts/:artifactId",
    });

    fireEvent.click(await screen.findByTestId("artifact-ask-tutor-btn"));
    state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("research_project");
    expect(state.context.scopeId).toBe("proj_9");
    expect(state.context.artifactId).toBe("art_proj");
  });

  it("opens TutorDrawer with paper scope when selecting text inside a research artifact DocRenderer", async () => {
    const paperArtifact: ArtifactDetail = {
      summary: {
        id: "art_paper_sel",
        courseId: "__research_library__",
        materialId: "m_paper_1",
        planId: null,
        taskId: "t_r1",
        skillId: "ks.research.three-pass",
        stage: "research",
        outputType: "document",
        title: "Three Pass Notes",
        outLang: "en-US",
        detailTier: "standard",
        createdAt: 1000,
        updatedAt: 1000,
      },
      contentMd: "Multi-head attention jointly attends to information from different subspaces.",
      sectionIds: [],
      citations: {},
      metadataJson: JSON.stringify({ paperId: "paper_99", researchProjectId: "proj_9" }),
    };
    vi.spyOn(api, "artifactGet").mockResolvedValue(paperArtifact);

    renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art_paper_sel",
      path: "/artifacts/:artifactId",
    });

    const para = await screen.findByText(/Multi-head attention jointly attends/);
    const textNode = para.firstChild!;
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, 20);
    range.getBoundingClientRect = () =>
      ({
        top: 120,
        left: 160,
        bottom: 140,
        right: 260,
        width: 100,
        height: 20,
        x: 160,
        y: 120,
        toJSON: () => ({}),
      }) as DOMRect;
    const sel = window.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(range);

    fireEvent.mouseUp(screen.getByTestId("doc-renderer"));
    expect(await screen.findByTestId("selection-action-menu")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("selection-action-explain"));

    const state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("paper");
    expect(state.context.scopeId).toBe("paper_99");
    expect(state.context.artifactId).toBe("art_paper_sel");
    expect(state.context.scopeId).not.toBe("__research_library__");
  });
});
