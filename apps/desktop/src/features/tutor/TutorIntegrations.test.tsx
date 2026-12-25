import { fireEvent, screen, waitFor } from "@testing-library/react";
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
  type PaperView,
  type StudyPlan,
} from "@/lib/ipc";
import { materialAnnotationsApi } from "@/lib/materialAnnotationsIpc";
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
    expect(state.context.paperProjectId).toBe("proj_9");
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

  it("prompts for a real study course when creating a flashcard from a research artifact or paper PDF instead of black-holing into __research_library__", async () => {
    const paperArtifact: ArtifactDetail = {
      summary: {
        id: "art_paper_fc",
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
      contentMd: "Scaled dot-product attention divides by square root of dimension.",
      sectionIds: [],
      citations: {},
      metadataJson: JSON.stringify({ paperId: "paper_99", researchProjectId: "proj_9" }),
    };
    vi.spyOn(api, "artifactGet").mockResolvedValue(paperArtifact);
    vi.spyOn(api, "courseList").mockResolvedValue([
      {
        id: "course_ml",
        title: "Machine Learning",
        description: null,
        isImplicit: false,
        materialCount: 1,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ]);
    const flashcardSpy = vi.spyOn(api, "flashcardCreate").mockResolvedValue({
      id: "fc_1",
      courseId: "course_ml",
      kpId: null,
      kpTitle: null,
      front: "Scaled dot-product",
      back: "Divides by sqrt(d_k)",
      tags: ["manual"],
      sourceTaskId: null,
      createdAt: 1000,
      updatedAt: 1000,
    });

    renderWithProviders(<ArtifactDetailPage />, {
      route: "/artifacts/art_paper_fc",
      path: "/artifacts/:artifactId",
    });

    const para = await screen.findByText(/Scaled dot-product attention divides/);
    const textNode = para.firstChild!;
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, 18);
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
    fireEvent.click(await screen.findByTestId("selection-action-flashcard"));

    // Must show study course selector instead of silently binding to __research_library__
    const courseSelect = (await screen.findByTestId(
      "flashcard-course-select",
    )) as HTMLSelectElement;
    await waitFor(() => expect(courseSelect.value).toBe("course_ml"));
    fireEvent.change(screen.getByTestId("flashcard-back-input"), {
      target: { value: "Divides by sqrt(d_k)" },
    });
    fireEvent.click(screen.getByTestId("flashcard-save-btn"));

    await waitFor(() => expect(flashcardSpy).toHaveBeenCalledTimes(1));
    expect(flashcardSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        courseId: "course_ml",
        materialId: null,
      }),
    );
  });

  it("prompts for a real study course when creating a flashcard from MaterialReaderPage on a research paper", async () => {
    const paperMat: Material = {
      ...SAMPLE_MATERIAL,
      id: "m_paper_fc",
      courseId: "__research_library__",
      title: "RoFormer.md",
    };
    vi.spyOn(api, "materialGet").mockResolvedValue({
      material: paperMat,
      sections: [],
      textContent: "Rotary position embedding rotates query and key vectors.",
      slideImages: [],
    });
    vi.spyOn(api, "courseList").mockResolvedValue([
      {
        id: "course_nlp",
        title: "NLP Seminar",
        description: null,
        isImplicit: false,
        materialCount: 1,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ]);
    vi.spyOn(api, "researchPaperGetByMaterial").mockResolvedValue({
      id: "paper_rope",
      materialId: "m_paper_fc",
      materialParseStatus: "ready",
      title: "RoFormer",
      authors: ["Jianlin Su"],
      year: 2021,
      venue: null,
      abstractText: null,
      doi: null,
      arxivId: "2104.09864",
      s2Id: null,
      openalexId: null,
      url: null,
      pdfUrl: null,
      isOpenAccess: true,
      citationCount: 100,
      referenceCount: 10,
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
    const flashcardSpy = vi.spyOn(api, "flashcardCreate").mockResolvedValue({
      id: "fc_2",
      courseId: "course_nlp",
      kpId: null,
      kpTitle: null,
      front: "Rotary position",
      back: "Rotates Q and K",
      tags: ["manual"],
      sourceTaskId: null,
      createdAt: 1000,
      updatedAt: 1000,
    });

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_paper_fc?page=1",
      path: "/reader/:materialId",
    });

    const textEl = await screen.findByText(/Rotary position embedding rotates/);
    const textNode = textEl.firstChild!;
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, 15);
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

    fireEvent.mouseUp(textEl);
    fireEvent.click(await screen.findByTestId("selection-action-flashcard"));

    const courseSelect = (await screen.findByTestId(
      "flashcard-course-select",
    )) as HTMLSelectElement;
    await waitFor(() => expect(courseSelect.value).toBe("course_nlp"));
    fireEvent.change(screen.getByTestId("flashcard-back-input"), {
      target: { value: "Rotates Q and K" },
    });
    fireEvent.click(screen.getByTestId("flashcard-save-btn"));

    await waitFor(() => expect(flashcardSpy).toHaveBeenCalledTimes(1));
    expect(flashcardSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        courseId: "course_nlp",
        materialId: null,
      }),
    );
  });

  it("passes active ?projectId= to header, selection, and annotation openTutor entrypoints on MaterialReaderPage", async () => {
    const sharedPaperMat: Material = {
      ...SAMPLE_MATERIAL,
      id: "m_shared_paper",
      courseId: "__research_library__",
      title: "SharedAttention.md",
    };
    const sharedPaper: PaperView = {
      id: "paper_shared",
      materialId: "m_shared_paper",
      materialParseStatus: "ready",
      title: "Shared Attention Paper",
      authors: ["Ashish Vaswani"],
      year: 2017,
      venue: "NeurIPS",
      abstractText: "Transformers across dual projects",
      doi: null,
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
      projectIds: ["proj_A", "proj_B"],
      noteCount: 0,
      createdAt: 1000,
      updatedAt: 1000,
    };

    vi.spyOn(api, "materialGet").mockResolvedValue({
      material: sharedPaperMat,
      sections: [
        {
          id: "sec_intro",
          materialId: "m_shared_paper",
          parentId: null,
          ord: 0,
          level: 1,
          title: "Introduction",
          pageStart: 1,
          pageEnd: 2,
        },
      ],
      textContent: "Scaled dot-product attention computes compatibility weights.",
      slideImages: [],
    });
    vi.spyOn(api, "courseList").mockResolvedValue([]);
    vi.spyOn(api, "skillList").mockResolvedValue([]);
    vi.spyOn(api, "researchPaperGetByMaterial").mockResolvedValue(sharedPaper);
    vi.spyOn(api, "researchNoteList").mockResolvedValue([]);
    vi.spyOn(materialAnnotationsApi, "list").mockResolvedValue([
      {
        id: "ann_shared_1",
        materialId: "m_shared_paper",
        page: 1,
        kind: "highlight",
        color: "amber",
        quoteText: "Scaled dot-product attention",
        noteText: "Check project A framing",
        rectsJson: null,
        createdAt: 1000,
        updatedAt: 1000,
      },
    ]);

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_shared_paper?projectId=proj_A&page=1",
      path: "/reader/:materialId",
    });

    // Entrypoint A: header Ask Tutor button
    await screen.findByTestId("reader-tab-notes");
    fireEvent.click(screen.getByTestId("reader-ask-tutor-btn"));
    expect(useTutorDrawerStore.getState().context).toMatchObject({
      scopeType: "paper",
      scopeId: "paper_shared",
      paperProjectId: "proj_A",
      materialId: "m_shared_paper",
    });

    // Entrypoint B: text selection menu -> Explain
    useTutorDrawerStore.getState().closeTutor();
    const textEl = await screen.findByText(/Scaled dot-product attention computes/);
    const textNode = textEl.firstChild!;
    const range = document.createRange();
    range.setStart(textNode, 0);
    range.setEnd(textNode, 18);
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
    fireEvent.mouseUp(textEl);
    fireEvent.click(await screen.findByTestId("selection-action-explain"));
    expect(useTutorDrawerStore.getState().context).toMatchObject({
      scopeType: "paper",
      scopeId: "paper_shared",
      paperProjectId: "proj_A",
    });
    sel.removeAllRanges();

    // Entrypoint C: annotation sidebar -> Send to Tutor
    useTutorDrawerStore.getState().closeTutor();
    fireEvent.click(screen.getByTestId("reader-tab-annotations"));
    fireEvent.click(await screen.findByTestId("annotation-tutor-ann_shared_1"));
    expect(useTutorDrawerStore.getState().context).toMatchObject({
      scopeType: "paper",
      scopeId: "paper_shared",
      paperProjectId: "proj_A",
    });
  });

  it("strips unbound ?projectId= on MaterialReaderPage when paper is no longer linked to that project", async () => {
    const paperMat: Material = {
      ...SAMPLE_MATERIAL,
      id: "m_shared_unbound",
      courseId: "__research_library__",
      title: "SharedUnbound.md",
    };
    vi.spyOn(api, "materialGet").mockResolvedValue({
      material: paperMat,
      sections: [],
      textContent: "Unbound project fallback test.",
      slideImages: [],
    });
    vi.spyOn(api, "courseList").mockResolvedValue([]);
    vi.spyOn(api, "researchPaperGetByMaterial").mockResolvedValue({
      id: "paper_shared",
      materialId: "m_shared_unbound",
      materialParseStatus: "ready",
      title: "Shared Paper Bound Only To B",
      authors: ["Author"],
      year: 2024,
      venue: null,
      abstractText: null,
      doi: null,
      arxivId: null,
      s2Id: null,
      openalexId: null,
      url: null,
      pdfUrl: null,
      isOpenAccess: true,
      citationCount: 0,
      referenceCount: 0,
      bibtexRaw: null,
      tags: [],
      readStatus: "reading",
      rating: 0,
      tldrJson: null,
      reproChecklistJson: null,
      sourceProvider: "manual",
      projectIds: ["proj_B"],
      noteCount: 0,
      createdAt: 1000,
      updatedAt: 1000,
    });
    vi.spyOn(api, "researchNoteList").mockResolvedValue([]);

    renderWithProviders(<MaterialReaderPage />, {
      route: "/reader/m_shared_unbound?projectId=proj_removed&page=1",
      path: "/reader/:materialId",
    });

    await screen.findByTestId("reader-tab-notes");
    fireEvent.click(screen.getByTestId("reader-ask-tutor-btn"));

    const state = useTutorDrawerStore.getState();
    expect(state.isOpen).toBe(true);
    expect(state.context.scopeType).toBe("paper");
    expect(state.context.scopeId).toBe("paper_shared");
    expect(state.context.paperProjectId).toBeUndefined();
  });
});
