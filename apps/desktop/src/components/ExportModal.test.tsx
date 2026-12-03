import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { save } from "@tauri-apps/plugin-dialog";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type {
  ArtifactSummary,
  ExportArtifactRequest,
  ExportToolsStatus,
} from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { ExportModal } from "./ExportModal";

const SAMPLE_ARTIFACT: ArtifactSummary = {
  id: "art_1",
  courseId: "c1",
  materialId: null,
  planId: null,
  taskId: "t1",
  skillId: "ks.learn.lecture-notes",
  stage: "learn",
  outputType: "document",
  title: "Chapter 1: Eigenvalues",
  outLang: "zh-CN",
  detailTier: "standard",
  createdAt: 1700000000000,
  updatedAt: 1700000000000,
};

const ALL_TOOLS_READY: ExportToolsStatus = {
  pandocAvailable: true,
  pandocPath: "C:\\Program Files\\Pandoc\\pandoc.exe",
  pandocVersion: "pandoc 3.10.1",
  typstAvailable: true,
  typstPath: "C:\\knowstar\\typst.exe",
  typstVersion: "typst 0.15.1",
  fontsAvailable: true,
  cjkFonts: ["Noto Sans SC"],
};

describe("ExportModal", () => {
  afterEach(async () => {
    clearMocks();
    vi.clearAllMocks();
    await i18n.changeLanguage("zh-CN");
  });

  it("prompts native save dialog on export and displays exported outputPath", async () => {
    vi.mocked(save).mockResolvedValue("C:\\exports\\notes.md");
    const calls: ExportArtifactRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "export_artifact") {
        const { req } = args as { req: ExportArtifactRequest };
        calls.push(req);
        return {
          outputPath: req.outputPath,
          format: req.format,
          bytesWritten: 2048,
          artifactCount: req.artifactIds.length,
          missingCitations: 0,
          warnings: [],
        };
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );

    await screen.findByText("Pandoc 就绪");
    fireEvent.click(screen.getByTestId("export-submit-btn"));

    await waitFor(() =>
      expect(screen.getByTestId("export-success")).toBeInTheDocument(),
    );

    expect(save).toHaveBeenCalledWith(
      expect.objectContaining({
        filters: [{ name: "Markdown 文件", extensions: ["md"] }],
        defaultPath: expect.stringMatching(/\.md$/),
      }),
    );
    expect(calls).toEqual([
      {
        format: "markdown",
        artifactIds: ["art_1"],
        outputPath: "C:\\exports\\notes.md",
        includeCitations: true,
      },
    ]);
    expect(screen.getByTestId("export-success")).toHaveTextContent(
      "C:\\exports\\notes.md",
    );
  });

  it("syncs file extension when switching formats and toggles includeCitations", async () => {
    vi.mocked(save).mockResolvedValue("C:\\exports\\notes.md");
    const calls: ExportArtifactRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "export_artifact") {
        const { req } = args as { req: ExportArtifactRequest };
        calls.push(req);
        return {
          outputPath: req.outputPath,
          format: req.format,
          bytesWritten: 4096,
          artifactCount: 1,
          missingCitations: 0,
          warnings: [],
        };
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );

    await screen.findByText("Pandoc 就绪");
    fireEvent.click(screen.getByTestId("export-browse-btn"));
    await waitFor(() =>
      expect(screen.getByTestId("export-output-path")).toHaveValue(
        "C:\\exports\\notes.md",
      ),
    );

    fireEvent.click(screen.getByTestId("export-format-docx"));
    expect(screen.getByTestId("export-output-path")).toHaveValue(
      "C:\\exports\\notes.docx",
    );

    fireEvent.click(screen.getByTestId("export-include-citations"));
    fireEvent.click(screen.getByTestId("export-submit-btn"));

    await waitFor(() =>
      expect(screen.getByTestId("export-success")).toBeInTheDocument(),
    );
    expect(calls).toEqual([
      {
        format: "docx",
        artifactIds: ["art_1"],
        outputPath: "C:\\exports\\notes.docx",
        includeCitations: false,
      },
    ]);
  });

  it("does not invoke export_artifact when user cancels save dialog", async () => {
    vi.mocked(save).mockResolvedValue(null);
    const exportSpy = vi.fn();

    mockIPC((cmd) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "export_artifact") {
        exportSpy();
        return null;
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );

    await screen.findByText("Pandoc 就绪");
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
    expect(exportSpy).not.toHaveBeenCalled();
    expect(screen.queryByTestId("export-error")).not.toBeInTheDocument();
  });

  it("gates PDF when typst is missing and shows non-blocking font warning when CJK fonts are absent", async () => {
    let status: ExportToolsStatus = {
      pandocAvailable: true,
      pandocPath: "/usr/bin/pandoc",
      pandocVersion: "3.10.1",
      typstAvailable: false,
      typstPath: null,
      typstVersion: null,
      fontsAvailable: false,
      cjkFonts: [],
    };

    mockIPC((cmd) => {
      if (cmd === "export_check_tools") return status;
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );

    await screen.findByText("Pandoc 就绪");
    fireEvent.click(screen.getByTestId("export-format-docx"));
    expect(screen.getByTestId("export-submit-btn")).not.toBeDisabled();

    fireEvent.click(screen.getByTestId("export-format-pdf"));
    expect(screen.getByTestId("export-tool-missing-banner")).toBeInTheDocument();
    expect(screen.getByTestId("export-submit-btn")).toBeDisabled();

    status = {
      ...status,
      typstAvailable: true,
      typstPath: "/usr/bin/typst",
      typstVersion: "0.15.1",
    };
    fireEvent.click(screen.getByTestId("export-recheck-tools"));

    await waitFor(() =>
      expect(screen.getByTestId("export-fonts-warning")).toBeInTheDocument(),
    );
    expect(screen.getByTestId("export-submit-btn")).not.toBeDisabled();
  });

  it("translates export_tool_missing and export_failed errors in zh-CN and en-US", async () => {
    vi.mocked(save).mockResolvedValue("C:\\exports\\out.pdf");

    mockIPC((cmd) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "export_artifact") {
        throw { code: "export_tool_missing", message: "pandoc missing" };
      }
      return undefined;
    });

    const { unmount } = renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );

    await screen.findByText("Pandoc 就绪");
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    const alertZh = await screen.findByTestId("export-error");
    expect(alertZh).toHaveTextContent(
      "缺少导出工具，请先安装或配置 Pandoc / Typst：pandoc missing",
    );
    unmount();

    await i18n.changeLanguage("en-US");
    mockIPC((cmd) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "export_artifact") {
        throw { code: "export_failed", message: "exit code 1" };
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );
    await screen.findByText("Pandoc ready");
    fireEvent.click(screen.getByTestId("export-submit-btn"));
    const alertEn = await screen.findByTestId("export-error");
    expect(alertEn).toHaveTextContent("Export failed: exit code 1");
  });

  it("displays error when save dialog rejects and when export_check_tools fails", async () => {
    vi.mocked(save).mockRejectedValue(new Error("dialog cancelled by OS"));
    const exportSpy = vi.fn();

    mockIPC((cmd) => {
      if (cmd === "export_check_tools") {
        throw { code: "export_failed", message: "probe failed" };
      }
      if (cmd === "export_artifact") {
        exportSpy();
        return null;
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );

    const toolsAlert = await screen.findByTestId("export-tools-error");
    expect(toolsAlert).toHaveTextContent("导出失败：probe failed");

    fireEvent.click(screen.getByTestId("export-browse-btn"));
    const browseErr = await screen.findByTestId("export-error");
    expect(browseErr).toHaveTextContent("dialog cancelled by OS");

    fireEvent.click(screen.getByTestId("export-submit-btn"));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(2));
    expect(screen.getByTestId("export-error")).toHaveTextContent(
      "dialog cancelled by OS",
    );
    expect(exportSpy).not.toHaveBeenCalled();
  });
});
