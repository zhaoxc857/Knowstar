import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import * as tauriWebview from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: vi.fn(),
}));
import { Route } from "react-router";
import i18n from "@/i18n";
import { api, type ImportEvent, type Material } from "@/lib/ipc";
import prepare from "@/lib/review-fixtures/prepare.json";
import source from "@/lib/review-fixtures/source.json";
import { decodeApplyResult, decodePrepareQuote, decodeSourceList } from "@/lib/reviewIpc";
import { renderWithProviders } from "@/test/testUtils";
import { MaterialImportPanel } from "./MaterialImportPanel";
import { TaskDrawer } from "./TaskDrawer";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

const SAMPLE_MAT: Material = {
  id: "mat_imported",
  courseId: "c1",
  kind: "pdf",
  title: "Slides.pdf",
  filePath: "/docs/Slides.pdf",
  sha256: "abc123",
  pageCount: 10,
  parseStatus: "ready",
  lang: "en",
  visionUsed: true,
  visionSkippedReason: null,
  warnings: [],
  createdAt: 1000,
  updatedAt: 1000,
};

function mockOutlineImport(files: unknown) {
  const rows = decodeSourceList(files);
  vi.mocked(open).mockResolvedValueOnce(rows.map((row) => row.materialId));
  vi.spyOn(api, "materialImport").mockImplementation(async ({ path }) => ({
    ...SAMPLE_MAT, id: path, title: rows.find((row) => row.materialId === path)!.title,
  }));
  vi.spyOn(api, "settingsGet").mockResolvedValue({
    uiLang: "zh-CN", outputLang: null, theme: "system", roles: {},
  });
  vi.spyOn(api, "providersList").mockResolvedValue([]);
  const list = vi.spyOn(api, "reviewSourceList").mockResolvedValue(rows);
  const estimate = vi.spyOn(api, "reviewPrepareEstimate").mockImplementation(async (req) => {
    const lines = prepare.quote.lines.filter((line) => line.kind === "outline" &&
      req.items.some((item) => item.materialId === line.materialId));
    return decodePrepareQuote({ ...prepare.quote, lines }, req);
  });
  const apply = vi.spyOn(api, "reviewPrepareApply").mockResolvedValue(decodeApplyResult({
    items: prepare.result.items.filter((item) => item.kind === "outline"),
  }));
  return { list, estimate, apply };
}

describe("MaterialImportPanel", () => {
  beforeEach(() => {
    vi.spyOn(api, "materialScanPaths").mockImplementation(async (paths) => paths);
  });

  afterEach(async () => {
    useTaskDrawerStore.getState().closeDrawer();
    vi.restoreAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("clears a mounted panel's error and shows the result when retried from Tasks", async () => {
    vi.spyOn(api, "taskList").mockResolvedValue([]);
    vi.spyOn(api, "materialScanPaths").mockResolvedValue(["A.pdf"]);
    const submit = vi.spyOn(api, "materialImport")
      .mockRejectedValueOnce(new Error("Original import failed"))
      .mockResolvedValue(SAMPLE_MAT);
    const onComplete = vi.fn();
    renderWithProviders(<>
      <MaterialImportPanel courseId="c1" onBatchComplete={onComplete} />
      <TaskDrawer />
    </>);
    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "A.pdf" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    expect(await screen.findByTestId("import-error")).toHaveTextContent("Original import failed");
    act(() => useTaskDrawerStore.getState().openDrawer());
    const tasks = within(await screen.findByTestId("import-task-list"));
    fireEvent.click(await tasks.findByRole("button", { name: /重试失败文件/ }));
    expect(await screen.findByTestId("import-ready")).toHaveTextContent(SAMPLE_MAT.title);
    expect(screen.queryByTestId("import-error")).toBeNull();
    expect(screen.getByLabelText("文件路径")).toHaveValue("");
    expect(submit).toHaveBeenCalledTimes(2);
    expect(onComplete).toHaveBeenCalledWith([SAMPLE_MAT]);
  });

  it("continues importing after an observer throws or rejects without misreporting a failed file", async () => {
    vi.spyOn(api, "taskList").mockResolvedValue([]);
    vi.spyOn(api, "materialScanPaths").mockResolvedValue(["A.pdf", "B.pdf"]);
    const submit = vi.spyOn(api, "materialImport").mockResolvedValue(SAMPLE_MAT);
    const failure = new Error("Panel failed");
    const completionFailure = new Error("Completion failed");
    const observer = vi.fn(() => { throw failure; });
    const onComplete = vi.fn().mockRejectedValue(completionFailure);
    const logged = vi.spyOn(console, "error").mockImplementation(() => {});
    renderWithProviders(<>
      <MaterialImportPanel courseId="c1" onImported={observer} onBatchComplete={onComplete} />
      <TaskDrawer />
    </>);
    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "A.pdf" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await waitFor(() => expect(onComplete).toHaveBeenCalledTimes(1));
    expect(observer).toHaveBeenCalledTimes(2);
    act(() => useTaskDrawerStore.getState().openDrawer());
    await screen.findByTestId("import-task-list");
    expect(submit).toHaveBeenCalledTimes(2);
    expect(logged).toHaveBeenCalledWith("Material import observer failed", failure);
    expect(logged).toHaveBeenCalledWith("Material import observer failed", completionFailure);
    expect(screen.queryByRole("button", { name: /重试失败文件/ })).toBeNull();
    expect(screen.queryByTestId("import-error")).toBeNull();
  });

  it("keeps the original course and queued files across navigation; retries only failed files from Tasks", async () => {
    let finish!: (m: Material) => void;
    vi.spyOn(api, "taskList").mockResolvedValue([]);
    vi.spyOn(api, "materialScanPaths").mockResolvedValue(["A.pdf", "B.pdf", "C.pdf"]);
    const submit = vi.spyOn(api, "materialImport")
      .mockImplementationOnce(() => new Promise<Material>((resolve) => { finish = resolve; }))
      .mockRejectedValueOnce(new Error("Cannot open B"))
      .mockResolvedValue({ ...SAMPLE_MAT, id: "C" });
    const { rerender } = renderWithProviders(<MaterialImportPanel courseId="c1" />);
    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "A.pdf" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
    rerender(<MaterialImportPanel courseId="c2" />);
    expect(screen.queryByTestId("import-batch-progress")).not.toBeInTheDocument();
    rerender(<MaterialImportPanel courseId="c1" />);
    expect(screen.getByTestId("import-batch-progress")).toHaveTextContent("A.pdf");
    rerender(<TaskDrawer />);
    act(() => useTaskDrawerStore.getState().openDrawer());
    await screen.findByTestId("import-task-list");
    await act(async () => { finish(SAMPLE_MAT); });
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(3));
    fireEvent.click(await screen.findByRole("button", { name: /重试失败文件/ }));
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(4));
    expect(submit.mock.calls.map(([input]) => [input.courseId, input.path])).toEqual([
      ["c1", "A.pdf"], ["c1", "B.pdf"], ["c1", "C.pdf"], ["c1", "B.pdf"],
    ]);
    await waitFor(() => expect(screen.queryByRole("button", { name: /重试失败文件/ })).toBeNull());
  });

  it("displays ImportEvent progress, deduplicated banner, and ready state", async () => {
    let triggerEvents: ((e: ImportEvent) => void) | null = null;
    let resolveImport!: (m: Material) => void;

    vi.spyOn(api, "materialImport").mockImplementation(async (_params, onEvent) => {
      triggerEvents = onEvent;
      return new Promise<Material>((resolve) => {
        resolveImport = resolve;
      });
    });

    renderWithProviders(<MaterialImportPanel courseId="c1" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
      extraRoutes: [<Route key="r" path="/reader/:materialId" element={<div>Reader</div>} />],
    });

    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "C:\\docs\\Slides.pdf" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));

    await waitFor(() => expect(triggerEvents).not.toBeNull());
    act(() => {
      triggerEvents!({ type: "progress", stage: "parsing", done: 3, total: 6 });
    });

    await screen.findByTestId("import-progress");
    expect(screen.getByTestId("import-progress")).toHaveTextContent("50%");

    act(() => {
      triggerEvents!({ type: "deduplicated", materialId: "mat_imported" });
    });
    await screen.findByTestId("import-deduplicated");

    await act(async () => {
      resolveImport(SAMPLE_MAT);
    });
    await waitFor(() => expect(screen.queryByTestId("import-progress")).not.toBeInTheDocument());
  });

  it("serializes different courses and keeps their original destinations while always parsing locally", async () => {
    let finishFirst!: (m: Material) => void;
    vi.spyOn(api, "materialScanPaths").mockImplementation(async (paths) => paths);
    const submit = vi.spyOn(api, "materialImport")
      .mockImplementationOnce(() => new Promise<Material>((resolve) => { finishFirst = resolve; }))
      .mockResolvedValueOnce({ ...SAMPLE_MAT, courseId: "c2", id: "m2" });
    const { rerender } = renderWithProviders(<MaterialImportPanel key="c1" courseId="c1" />);
    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "A.pdf" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(1));
    rerender(<MaterialImportPanel key="c2" courseId="c2" />);
    expect(screen.queryByRole("checkbox")).toBeNull();
    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "B.pdf" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));
    await screen.findByText(/已加入队列/);
    expect(submit).toHaveBeenCalledTimes(1);
    rerender(<div>Another route</div>);
    await act(async () => { finishFirst(SAMPLE_MAT); });
    await waitFor(() => expect(submit).toHaveBeenCalledTimes(2));
    expect(submit.mock.calls.map(([input]) => input)).toEqual([
      { courseId: "c1", path: "A.pdf", enableVision: false },
      { courseId: "c2", path: "B.pdf", enableVision: false },
    ]);
  });

  it("localizes Rust/sidecar 'parse' stage in both zh-CN and en-US", async () => {
    let triggerEvents: ((e: ImportEvent) => void) | null = null;
    let resolveImport!: (m: Material) => void;

    vi.spyOn(api, "materialImport").mockImplementation(async (_params, onEvent) => {
      triggerEvents = onEvent;
      return new Promise<Material>((resolve) => {
        resolveImport = resolve;
      });
    });

    renderWithProviders(<MaterialImportPanel courseId="c1" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "C:\\docs\\Slides.pdf" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));

    await waitFor(() => expect(triggerEvents).not.toBeNull());
    act(() => {
      triggerEvents!({ type: "progress", stage: "parse", done: 1, total: 2 });
    });

    const prog = await screen.findByTestId("import-progress");
    expect(prog).toHaveTextContent("解析文档 (1/2)");

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(screen.getByTestId("import-progress")).toHaveTextContent("Parsing document (1/2)");

    await act(async () => {
      resolveImport(SAMPLE_MAT);
    });
    await waitFor(() => expect(screen.queryByTestId("import-progress")).not.toBeInTheDocument());
  });

  it("localizes ImportEvent::Warning codes in zh-CN and en-US with raw message fallback", async () => {
    let triggerEvents: ((e: ImportEvent) => void) | null = null;
    let resolveImport!: (m: Material) => void;

    vi.spyOn(api, "materialImport").mockImplementation(async (_params, onEvent) => {
      triggerEvents = onEvent;
      return new Promise<Material>((resolve) => {
        resolveImport = resolve;
      });
    });

    renderWithProviders(<MaterialImportPanel courseId="c1" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    fireEvent.change(screen.getByLabelText("文件路径"), { target: { value: "C:\\docs\\Slides.pdf" } });
    fireEvent.click(screen.getByRole("button", { name: "导入" }));

    await waitFor(() => expect(triggerEvents).not.toBeNull());
    act(() => {
      triggerEvents!({
        type: "warning",
        code: "vision_skipped",
        message: "No vision-capable model configured",
      });
      triggerEvents!({
        type: "warning",
        code: "vision_failed",
        message: "Vision enrichment failed for image: timeout",
      });
      triggerEvents!({
        type: "warning",
        code: "custom_warning",
        message: "Custom raw fallback message",
      });
    });

    expect(await screen.findByTestId("import-warning-vision_skipped")).toHaveTextContent(
      "本次导入已跳过图像理解，已降级为 OCR 与提取文本。",
    );
    expect(screen.getByTestId("import-warning-vision_failed")).toHaveTextContent(
      "部分图片图像理解调用失败，已降级为 OCR 与文本内容。",
    );
    expect(screen.getByTestId("import-warning-custom_warning")).toHaveTextContent(
      "Custom raw fallback message",
    );

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    expect(screen.getByTestId("import-warning-vision_skipped")).toHaveTextContent(
      "Vision analysis was skipped; using OCR and extracted text.",
    );
    expect(screen.getByTestId("import-warning-vision_failed")).toHaveTextContent(
      "Vision analysis failed for one or more images; fell back to OCR and text content.",
    );
    expect(screen.getByTestId("import-warning-custom_warning")).toHaveTextContent(
      "Custom raw fallback message",
    );

    await act(async () => {
      resolveImport(SAMPLE_MAT);
    });
  });

  it("defaults enableVision to false and supports picking a local file via native dialog", async () => {
    vi.mocked(open).mockResolvedValueOnce("C:\\docs\\Picked.pdf");
    const importSpy = vi.spyOn(api, "materialImport").mockResolvedValue(SAMPLE_MAT);

    renderWithProviders(<MaterialImportPanel courseId="c1" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    expect(screen.queryByRole("checkbox")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "选择文件" }));

    await waitFor(() => expect(importSpy).toHaveBeenCalledTimes(1));
    expect(importSpy).toHaveBeenCalledWith(
      { path: "C:\\docs\\Picked.pdf", courseId: "c1", enableVision: false },
      expect.any(Function),
    );
  });

  it("avoids nested <label> tags and sequentially imports multi-file Tauri drops using latest props", async () => {
    type DropFn = (ev: { payload: { type: string; paths: string[] } }) => void;
    const captured: { onDrop: DropFn | null } = { onDrop: null };

    const hadTauriInternals = "__TAURI_INTERNALS__" in window;
    (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};

    vi.mocked(tauriWebview.getCurrentWebview).mockReturnValue({
      onDragDropEvent: vi.fn(async (cb: DropFn) => {
        captured.onDrop = cb;
        return () => {};
      }),
    } as unknown as ReturnType<typeof tauriWebview.getCurrentWebview>);

    const importedCalls: Array<{ path: string; courseId?: string | null; enableVision?: boolean }> =
      [];
    vi.spyOn(api, "materialImport").mockImplementation(async (params) => {
      importedCalls.push(params);
      await new Promise((r) => setTimeout(r, 15));
      return {
        ...SAMPLE_MAT,
        id: `mat_${importedCalls.length}`,
        filePath: params.path,
      };
    });

    try {
      const { container, rerender } = renderWithProviders(<MaterialImportPanel courseId="c1" />, {
        route: "/courses/c1",
        path: "/courses/:courseId",
      });

      expect(container.querySelectorAll("label label")).toHaveLength(0);
      await waitFor(() => expect(captured.onDrop).not.toBeNull());

      // Update courseId BEFORE drop to verify zero stale closure
      rerender(<MaterialImportPanel courseId="c2" />);
      expect(screen.queryByRole("checkbox")).toBeNull();

      act(() => {
        captured.onDrop?.({
          payload: {
            type: "drop",
            paths: ["C:\\drop\\first.pdf", "C:\\drop\\second.pdf", "C:\\drop\\third.md"],
          },
        });
      });

      await waitFor(() => expect(importedCalls).toHaveLength(3));
      expect(importedCalls).toEqual([
        { path: "C:\\drop\\first.pdf", courseId: "c2", enableVision: false },
        { path: "C:\\drop\\second.pdf", courseId: "c2", enableVision: false },
        { path: "C:\\drop\\third.md", courseId: "c2", enableVision: false },
      ]);
    } finally {
      if (!hadTauriInternals) {
        delete (window as unknown as Record<string, unknown>).__TAURI_INTERNALS__;
      }
    }
  });

  it("supports multi-select courseware dialog and exposes direct review doc CTA after import", async () => {
    vi.mocked(open).mockResolvedValueOnce([
      "C:\\course\\Lecture01.pptx",
      "C:\\course\\Lecture02.pptx",
    ]);

    const importedPaths: string[] = [];
    vi.spyOn(api, "materialImport").mockImplementation(async (params) => {
      importedPaths.push(params.path);
      return {
        ...SAMPLE_MAT,
        id: `mat_${importedPaths.length}`,
        kind: "pptx",
        title: `Lecture0${importedPaths.length}.pptx`,
        filePath: params.path,
      };
    });

    const onGenerateReviewDoc = vi.fn();
    renderWithProviders(
      <MaterialImportPanel courseId="c1" onGenerateReviewDoc={onGenerateReviewDoc} />,
      {
        route: "/courses/c1",
        path: "/courses/:courseId",
      },
    );

    fireEvent.click(screen.getByRole("button", { name: "选择文件" }));

    await waitFor(() => expect(importedPaths).toHaveLength(2));
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ multiple: true }));

    const cta = await screen.findByTestId("import-review-doc-cta");
    expect(cta).toHaveTextContent("2");
    const studyGroup = screen.getByRole("group", { name: "学习和练习的资料" });
    expect(studyGroup).toContainElement(screen.getByRole("combobox", { name: "学习和练习的资料" }));
    expect(studyGroup).toContainElement(screen.getByTestId("import-study"));
    expect(studyGroup).toContainElement(screen.getByTestId("import-practice"));
    expect(studyGroup).not.toContainElement(screen.getByTestId("import-generate-review-doc-btn"));
    expect(screen.getByTestId("import-outline-open")).toBeEnabled();
    expect(screen.getByTestId("import-study")).toHaveAttribute("href", "/reader/mat_1");
    expect(screen.getByTestId("import-practice")).toHaveAttribute("href", "/courses/c1?tab=practice&materialId=mat_1");
    fireEvent.change(screen.getByRole("combobox", { name: "学习和练习的资料" }), { target: { value: "mat_2" } });
    expect(screen.getByTestId("import-study")).toHaveAttribute("href", "/reader/mat_2");
    expect(screen.getByTestId("import-practice")).toHaveAttribute("href", "/courses/c1?tab=practice&materialId=mat_2");
    expect(onGenerateReviewDoc).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId("import-generate-review-doc-btn"));
    expect(onGenerateReviewDoc).toHaveBeenCalledTimes(1);
    expect(onGenerateReviewDoc.mock.calls[0][1]).toEqual(expect.any(Number));
    expect(onGenerateReviewDoc.mock.calls[0][0].map((m: Material) => m.id)).toEqual([
      "mat_1",
      "mat_2",
    ]);
  });

  it("quotes selected outlines only after opt-in and runs the course batch only after confirmation", async () => {
    const files = [
      ...source,
      ...["ai", "manual"].map((origin) => ({
        ...source[0], materialId: origin, title: origin, chapters: [{ ...source[0].chapters[0], origin }],
      })),
      { materialId: "old", title: "旧版", revision: "", pageCount: 0, pages: [], chapters: [] },
    ];
    const { list, estimate, apply } = mockOutlineImport(files);
    renderWithProviders(<MaterialImportPanel courseId="c1" />);
    fireEvent.click(screen.getByTestId("import-browse-files-btn"));
    const start = await screen.findByTestId("import-outline-open");
    expect(list).not.toHaveBeenCalled();
    expect(estimate).not.toHaveBeenCalled();
    fireEvent.click(start);
    await waitFor(() => expect(screen.getByTestId("outline-confirm")).toBeEnabled());
    expect(list).toHaveBeenCalledWith({ materialIds: files.map((file) => file.materialId) });
    const items = prepare.request.items.map((item) => ({ ...item, pages: [] }));
    expect(estimate).toHaveBeenLastCalledWith({ items });
    expect(screen.getByRole("checkbox", { name: /ai/ })).not.toBeChecked();
    expect(screen.getByRole("checkbox", { name: /manual/ })).not.toBeChecked();
    expect(screen.getByRole("checkbox", { name: /旧版/ })).toBeDisabled();
    expect(screen.getByText(/¥0\.0400/)).toBeInTheDocument();

    const beta = screen.getByRole("checkbox", { name: "数电乙" });
    fireEvent.click(beta);
    expect(screen.getByTestId("outline-confirm")).toBeDisabled();
    await waitFor(() => expect(estimate).toHaveBeenLastCalledWith({ items: [items[0]] }));
    expect(await screen.findByText(/¥0\.0200/)).toBeInTheDocument();
    fireEvent.click(beta);
    await waitFor(() => expect(screen.getByTestId("outline-confirm")).toBeEnabled());
    expect(estimate).toHaveBeenLastCalledWith({ items });
    expect(apply).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId("outline-confirm"));
    expect(await screen.findByTestId("import-outline-done")).toHaveTextContent("数电甲");
    expect(screen.getByTestId("import-outline-skipped")).toHaveTextContent("数电乙");
    expect(apply).toHaveBeenCalledTimes(1);
    expect(apply).toHaveBeenCalledWith(prepare.apply);

    list.mockResolvedValue(decodeSourceList([
      { ...files[0], revision: "a2", chapters: [{ ...files[0].chapters[0], origin: "ai" }] },
      ...files.slice(1),
    ]));
    fireEvent.click(screen.getByTestId("import-outline-open"));
    await waitFor(() => expect(screen.getByRole("checkbox", { name: /数电甲/ })).not.toBeChecked());
    await waitFor(() => expect(estimate).toHaveBeenLastCalledWith({ items: [items[1]] }));
  });

  it("allows explicit reprocessing of an existing outline and rejects unrelated page receipts", async () => {
    const { estimate, apply } = mockOutlineImport([
      { ...source[0], chapters: [{ ...source[0].chapters[0], origin: "manual" }] },
    ]);
    apply.mockResolvedValue(decodeApplyResult(prepare.result));
    renderWithProviders(<MaterialImportPanel courseId={null} />);
    fireEvent.click(screen.getByTestId("import-browse-files-btn"));
    fireEvent.click(await screen.findByTestId("import-outline-open"));
    const existing = await screen.findByRole("checkbox", { name: /数电甲/ });
    expect(existing).not.toBeChecked();
    expect(screen.queryByTestId("outline-confirm")).toBeNull();
    expect(estimate).not.toHaveBeenCalled();
    fireEvent.click(existing);
    await waitFor(() => expect(screen.getByTestId("outline-confirm")).toBeEnabled());
    fireEvent.click(screen.getByTestId("outline-confirm"));
    expect(await screen.findByRole("alert")).toHaveTextContent(i18n.t("errors.review_output_invalid"));
    expect(screen.queryByTestId("import-outline-done")).toBeNull();
  });

  it("supports one-click folder import via materialScanPaths and reports empty folders clearly", async () => {
    vi.mocked(open).mockResolvedValueOnce("C:\\course\\AllSlides");
    const scanSpy = vi
      .spyOn(api, "materialScanPaths")
      .mockResolvedValueOnce([
        "C:\\course\\AllSlides\\Ch1.pptx",
        "C:\\course\\AllSlides\\Ch2.pdf",
      ]);

    const importedPaths: string[] = [];
    vi.spyOn(api, "materialImport").mockImplementation(async (params) => {
      expect(params.enableVision).toBe(false);
      importedPaths.push(params.path);
      return {
        ...SAMPLE_MAT,
        id: `mat_folder_${importedPaths.length}`,
        filePath: params.path,
        title: `File ${importedPaths.length}`,
      };
    });

    renderWithProviders(<MaterialImportPanel courseId="c1" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    fireEvent.click(screen.getByTestId("import-browse-folder-btn"));

    await waitFor(() => expect(importedPaths).toHaveLength(2));
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ directory: true }));
    expect(scanSpy).toHaveBeenCalledWith(["C:\\course\\AllSlides"]);
    expect(importedPaths).toEqual([
      "C:\\course\\AllSlides\\Ch1.pptx",
      "C:\\course\\AllSlides\\Ch2.pdf",
    ]);

    // Empty folder shows helpful error notice
    vi.mocked(open).mockResolvedValueOnce("C:\\course\\EmptyDir");
    scanSpy.mockResolvedValueOnce([]);
    fireEvent.click(screen.getByTestId("import-browse-folder-btn"));
    expect(await screen.findByTestId("import-error")).toHaveTextContent("未找到支持的课本或课件");
  });

  it("supports Quick Clip (Markdown paste and Web URL) and Obsidian Vault incremental sync", async () => {
    const clipCalls: Array<Record<string, unknown>> = [];
    vi.spyOn(api, "materialQuickClip").mockImplementation(async (input) => {
      clipCalls.push(input as unknown as Record<string, unknown>);
      return {
        ...SAMPLE_MAT,
        id: `mat_clip_${clipCalls.length}`,
        kind: "md",
        title: input.title ?? "Clipped Note",
      };
    });
    vi.spyOn(api, "settingsGet").mockResolvedValue({
      uiLang: "zh-CN",
      outputLang: null,
      theme: "system",
      roles: {},
      obsidianVaultPath: "D:\\Vault",
    });
    vi.spyOn(api, "obsidianVaultListNotes").mockResolvedValue([
      {
        relativePath: "Linear.md",
        title: "Linear Algebra",
        sizeBytes: 512,
        modifiedAt: 1700000000000,
        syncedMaterialId: "mat_old",
        needsUpdate: true,
      },
    ]);
    const syncSpy = vi.spyOn(api, "obsidianVaultSyncNotes").mockResolvedValue({
      createdCount: 0,
      updatedCount: 1,
      unchangedCount: 0,
      items: [
        {
          material: { ...SAMPLE_MAT, id: "mat_old", kind: "md", title: "Linear Algebra" },
          sourceRelPath: "Linear.md",
          action: "updated",
          metadata: { frontmatterTags: ["math"], aliases: [], wikilinks: [] },
        },
      ],
      warnings: [],
    });

    renderWithProviders(<MaterialImportPanel courseId="c1" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    // 1. Quick Clip Markdown
    fireEvent.click(screen.getByTestId("import-quick-clip-btn"));
    await screen.findByTestId("quick-clip-modal");
    fireEvent.change(screen.getByTestId("quick-clip-title-input"), {
      target: { value: "Lecture Snippets" },
    });
    fireEvent.change(screen.getByTestId("quick-clip-markdown-input"), {
      target: { value: "# Key Formula\n\n$Ax = \\lambda x$" },
    });
    fireEvent.click(screen.getByTestId("quick-clip-submit-btn"));
    await waitFor(() => expect(clipCalls).toHaveLength(1));
    expect(clipCalls[0]).toEqual({
      title: "Lecture Snippets",
      markdown: "# Key Formula\n\n$Ax = \\lambda x$",
      url: null,
      courseId: "c1",
    });

    // 2. Quick Clip Web URL
    fireEvent.click(screen.getByTestId("import-quick-clip-btn"));
    await screen.findByTestId("quick-clip-modal");
    fireEvent.click(screen.getByTestId("quick-clip-tab-url"));
    fireEvent.change(screen.getByTestId("quick-clip-url-input"), {
      target: { value: "https://example.com/notes" },
    });
    fireEvent.click(screen.getByTestId("quick-clip-submit-btn"));
    await waitFor(() => expect(clipCalls).toHaveLength(2));
    expect(clipCalls[1]).toEqual({
      title: null,
      markdown: null,
      url: "https://example.com/notes",
      courseId: "c1",
    });

    // 3. Obsidian Vault incremental sync modal
    fireEvent.click(screen.getByTestId("import-obsidian-sync-btn"));
    await screen.findByTestId("obsidian-sync-modal");
    await screen.findByTestId("obsidian-sync-note-row");
    fireEvent.click(screen.getByTestId("obsidian-sync-select-updated"));
    fireEvent.click(screen.getByTestId("obsidian-sync-submit-btn"));

    await waitFor(() => expect(syncSpy).toHaveBeenCalledTimes(1));
    expect(syncSpy).toHaveBeenCalledWith({
      vaultPath: "D:\\Vault",
      relativePaths: ["Linear.md"],
      courseId: "c1",
      enableVision: false,
    });
    expect(await screen.findByTestId("obsidian-sync-success")).toBeInTheDocument();
  });

  it("pins ObsidianVaultSyncModal sync requests to effectiveScanPath when draft input diverges and clears selection on new scan", async () => {
    vi.spyOn(api, "settingsGet").mockResolvedValue({
      uiLang: "zh-CN",
      outputLang: null,
      theme: "system",
      roles: {},
      obsidianVaultPath: "D:\\VaultA",
    });
    const listSpy = vi.spyOn(api, "obsidianVaultListNotes").mockImplementation(async (params) => {
      if (params?.vaultPath === "D:\\VaultB") {
        return [
          {
            relativePath: "Topology.md",
            title: "Topology",
            sizeBytes: 256,
            modifiedAt: 1700000001000,
            syncedMaterialId: null,
            needsUpdate: false,
          },
        ];
      }
      return [
        {
          relativePath: "VaultAOnly.md",
          title: "Vault A Note",
          sizeBytes: 512,
          modifiedAt: 1700000000000,
          syncedMaterialId: "mat_a",
          needsUpdate: true,
        },
      ];
    });
    const syncSpy = vi.spyOn(api, "obsidianVaultSyncNotes").mockResolvedValue({
      createdCount: 0,
      updatedCount: 1,
      unchangedCount: 0,
      items: [],
      warnings: [],
    });

    renderWithProviders(<MaterialImportPanel courseId="c1" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    fireEvent.click(screen.getByTestId("import-obsidian-sync-btn"));
    await screen.findByTestId("obsidian-sync-modal");
    await screen.findByTestId("obsidian-sync-note-row");

    // Select note scanned from VaultA, then edit draft input to VaultB WITHOUT clicking Scan
    fireEvent.click(screen.getByTestId("obsidian-sync-select-updated"));
    fireEvent.change(screen.getByTestId("obsidian-sync-vault-input"), {
      target: { value: "D:\\VaultB" },
    });
    fireEvent.click(screen.getByTestId("obsidian-sync-submit-btn"));

    await waitFor(() => expect(syncSpy).toHaveBeenCalledTimes(1));
    // Must submit against the scanned VaultA, never the unscanned draft VaultB
    expect(syncSpy).toHaveBeenCalledWith({
      vaultPath: "D:\\VaultA",
      relativePaths: ["VaultAOnly.md"],
      courseId: "c1",
      enableVision: false,
    });

    // Re-select a VaultA note, then click Scan on VaultB -> selection must clear automatically
    await screen.findByTestId("obsidian-sync-success");
    fireEvent.click(screen.getByTestId("obsidian-sync-select-updated"));
    expect(screen.getByTestId("obsidian-sync-submit-btn")).not.toBeDisabled();

    fireEvent.click(screen.getByTestId("obsidian-sync-scan-btn"));
    await waitFor(() =>
      expect(listSpy).toHaveBeenCalledWith({
        vaultPath: "D:\\VaultB",
        courseId: "c1",
      }),
    );
    expect(screen.getByTestId("obsidian-sync-submit-btn")).toBeDisabled();
  });
});
