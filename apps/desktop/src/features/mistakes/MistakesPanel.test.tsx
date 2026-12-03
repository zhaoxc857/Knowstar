import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { open, save } from "@tauri-apps/plugin-dialog";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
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

describe("MistakesPanel", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
  });

  it("filters mistakes, updates notes & status, creates from photo/OCR, triggers AI actions, and exports notebook", async () => {
    let mistakes: MistakeView[] = [BASE_MISTAKE];
    const recordedCmds: Array<{ cmd: string; args: unknown }> = [];

    vi.mocked(open).mockResolvedValue("C:\\tmp\\photo_mistake.png");
    vi.mocked(save).mockResolvedValue("C:\\tmp\\mistakes.md");

    mockIPC((cmd, args) => {
      recordedCmds.push({ cmd, args });
      if (cmd === "mistakes_list") {
        const p = (args ?? {}) as { status?: string | null; errorType?: string | null };
        return mistakes.filter(
          (m) =>
            (!p.status || m.status === p.status) &&
            (!p.errorType || m.errorType === p.errorType),
        );
      }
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
      if (cmd === "mistake_classify" || cmd === "mistake_generate_variants" || cmd === "task_start_skill") {
        const t: TaskView = {
          id: "task_m3b",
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
        return t;
      }
      if (cmd === "export_check_tools") {
        return {
          pandocAvailable: true,
          pandocPath: "pandoc",
          pandocVersion: "3.1",
          typstAvailable: true,
          typstPath: "typst",
          typstVersion: "0.15",
          fontsAvailable: true,
          cjkFonts: [],
        };
      }
      if (cmd === "mistake_export") {
        return {
          outputPath: "C:\\tmp\\mistakes.md",
          format: "markdown",
          bytesWritten: 256,
          artifactCount: 1,
          missingCitations: 0,
          warnings: [],
        };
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

    // Save notes & update status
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

    // Practice variant jump
    fireEvent.click(screen.getByTestId("mistake-practice-variant-vq1"));
    expect(onOpenPractice).toHaveBeenCalledWith({ source: "variant", questionId: "vq1" });

    // Photo / OCR capture
    fireEvent.click(screen.getByTestId("mistake-photo-browse-btn"));
    await waitFor(() =>
      expect((screen.getByTestId("mistake-photo-path-input") as HTMLInputElement).value).toBe(
        "C:\\tmp\\photo_mistake.png",
      ),
    );
    fireEvent.click(screen.getByTestId("mistake-photo-submit-btn"));
    await screen.findByTestId("mistake-card-mis_photo");

    // Generate variants & classify
    fireEvent.click(screen.getByTestId("mistake-classify-mis1"));
    fireEvent.click(screen.getByTestId("mistake-variant-mis1"));
    await waitFor(() => {
      expect(recordedCmds.some((c) => c.cmd === "mistake_classify")).toBe(true);
      expect(recordedCmds.some((c) => c.cmd === "mistake_generate_variants")).toBe(true);
    });

    // Export Mistake Notebook honoring active errorTypeFilter
    fireEvent.change(screen.getByTestId("mistakes-filter-error-type"), {
      target: { value: "knowledge_gap" },
    });
    await screen.findByTestId("mistake-card-mis1");
    fireEvent.click(screen.getByTestId("mistakes-export-btn"));
    await screen.findByTestId("mistake-export-modal");
    fireEvent.click(screen.getByTestId("mistake-export-submit-btn"));
    await screen.findByTestId("mistake-export-success");

    const exportCmd = recordedCmds.find((c) => c.cmd === "mistake_export");
    expect(exportCmd).toBeDefined();
    expect((exportCmd?.args as { req?: { errorType?: string | null } })?.req?.errorType).toBe(
      "knowledge_gap",
    );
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
});
