import { QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  RESEARCH_AGENT_IDS,
  RESEARCH_SKILL_IDS,
  RESEARCH_SKILL_PREFIX,
  buildResearchProjectSearchParams,
  buildResearchProjectUrl,
  invalidateResearchBlackboardMutation,
  invalidateResearchCharterMutation,
  invalidateResearchCitationGraphMutation,
  invalidateResearchDatasetMutation,
  invalidateResearchEvidenceMutation,
  invalidateResearchExperimentMutation,
  invalidateResearchImportMutation,
  invalidateResearchManuscriptCompileMutation,
  invalidateResearchManuscriptPolishMutation,
  invalidateResearchManuscriptSectionMutation,
  invalidateResearchNotesMutation,
  invalidateResearchPaperMutation,
  invalidateResearchProjectMutation,
  invalidateResearchResultsMutation,
  invalidateResearchScoutMutation,
  invalidateResearchTaskOutput,
  isResearchAgentId,
  isResearchSkillId,
  isResearchSkillOrAgentId,
  isResearchTaskActionableStatus,
} from "./researchCacheSync";
import {
  formatPaperAuthors,
  formatPaperByline,
  getPaperPdfBadgeState,
  sanitizeHttpPaperUrl,
} from "./researchFormatters";
import {
  hasOpenModalOverlay,
  isModKey,
  isResearchEditableTarget,
  isResearchImeComposing,
  isResearchShortcutBlocked,
} from "./researchShortcuts";

const FORBIDDEN_LEARNING_QUERY_ROOTS = new Set([
  "questions",
  "flashcards",
  "reviewDueCards",
  "knowledgePoints",
  "knowledgeGraph",
  "prereqCheck",
  "mistakes",
  "courses",
  "course",
  "plans",
  "studyPlans",
  "tutorSessions",
]);

function createSpiedQueryClient() {
  const qc = new QueryClient();
  const spy = vi.spyOn(qc, "invalidateQueries").mockResolvedValue();
  const getKeys = () => spy.mock.calls.map((c) => c[0]?.queryKey ?? []);
  const assertZeroLearningKeys = () => {
    for (const key of getKeys()) {
      const root = Array.isArray(key) ? String(key[0] ?? "") : "";
      expect(
        FORBIDDEN_LEARNING_QUERY_ROOTS.has(root),
        `Unexpected Learning query key invalidated: ${JSON.stringify(key)}`,
      ).toBe(false);
    }
  };
  return { qc, spy, getKeys, assertZeroLearningKeys };
}

describe("researchCacheSync", () => {
  afterEach(() => {
    document.body.innerHTML = "";
    vi.restoreAllMocks();
  });

  it("identifies all 8 ks.research.* skills, all 6 research agents, and literature-scout awaiting_approval status", () => {
    expect(RESEARCH_SKILL_PREFIX).toBe("ks.research.");
    expect(RESEARCH_SKILL_IDS).toHaveLength(8);
    expect(RESEARCH_AGENT_IDS).toHaveLength(6);

    for (const skillId of RESEARCH_SKILL_IDS) {
      expect(isResearchSkillId(skillId)).toBe(true);
      expect(isResearchAgentId(skillId)).toBe(false);
      expect(isResearchSkillOrAgentId(skillId)).toBe(true);
      expect(isResearchTaskActionableStatus(skillId, "completed")).toBe(true);
      expect(isResearchTaskActionableStatus(skillId, "awaiting_approval")).toBe(false);
      expect(isResearchTaskActionableStatus(skillId, "running")).toBe(false);
    }

    for (const agentId of RESEARCH_AGENT_IDS) {
      expect(isResearchAgentId(agentId)).toBe(true);
      expect(isResearchSkillId(agentId)).toBe(false);
      expect(isResearchSkillOrAgentId(agentId)).toBe(true);
      expect(isResearchTaskActionableStatus(agentId, "completed")).toBe(true);
      expect(isResearchTaskActionableStatus(agentId, "awaiting_approval")).toBe(
        agentId === "literature-scout",
      );
    }

    expect(isResearchSkillOrAgentId("ks.learn.lecture-notes")).toBe(false);
    expect(isResearchSkillOrAgentId("socratic-coach")).toBe(false);
    expect(isResearchSkillOrAgentId(null)).toBe(false);
    expect(isResearchTaskActionableStatus("ks.learn.extract-kp", "completed")).toBe(false);
  });

  it("invalidates complete research caches for all 8 ks.research.* skills while touching zero Learning keys", async () => {
    for (const skillId of RESEARCH_SKILL_IDS) {
      const { qc, getKeys, assertZeroLearningKeys } = createSpiedQueryClient();
      await invalidateResearchTaskOutput(qc, {
        skillId,
        status: "completed",
        scopeKind: "paper",
        scopeId: "paper_42",
        artifactId: "art_99",
      });
      const keys = getKeys();
      expect(keys).toContainEqual(["researchArtifacts"]);
      expect(keys).toContainEqual(["artifacts"]);
      expect(keys).toContainEqual(["artifact"]);
      expect(keys).toContainEqual(["artifact", "art_99"]);
      expect(keys).toContainEqual(["researchPapers"]);
      expect(keys).toContainEqual(["researchPaper", "paper_42"]);
      expect(keys).toContainEqual(["researchPaperByMaterial"]);
      expect(keys).toContainEqual(["researchProjects"]);
      expect(keys).toContainEqual(["synthesisBibPreview"]);
      expect(keys).toContainEqual(["homeDashboardSummary"]);
      assertZeroLearningKeys();
    }
  });

  it("invalidates literature-scout on awaiting_approval (incl. ['citationGraph']) and all 6 research agents without touching Learning keys", async () => {
    const { qc: scoutQc, getKeys: getScoutKeys, assertZeroLearningKeys: checkScout } =
      createSpiedQueryClient();
    await invalidateResearchTaskOutput(scoutQc, {
      skillId: "literature-scout",
      status: "awaiting_approval",
      scopeKind: "research_project",
      scopeId: "proj_1",
    });
    const scoutKeys = getScoutKeys();
    expect(scoutKeys).toContainEqual(["researchScreening", "proj_1"]);
    expect(scoutKeys).toContainEqual(["researchScoutTasks", "proj_1"]);
    expect(scoutKeys).toContainEqual(["researchEvidence", "proj_1"]);
    expect(scoutKeys).toContainEqual(["citationGraph"]);
    expect(scoutKeys).toContainEqual(["homeDashboardSummary"]);
    checkScout();

    // Non-scout agents ignore awaiting_approval
    const { qc: skipQc, getKeys: getSkipKeys } = createSpiedQueryClient();
    await invalidateResearchTaskOutput(skipQc, {
      skillId: "claim-citation-auditor",
      status: "awaiting_approval",
      scopeKind: "research_project",
      scopeId: "proj_1",
    });
    expect(getSkipKeys()).toHaveLength(0);

    // Remaining 5 agents on completed
    const expectedByAgent: Record<string, ReadonlyArray<readonly unknown[]>> = {
      "research-design-advisor": [
        ["researchCharter", "proj_1"],
        ["researchManuscriptLint", "proj_1"],
      ],
      "dataset-architect": [["researchDatasetSpecs", "proj_1"]],
      "experiment-analyst": [
        ["researchExperimentPlans", "proj_1"],
        ["researchResultFacts", "proj_1"],
      ],
      "manuscript-drafter": [
        ["researchManuscript", "proj_1"],
        ["researchClaimAudits", "proj_1"],
        ["researchManuscriptLint", "proj_1"],
      ],
      "claim-citation-auditor": [
        ["researchClaimAudits", "proj_1"],
        ["researchManuscript", "proj_1"],
        ["researchManuscriptLint", "proj_1"],
      ],
    };

    for (const [agentId, expectedKeys] of Object.entries(expectedByAgent)) {
      const { qc, getKeys, assertZeroLearningKeys } = createSpiedQueryClient();
      await invalidateResearchTaskOutput(qc, {
        skillId: agentId,
        status: "completed",
        scopeKind: "research_project",
        scopeId: "proj_1",
      });
      const keys = getKeys();
      for (const expected of expectedKeys) {
        expect(keys).toContainEqual(expected);
      }
      assertZeroLearningKeys();
    }
  });

  it("covers polish -> researchClaimAudits + researchManuscriptLint, compile -> artifacts + homeDashboardSummary, and all direct mutation helpers", async () => {
    const { qc, spy, getKeys, assertZeroLearningKeys } = createSpiedQueryClient();

    await invalidateResearchManuscriptPolishMutation(qc, "proj_ms");
    expect(getKeys()).toContainEqual(["researchManuscript", "proj_ms"]);
    expect(getKeys()).toContainEqual(["researchClaimAudits", "proj_ms"]);
    expect(getKeys()).toContainEqual(["researchManuscriptLint", "proj_ms"]);
    assertZeroLearningKeys();

    spy.mockClear();
    await invalidateResearchManuscriptCompileMutation(qc, "proj_ms");
    expect(getKeys()).toContainEqual(["researchArtifacts"]);
    expect(getKeys()).toContainEqual(["artifacts"]);
    expect(getKeys()).toContainEqual(["artifact"]);
    expect(getKeys()).toContainEqual(["homeDashboardSummary"]);
    assertZeroLearningKeys();

    spy.mockClear();
    await invalidateResearchResultsMutation(qc, "proj_ms");
    expect(getKeys()).toContainEqual(["researchResultFacts", "proj_ms"]);
    expect(getKeys()).toContainEqual(["researchExperimentPlans", "proj_ms"]);
    expect(getKeys()).toContainEqual(["researchManuscriptLint", "proj_ms"]);
    assertZeroLearningKeys();

    spy.mockClear();
    await invalidateResearchScoutMutation(qc, "proj_ms", { checkpointApproved: true });
    expect(getKeys()).toContainEqual(["researchProjects"]);
    expect(getKeys()).toContainEqual(["citationGraph"]);
    expect(getKeys()).toContainEqual(["synthesisBibPreview"]);
    expect(getKeys()).toContainEqual(["researchManuscriptLint", "proj_ms"]);
    assertZeroLearningKeys();

    spy.mockClear();
    await Promise.all([
      invalidateResearchCharterMutation(qc, "proj_ms"),
      invalidateResearchEvidenceMutation(qc, "proj_ms"),
      invalidateResearchDatasetMutation(qc, "proj_ms"),
      invalidateResearchExperimentMutation(qc, "proj_ms"),
      invalidateResearchManuscriptSectionMutation(qc, "proj_ms"),
      invalidateResearchPaperMutation(qc, {
        paperId: "p1",
        materialId: "m1",
        projectId: "proj_ms",
        includeMaterials: true,
        deleted: true,
      }),
      invalidateResearchImportMutation(qc, { projectId: "proj_ms" }),
      invalidateResearchProjectMutation(qc, {
        projectId: "proj_ms",
        membershipChanged: true,
        deleted: true,
      }),
      invalidateResearchNotesMutation(qc, { paperId: "p1", materialId: "m1" }),
      invalidateResearchCitationGraphMutation(qc, {
        projectId: "proj_ms",
        paperId: "p1",
        paperAddedOrIngested: true,
        includeMaterials: true,
      }),
      invalidateResearchBlackboardMutation(qc, "proj_ms", "screening"),
    ]);
    expect(getKeys()).toContainEqual(["citationGraph"]);
    expect(getKeys()).toContainEqual(["paperNotes", "p1"]);
    assertZeroLearningKeys();
  });

  it("builds URL search params for cross-stage deep-links while clearing stale sub-params", () => {
    const base = new URLSearchParams("keep=1&tab=manuscript&section=sec_1&line=12&claim=C2");
    const toFacts = buildResearchProjectSearchParams(base, {
      tab: "results",
      factCode: "N001",
    });
    expect(toFacts.get("keep")).toBe("1");
    expect(toFacts.get("tab")).toBe("results");
    expect(toFacts.get("fact")).toBe("N001");
    expect(toFacts.has("section")).toBe(false);
    expect(toFacts.has("line")).toBe(false);
    expect(toFacts.has("claim")).toBe(false);

    const toManuscriptLine = buildResearchProjectSearchParams(toFacts, {
      tab: "manuscript",
      sectionId: "sec_2",
      claimCode: "C4",
      line: 19,
    });
    expect(toManuscriptLine.get("tab")).toBe("manuscript");
    expect(toManuscriptLine.get("section")).toBe("sec_2");
    expect(toManuscriptLine.get("claim")).toBe("C4");
    expect(toManuscriptLine.get("line")).toBe("19");
    expect(toManuscriptLine.has("fact")).toBe(false);

    expect(
      buildResearchProjectUrl("proj_alpha", { tab: "reading", paperId: "paper_7" }),
    ).toBe("/research/proj_alpha?tab=reading&paperId=paper_7");
  });
});

describe("researchShortcuts", () => {
  afterEach(() => {
    document.body.innerHTML = "";
  });

  it("detects IME composition, editable elements, open aria-modal dialogs, and modifier guards", () => {
    expect(isResearchImeComposing({ key: "j", isComposing: true })).toBe(true);
    expect(isResearchImeComposing({ key: "j", keyCode: 229 })).toBe(true);
    expect(isResearchImeComposing({ key: "Process" })).toBe(true);
    expect(isResearchImeComposing({ key: "j", nativeEvent: { isComposing: true } })).toBe(true);
    expect(isResearchImeComposing({ key: "j" })).toBe(false);

    expect(isModKey({ ctrlKey: true, metaKey: false, altKey: false })).toBe(true);
    expect(isModKey({ ctrlKey: false, metaKey: true, altKey: false })).toBe(true);
    expect(isModKey({ ctrlKey: true, metaKey: false, altKey: true })).toBe(false);

    const input = document.createElement("input");
    const textarea = document.createElement("textarea");
    const div = document.createElement("div");
    document.body.append(input, textarea, div);

    expect(isResearchEditableTarget(input)).toBe(true);
    expect(isResearchEditableTarget(textarea)).toBe(true);
    expect(isResearchEditableTarget(div)).toBe(false);

    // Single-key screening shortcut blocked inside input, allowed on non-editable div
    expect(isResearchShortcutBlocked({ key: "j", target: input })).toBe(true);
    expect(isResearchShortcutBlocked({ key: "j", target: div })).toBe(false);

    // Ctrl/Cmd+S allowed inside textarea when allowInEditable + allowModKey are true, except Ctrl/Cmd+K
    expect(
      isResearchShortcutBlocked(
        { key: "s", ctrlKey: true, target: textarea },
        { allowInEditable: true, allowModKey: true },
      ),
    ).toBe(false);
    expect(
      isResearchShortcutBlocked(
        { key: "k", ctrlKey: true, target: textarea },
        { allowInEditable: true, allowModKey: true },
      ),
    ).toBe(true);

    // Open modal blocks background shortcuts unless allowInModal is set
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    dialog.setAttribute("aria-modal", "true");
    document.body.appendChild(dialog);
    expect(hasOpenModalOverlay()).toBe(true);
    expect(isResearchShortcutBlocked({ key: "j", target: div })).toBe(true);
    expect(
      isResearchShortcutBlocked(
        { key: "Enter", ctrlKey: true, target: input },
        { allowInModal: true, allowInEditable: true, allowModKey: true },
      ),
    ).toBe(false);
  });
});

describe("researchFormatters", () => {
  it("sanitizes paper HTTP(S) URLs and formats authors, bylines, and PDF parse status badges", () => {
    expect(sanitizeHttpPaperUrl(" https://arxiv.org/abs/2407.08608 ")).toBe(
      "https://arxiv.org/abs/2407.08608",
    );
    expect(sanitizeHttpPaperUrl("http://example.org/paper.pdf")).toBe(
      "http://example.org/paper.pdf",
    );
    expect(sanitizeHttpPaperUrl("javascript:alert(1)")).toBeNull();
    expect(sanitizeHttpPaperUrl("data:text/html,<h1>x</h1>")).toBeNull();
    expect(sanitizeHttpPaperUrl("file:///C:/secret.pdf")).toBeNull();
    expect(sanitizeHttpPaperUrl("https://user:pass@example.org/p.pdf")).toBeNull();
    expect(sanitizeHttpPaperUrl("https://example.org/bad\nurl")).toBeNull();

    expect(formatPaperAuthors(["Jay Shah", "Tri Dao", "Alice", "Bob", "Carol"], 3, " et al.")).toBe(
      "Jay Shah, Tri Dao, Alice et al.",
    );
    expect(
      formatPaperByline({ authors: ["Jay Shah", "Tri Dao"], venue: "NeurIPS", year: 2024 }),
    ).toBe("Jay Shah, Tri Dao · NeurIPS · 2024");

    expect(getPaperPdfBadgeState({ materialId: null, materialParseStatus: null })).toBe(
      "metadata_only",
    );
    expect(getPaperPdfBadgeState({ materialId: "mat_1", materialParseStatus: "ready" })).toBe(
      "ready",
    );
    expect(getPaperPdfBadgeState({ materialId: "mat_1", materialParseStatus: "pending" })).toBe(
      "parsing",
    );
  });
});
