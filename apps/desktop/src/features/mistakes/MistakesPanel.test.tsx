import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { open, save } from "@tauri-apps/plugin-dialog";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { MistakesPanel } from "@/features/mistakes/MistakesPanel";
import type { Material, MistakeView, TaskView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";

const MATERIALS: Material[] = [
  {
    id: "m1",
    courseId: "c1",
    kind: "pdf",
    title: "Calculus.pdf",
    filePath: "/docs/calc.pdf",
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
];

const BASE_MISTAKE: MistakeView = {
  id: "mis1",
  courseId: "c1",
  questionId: "q1",
  attemptId: "a1",
  kpId: "kp1",
  kpTitle: "Chain Rule",
  status: "open",
  errorType: "knowledge_gap",
  errorReason: "Missed inner derivative",
  diagnosis: "Multiply by inner derivative 2x.",
  sourceImagePath: null,
  stem: "Compute derivative of $\\sin(x^2)$.",
  notes: "",
  answerKey: "$2x\\cos(x^2)$",
  explanation: "Apply chain rule.",
  variantQuestionIds: ["vq1"],
  variantCount: 1,
  createdAt: 1000,
  updatedAt: 1000,
};

function makeTask(id = "task_m3b"): TaskView {
  return {
    id,
    kind: "skill",
    skillId: "ks.mistakes.variant",
    scopeKind: "mistake",
    scopeId: "mis1",
    title: "Variant task",
    status: "running",
    progressPct: 10,
    completedSteps: 0,
    totalSteps: 3,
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

describe("MistakesPanel", () => {
  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    await i18n.changeLanguage("zh-CN");
  });

  it("updates notes & status and jumps to practice variant", async () => {
    let mistakes: MistakeView[] = [BASE_MISTAKE];
    const recordedCmds: Array<{ cmd: string; args: unknown }> = [];

    mockIPC((cmd, args) => {
      recordedCmds.push({ cmd, args });
      if (cmd === "mistakes_list") return [...mistakes];
      if (cmd === "knowledge_points_list") {
        return [{ id: "kp1", title: "Chain Rule", summary: "d/dx f(g(x))" }];
      }
      if (cmd === "mistake_update_status") {
        const { req } = args as { req: { mistakeId: string; status?: string; notes?: string } };
        mistakes = mistakes.map((m) =>
          m.id === req.mistakeId
            ? {
                ...m,
                status: (req.status as MistakeView["status"]) ?? m.status,
                notes: req.notes !== undefined ? req.notes : m.notes,
              }
            : m,
        );
        return mistakes.find((m) => m.id === req.mistakeId);
      }
      return undefined;
    });

    const onOpenPractice = vi.fn();
    renderWithProviders(
      <MistakesPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={MATERIALS}
        onOpenPractice={onOpenPractice}
      />,
    );

    await screen.findByTestId("mistake-card-mis1");

    fireEvent.change(screen.getByTestId("mistake-notes-input-mis1"), {
      target: { value: "Review chain rule daily" },
    });
    fireEvent.click(screen.getByTestId("mistake-notes-save-mis1"));
    await waitFor(() =>
      expect(recordedCmds.some((c) => c.cmd === "mistake_update_status")).toBe(true),
    );

    fireEvent.change(screen.getByTestId("mistake-status-select-mis1"), {
      target: { value: "resolved" },
    });
    await waitFor(() =>
      expect(
        recordedCmds.filter((c) => c.cmd === "mistake_update_status").length,
      ).toBeGreaterThanOrEqual(2),
    );

    fireEvent.click(screen.getByTestId("mistake-practice-variant-vq1"));
    expect(onOpenPractice).toHaveBeenCalledWith({ source: "variant", questionId: "vq1" });
  });

  it("creates mistake from photo/OCR and triggers AI classify and variant actions", async () => {
    let mistakes: MistakeView[] = [BASE_MISTAKE];
    const recordedCmds: Array<{ cmd: string; args: unknown }> = [];

    vi.mocked(open).mockResolvedValue("C:\\tmp\\photo_mistake.png");

    mockIPC((cmd, args) => {
      recordedCmds.push({ cmd, args });
      if (cmd === "mistakes_list") return [...mistakes];
      if (cmd === "knowledge_points_list") {
        return [{ id: "kp1", title: "Chain Rule", summary: "d/dx f(g(x))" }];
      }
      if (cmd === "mistake_create_from_image") {
        const created: MistakeView = {
          ...BASE_MISTAKE,
          id: "mis_photo",
          stem: "Recognized OCR stem",
          sourceImagePath: "C:\\data\\mistakes\\mis_photo.png",
          variantQuestionIds: [],
          variantCount: 0,
        };
        mistakes = [created, ...mistakes];
        return {
          mistake: created,
          ocrText: "Recognized OCR stem",
          visionUsed: false,
          warnings: ["vision_skipped_ocr_only"],
        };
      }
      if (cmd === "mistake_classify" || cmd === "mistake_generate_variants") {
        return makeTask();
      }
      return undefined;
    });

    renderWithProviders(
      <MistakesPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={MATERIALS}
      />,
    );

    await screen.findByTestId("mistake-card-mis1");

    fireEvent.click(screen.getByTestId("mistake-photo-browse-btn"));
    await waitFor(() =>
      expect((screen.getByTestId("mistake-photo-path-input") as HTMLInputElement).value).toBe(
        "C:\\tmp\\photo_mistake.png",
      ),
    );
    fireEvent.click(screen.getByTestId("mistake-photo-submit-btn"));
    await screen.findByTestId("mistake-card-mis_photo");

    fireEvent.click(screen.getByTestId("mistake-classify-mis1"));
    fireEvent.click(screen.getByTestId("mistake-variant-mis1"));
    await waitFor(() => {
      expect(recordedCmds.some((c) => c.cmd === "mistake_classify")).toBe(true);
      expect(recordedCmds.some((c) => c.cmd === "mistake_generate_variants")).toBe(true);
    });
  });

  it("exports notebook via unified ExportDialog honoring filters, includeCitations toggle, localized labels, and tool gating", async () => {
    const recordedCmds: Array<{ cmd: string; args: unknown }> = [];
    vi.mocked(save).mockResolvedValue("C:\\tmp\\mistakes.md");

    mockIPC((cmd, args) => {
      recordedCmds.push({ cmd, args });
      if (cmd === "mistakes_list") {
        const p = (args ?? {}) as { status?: string | null; errorType?: string | null };
        return [BASE_MISTAKE].filter(
          (m) =>
            (!p.status || m.status === p.status) &&
            (!p.errorType || m.errorType === p.errorType),
        );
      }
      if (cmd === "knowledge_points_list") return [];
      if (cmd === "export_check_tools") {
        return {
          pandocAvailable: true,
          pandocPath: "pandoc",
          pandocVersion: "3.1",
          typstAvailable: false,
          typstPath: null,
          typstVersion: null,
          fontsAvailable: true,
          cjkFonts: [],
        };
      }
      if (cmd === "mistake_export") {
        const { req } = args as { req: { outputPath: string; format: string } };
        return {
          outputPath: req.outputPath,
          format: req.format,
          bytesWritten: 256,
          artifactCount: 1,
          missingCitations: 0,
          warnings: [],
        };
      }
      return undefined;
    });

    renderWithProviders(
      <MistakesPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={MATERIALS}
      />,
    );

    await screen.findByTestId("mistake-card-mis1");
    fireEvent.change(screen.getByTestId("mistakes-filter-error-type"), {
      target: { value: "knowledge_gap" },
    });
    await screen.findByTestId("mistake-card-mis1");

    fireEvent.click(screen.getByTestId("mistakes-export-btn"));
    const modal = await screen.findByTestId("mistake-export-modal");
    expect(modal).toHaveAttribute("role", "dialog");
    expect(within(modal).queryByText("export.outputPath")).toBeNull();
    expect(within(modal).getByText("保存路径")).toBeInTheDocument();

    // Verify tool gating when Typst is missing for PDF
    fireEvent.click(screen.getByTestId("mistake-export-format-pdf"));
    expect(screen.getByTestId("mistake-export-tool-missing-banner")).toBeInTheDocument();
    expect(screen.getByTestId("mistake-export-submit-btn")).toBeDisabled();

    // Switch back to markdown and toggle includeCitations off
    fireEvent.click(screen.getByTestId("mistake-export-format-markdown"));
    fireEvent.click(screen.getByTestId("mistake-export-include-citations"));
    fireEvent.click(screen.getByTestId("mistake-export-submit-btn"));
    await screen.findByTestId("mistake-export-success");

    const exportCmd = recordedCmds.find((c) => c.cmd === "mistake_export");
    expect(exportCmd).toBeDefined();
    expect(
      (exportCmd?.args as { req?: { errorType?: string | null; includeCitations?: boolean } })
        ?.req,
    ).toMatchObject({
      errorType: "knowledge_gap",
      includeCitations: false,
      format: "markdown",
      outputPath: "C:\\tmp\\mistakes.md",
    });
  });

  it("localizes legacy raw mistake reasons (wrong_attempt / photo_ocr) into Chinese", async () => {
    const legacyMistakes: MistakeView[] = [
      {
        ...BASE_MISTAKE,
        id: "mis_legacy_1",
        errorReason: "wrong_attempt",
        diagnosis: "",
      },
      {
        ...BASE_MISTAKE,
        id: "mis_legacy_2",
        errorReason: "photo_ocr",
        diagnosis: "",
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "mistakes_list") return legacyMistakes;
      if (cmd === "knowledge_points_list") return [];
      return undefined;
    });

    renderWithProviders(
      <MistakesPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={MATERIALS}
      />,
    );

    const card1 = await screen.findByTestId("mistake-card-mis_legacy_1");
    const card2 = await screen.findByTestId("mistake-card-mis_legacy_2");
    expect(card1).toHaveTextContent("作答错误（可点击“AI 归因”深入诊断错因）");
    expect(card1).not.toHaveTextContent("wrong_attempt");
    expect(card2).toHaveTextContent("拍照 OCR 录入（可点击“AI 归因”分析错因）");
    expect(card2).not.toHaveTextContent("photo_ocr");
  });

  it("opens Misconception Diagnostician via Deep Diagnose button, surfaces flawed->invariant rule tags, and jumps to variant practice", async () => {
    const startInputs: Array<Record<string, unknown>> = [];
    const onOpenPractice = vi.fn();

    mockIPC((cmd, args) => {
      if (cmd === "mistakes_list") return [BASE_MISTAKE];
      if (cmd === "knowledge_points_list") {
        return [{ id: "kp1", title: "Chain Rule", summary: "d/dx f(g(x))" }];
      }
      if (cmd === "agent_session_start") {
        const input = (args as { input: Record<string, unknown> }).input;
        startInputs.push(input);
        return {
          session: {
            id: "sess_diag_1",
            title: "错因深度诊治师: Chain Rule",
            scopeType: "mistake",
            scopeId: "mis1",
            materialId: "m1",
            kpId: "kp1",
            mistakeId: "mis1",
            artifactId: null,
            providerId: null,
            modelId: null,
            createdAt: "2026-01-01T00:00:00.000Z",
            updatedAt: "2026-01-01T00:00:00.000Z",
          },
          agentId: "misconception-diagnostician",
          agentName: "错因深度诊治师",
          messages: [
            {
              id: "msg_1",
              sessionId: "sess_diag_1",
              role: "assistant",
              content: "请说说当时为什么漏掉了内层导数 $2x$？",
              citations: [],
              citationsJson: "[]",
              contextSnippet: null,
              tokenIn: 15,
              tokenOut: 12,
              createdAt: "2026-01-01T00:00:01.000Z",
            },
          ],
          phase: "gate_with_variant",
          phaseTitle: "变式验证门控",
          hintLevel: 0,
          maxHintLevel: 0,
          turnCount: 1,
          completed: false,
          revealUnlocked: false,
          canUnlockReveal: false,
          toolEvents: [],
          summary: null,
          mistakeId: "mis1",
          flawedRule: "复合函数求导忽略内层导数",
          invariantRule: "(f(g(x)))' = f'(g(x)) · g'(x)",
          mistakeResolved: false,
          verifiedByAttemptId: null,
          defenseMode: false,
        };
      }
      return undefined;
    });

    renderWithProviders(
      <MistakesPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={MATERIALS}
        onOpenPractice={onOpenPractice}
      />,
    );

    await screen.findByTestId("mistake-card-mis1");
    fireEvent.click(screen.getByTestId("mistake-deep-diagnose-mis1"));

    expect(await screen.findByTestId("specialized-agent-modal")).toBeInTheDocument();
    await waitFor(() => expect(startInputs).toHaveLength(1));
    expect(startInputs[0]).toMatchObject({
      agentId: "misconception-diagnostician",
      mistakeId: "mis1",
      kpId: "kp1",
    });

    // Flawed -> Invariant rule insight tags now surface on the mistake card
    const insightRow = await screen.findByTestId("mistake-rule-insights-mis1");
    expect(insightRow).toHaveTextContent("复合函数求导忽略内层导数");
    expect(insightRow).toHaveTextContent("(f(g(x)))' = f'(g(x)) · g'(x)");

    // Clicking variant practice inside variant-gate closes modal and opens linked variant question
    fireEvent.click(screen.getByTestId("diagnostician-practice-variant-btn"));
    expect(onOpenPractice).toHaveBeenCalledWith({ source: "variant", questionId: "vq1" });
  });

  it("renders flawedRule and invariantRule directly from MistakeView without agent session fallback", async () => {
    const mistakesWithRules: MistakeView[] = [
      {
        ...BASE_MISTAKE,
        id: "mis_direct_rules",
        flawedRule: "Forget inner derivative when differentiating f(g(x))",
        invariantRule: "(f(g(x)))' = f'(g(x)) * g'(x)",
        verifiedByAttemptId: "att_verified_1",
      },
      {
        ...BASE_MISTAKE,
        id: "mis_no_rules",
        flawedRule: "   ",
        invariantRule: null,
        verifiedByAttemptId: null,
      },
    ];

    mockIPC((cmd) => {
      if (cmd === "mistakes_list") return mistakesWithRules;
      if (cmd === "knowledge_points_list") {
        return [{ id: "kp1", title: "Chain Rule", summary: "d/dx f(g(x))" }];
      }
      return undefined;
    });

    renderWithProviders(
      <MistakesPanel
        scopeKind="course"
        scopeId="c1"
        courseId="c1"
        materials={MATERIALS}
      />,
    );

    const insightRow = await screen.findByTestId("mistake-rule-insights-mis_direct_rules");
    expect(insightRow).toHaveTextContent("错误规则:");
    expect(insightRow).toHaveTextContent("Forget inner derivative when differentiating f(g(x))");
    expect(insightRow).toHaveTextContent("不变规律:");
    expect(insightRow).toHaveTextContent("(f(g(x)))' = f'(g(x)) * g'(x)");

    expect(screen.queryByTestId("mistake-rule-insights-mis_no_rules")).toBeNull();
  });
});
