import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import * as tauriWebview from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: vi.fn(),
}));
import { Route } from "react-router";
import i18n from "@/i18n";
import { api, type ImportEvent, type Material } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { MaterialImportPanel } from "./MaterialImportPanel";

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

describe("MaterialImportPanel", () => {
  afterEach(async () => {
    vi.restoreAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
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

    const visionCheckbox = screen.getByRole("checkbox");
    expect(visionCheckbox).not.toBeChecked();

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

      // Update courseId and toggle enableVision BEFORE drop to verify zero stale closure
      rerender(<MaterialImportPanel courseId="c2" />);
      fireEvent.click(screen.getByRole("checkbox"));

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
        { path: "C:\\drop\\first.pdf", courseId: "c2", enableVision: true },
        { path: "C:\\drop\\second.pdf", courseId: "c2", enableVision: true },
        { path: "C:\\drop\\third.md", courseId: "c2", enableVision: true },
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

    fireEvent.click(screen.getByTestId("import-generate-review-doc-btn"));
    expect(onGenerateReviewDoc).toHaveBeenCalledTimes(1);
    expect(onGenerateReviewDoc.mock.calls[0][0].map((m: Material) => m.id)).toEqual([
      "mat_1",
      "mat_2",
    ]);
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
});
