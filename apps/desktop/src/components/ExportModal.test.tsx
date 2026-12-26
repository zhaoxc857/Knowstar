import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { save } from "@tauri-apps/plugin-dialog";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import type {
  ArtifactSummary,
  ExportArtifactRequest,
  ExportToolsStatus,
  ObsidianPushRequest,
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
    cleanup();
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

  it("exposes LaTeX + BibTeX (.zip) format with CS venue selector and passes venue & projectId", async () => {
    vi.mocked(save).mockResolvedValue("C:\\exports\\paper_bundle.zip");
    const calls: ExportArtifactRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "export_check_tools") {
        // Pure Rust LaTeX ZIP must stay enabled even when Pandoc & Typst are missing
        return {
          pandocAvailable: false,
          pandocPath: null,
          pandocVersion: null,
          typstAvailable: false,
          typstPath: null,
          typstVersion: null,
          fontsAvailable: false,
          cjkFonts: [],
        } satisfies ExportToolsStatus;
      }
      if (cmd === "export_artifact") {
        const { req } = args as { req: ExportArtifactRequest };
        calls.push(req);
        return {
          outputPath: req.outputPath,
          format: req.format,
          bytesWritten: 8192,
          artifactCount: req.artifactIds.length,
          missingCitations: 0,
          warnings: [],
        };
      }
      return undefined;
    });

    const researchArtifact: ArtifactSummary = {
      ...SAMPLE_ARTIFACT,
      id: "art_research_1",
      stage: "research",
      skillId: "ks.research.literature-review",
      title: "Transformer Literature Review",
    };

    renderWithProviders(
      <ExportModal
        isOpen
        onClose={vi.fn()}
        artifacts={[researchArtifact]}
        projectId="proj_cs_42"
      />,
    );

    await screen.findByTestId("export-tools-status");
    expect(screen.queryByTestId("export-venue-selector")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("export-format-latex_zip"));
    expect(screen.getByTestId("export-venue-selector")).toBeInTheDocument();
    expect(screen.getByTestId("export-venue-neurips")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    expect(screen.getByTestId("export-submit-btn")).not.toBeDisabled();

    // Switch venue to IEEE and export
    fireEvent.click(screen.getByTestId("export-venue-ieee"));
    expect(screen.getByTestId("export-venue-ieee")).toHaveAttribute(
      "aria-pressed",
      "true",
    );
    fireEvent.click(screen.getByTestId("export-submit-btn"));

    await waitFor(() =>
      expect(screen.getByTestId("export-success")).toBeInTheDocument(),
    );

    expect(save).toHaveBeenCalledWith(
      expect.objectContaining({
        filters: [{ name: "LaTeX + BibTeX 压缩包", extensions: ["zip"] }],
        defaultPath: expect.stringMatching(/\.zip$/),
      }),
    );
    expect(calls).toEqual([
      {
        format: "latex_zip",
        artifactIds: ["art_research_1"],
        outputPath: "C:\\exports\\paper_bundle.zip",
        includeCitations: true,
        venue: "ieee",
        projectId: "proj_cs_42",
      },
    ]);
  });

  it("renders localized en-US LaTeX & CS venue options and propagates venue for research PDF export", async () => {
    await i18n.changeLanguage("en-US");
    vi.mocked(save).mockResolvedValue("C:\\exports\\review.pdf");
    const calls: ExportArtifactRequest[] = [];

    mockIPC((cmd, args) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "export_artifact") {
        const { req } = args as { req: ExportArtifactRequest };
        calls.push(req);
        return {
          outputPath: req.outputPath,
          format: req.format,
          bytesWritten: 16384,
          artifactCount: 1,
          missingCitations: 0,
          warnings: [],
        };
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal
        isOpen
        onClose={vi.fn()}
        artifacts={[{ ...SAMPLE_ARTIFACT, stage: "research" }]}
        projectId="proj_acl"
      />,
    );

    await screen.findByText("Pandoc ready");
    expect(screen.getByTestId("export-format-latex_zip")).toHaveTextContent(
      "LaTeX + BibTeX (.zip)",
    );

    fireEvent.click(screen.getByTestId("export-format-pdf"));
    expect(screen.getByTestId("export-venue-selector")).toBeInTheDocument();
    expect(screen.getByTestId("export-venue-acl")).toHaveTextContent("ACL / EMNLP");
    expect(screen.getByTestId("export-venue-iclr")).toHaveTextContent("ICLR");
    expect(screen.getByTestId("export-venue-generic")).toHaveTextContent("Generic");

    fireEvent.click(screen.getByTestId("export-venue-acl"));
    fireEvent.click(screen.getByTestId("export-submit-btn"));

    await waitFor(() =>
      expect(screen.getByTestId("export-success")).toBeInTheDocument(),
    );
    expect(calls).toEqual([
      {
        format: "pdf",
        artifactIds: ["art_1"],
        outputPath: "C:\\exports\\review.pdf",
        includeCitations: true,
        venue: "acl",
        projectId: "proj_acl",
      },
    ]);
  });

  it("displays export warnings and missingCitations details in success state and portals modal to document.body", async () => {
    vi.mocked(save).mockResolvedValue("C:\\exports\\warned.md");
    mockIPC((cmd, args) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "export_artifact") {
        const { req } = args as { req: ExportArtifactRequest };
        return {
          outputPath: req.outputPath,
          format: req.format,
          bytesWritten: 1536,
          artifactCount: 1,
          missingCitations: 3,
          warnings: ["Skipped unresolved figure asset fig2.png"],
        };
      }
      return undefined;
    });

    const { container } = renderWithProviders(
      <div className="overflow-hidden">
        <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />
      </div>,
    );

    await screen.findByText("Pandoc 就绪");
    // Portaled outside the local overflow-hidden container directly into document.body
    expect(container.querySelector('[data-testid="export-modal"]')).toBeNull();
    expect(document.body.querySelector('[data-testid="export-modal"]')).not.toBeNull();

    fireEvent.click(screen.getByTestId("export-submit-btn"));
    const warningsBox = await screen.findByTestId("export-result-warnings");
    expect(warningsBox).toHaveTextContent("3");
    expect(warningsBox).toHaveTextContent("Skipped unresolved figure asset fig2.png");
  });

  it("prefills configured Obsidian Vault and pushes artifacts via obsidian_push_artifacts", async () => {
    const pushCalls: ObsidianPushRequest[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "settings_get") {
        return {
          uiLang: "zh-CN",
          outputLang: null,
          theme: "light",
          roles: {},
          obsidianVaultPath: "D:\\MyObsidianVault",
          obsidianAssetsDir: "assets",
        };
      }
      if (cmd === "obsidian_push_artifacts") {
        const { req } = args as { req: ObsidianPushRequest };
        pushCalls.push(req);
        return {
          vaultPath: req.vaultPath ?? "D:\\MyObsidianVault",
          notePaths: ["D:\\MyObsidianVault\\KnowStar\\Chapter 1- Eigenvalues.md"],
          updatedExistingCount: 0,
          createdCount: 1,
          copiedAssetsCount: 2,
          bytesWritten: 1024,
          warnings: [],
        };
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );

    const vaultInput = await screen.findByTestId("export-obsidian-vault-path");
    await waitFor(() => expect(vaultInput).toHaveValue("D:\\MyObsidianVault"));

    fireEvent.change(screen.getByTestId("export-obsidian-subfolder"), {
      target: { value: "KnowStar" },
    });
    fireEvent.click(screen.getByTestId("export-obsidian-wikilink"));
    fireEvent.click(screen.getByTestId("export-obsidian-push-btn"));

    const successBox = await screen.findByTestId("export-obsidian-success");
    expect(successBox).toHaveTextContent("D:\\MyObsidianVault\\KnowStar\\Chapter 1- Eigenvalues.md");
    expect(pushCalls).toEqual([
      {
        artifactIds: ["art_1"],
        vaultPath: "D:\\MyObsidianVault",
        subfolder: "KnowStar",
        includeCitations: true,
        useWikilinkEmbeds: false,
      },
    ]);
  });

  it("locks close, cancel, format, path, and export controls while obsidianPushArtifacts is pending (R5-01)", async () => {
    const deferred: { resolve: ((value: unknown) => void) | null } = { resolve: null };
    const onClose = vi.fn();

    mockIPC((cmd) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "settings_get") {
        return {
          uiLang: "zh-CN",
          outputLang: null,
          theme: "light",
          roles: {},
          obsidianVaultPath: "D:\\MyObsidianVault",
          obsidianAssetsDir: "assets",
        };
      }
      if (cmd === "obsidian_push_artifacts") {
        return new Promise((resolve) => {
          deferred.resolve = resolve;
        });
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={onClose} artifacts={[SAMPLE_ARTIFACT]} />,
    );

    const vaultInput = await screen.findByTestId("export-obsidian-vault-path");
    await waitFor(() => expect(vaultInput).toHaveValue("D:\\MyObsidianVault"));

    fireEvent.click(screen.getByTestId("export-obsidian-push-btn"));

    await waitFor(() =>
      expect(screen.getByTestId("export-obsidian-push-btn")).toBeDisabled(),
    );

    const closeButtons = screen.getAllByRole("button", { name: "关闭" });
    for (const btn of closeButtons) {
      expect(btn).toBeDisabled();
      fireEvent.click(btn);
    }
    expect(screen.getByTestId("export-cancel-btn")).toBeDisabled();
    expect(screen.getByTestId("export-submit-btn")).toBeDisabled();
    expect(screen.getByTestId("export-format-pdf")).toBeDisabled();
    expect(screen.getByTestId("export-include-citations")).toBeDisabled();
    expect(screen.getByTestId("export-output-path")).toBeDisabled();
    expect(screen.getByTestId("export-browse-btn")).toBeDisabled();

    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.click(screen.getByTestId("export-modal-backdrop"));
    expect(onClose).not.toHaveBeenCalled();

    deferred.resolve?.({
      vaultPath: "D:\\MyObsidianVault",
      notePaths: ["D:\\MyObsidianVault\\Chapter 1- Eigenvalues.md"],
      updatedExistingCount: 0,
      createdCount: 1,
      copiedAssetsCount: 0,
      bytesWritten: 512,
      warnings: [],
    });

    await screen.findByTestId("export-obsidian-success");
    expect(screen.getByTestId("export-cancel-btn")).not.toBeDisabled();
    expect(screen.getByTestId("export-submit-btn")).not.toBeDisabled();
  });

  it("pre-renders Mermaid diagrams and forwards mermaidImages during PDF export", async () => {
    vi.mocked(save).mockResolvedValue("C:\\exports\\paper.pdf");
    const mermaidMod = await import("mermaid");
    const renderSpy = vi.spyOn(mermaidMod.default, "render").mockResolvedValue({
      svg: '<svg viewBox="0 0 180 80"><rect width="180" height="80"/><text x="10" y="40">Diagram</text></svg>',
      diagramType: "flowchart-v2",
    });
    const initSpy = vi.spyOn(mermaidMod.default, "initialize").mockImplementation(() => undefined);

    const origImage = globalThis.Image;
    class FailingImage {
      onerror: (() => void) | null = null;
      onload: (() => void) | null = null;
      set src(_v: string) {
        queueMicrotask(() => this.onerror?.());
      }
    }
    vi.stubGlobal("Image", FailingImage);

    const receivedPayloads: Array<{
      req: ExportArtifactRequest;
      mermaidImages?: Record<string, string>;
    }> = [];

    mockIPC((cmd, args) => {
      if (cmd === "export_check_tools") return ALL_TOOLS_READY;
      if (cmd === "artifact_get") {
        return {
          summary: SAMPLE_ARTIFACT,
          contentMd: "# Notes\n\n```mermaid\nflowchart TD\n  A --> B\n```\n",
          metadataJson: "{}",
          citations: {},
        };
      }
      if (cmd === "export_artifact") {
        const payload = args as {
          req: ExportArtifactRequest;
          mermaidImages?: Record<string, string>;
        };
        receivedPayloads.push(payload);
        return {
          outputPath: payload.req.outputPath,
          format: payload.req.format,
          bytesWritten: 8192,
          artifactCount: 1,
          missingCitations: 0,
          warnings: [],
        };
      }
      return undefined;
    });

    try {
      renderWithProviders(
        <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
      );

      await screen.findByText("Pandoc 就绪");
      fireEvent.click(screen.getByTestId("export-format-pdf"));
      fireEvent.click(screen.getByTestId("export-submit-btn"));

      await waitFor(() =>
        expect(screen.getByTestId("export-success")).toBeInTheDocument(),
      );

      expect(receivedPayloads).toHaveLength(1);
      expect(receivedPayloads[0].req.format).toBe("pdf");
      expect(receivedPayloads[0].mermaidImages).toBeDefined();
      expect(receivedPayloads[0].mermaidImages?.["flowchart TD\n  A --> B"]).toMatch(
        /^data:image\/svg\+xml;base64,/,
      );
    } finally {
      renderSpy.mockRestore();
      initSpy.mockRestore();
      vi.stubGlobal("Image", origImage);
    }
  }, 20_000);

  it("explains a busy export tool in English and forgets the error after recovery", async () => {
    await i18n.changeLanguage("en-US");
    const missingPandoc: ExportToolsStatus = {
      ...ALL_TOOLS_READY,
      pandocAvailable: false,
      pandocPath: null,
      pandocVersion: null,
    };
    let status = missingPandoc;
    mockIPC((cmd) => {
      if (cmd === "export_check_tools") return status;
      if (cmd === "export_download_tools") {
        throw { code: "export_tool_busy", message: "pandoc (os error 5)" };
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );
    fireEvent.click(screen.getByTestId("export-format-pdf"));
    fireEvent.click(await screen.findByTestId("export-download-tools-btn"));
    const alert = await screen.findByTestId("export-download-tools-error");
    expect.soft(alert).toHaveTextContent("Close any programs using the export tools");
    expect.soft(alert).toHaveTextContent("write access");
    expect.soft(alert).not.toHaveTextContent("os error");
    expect(screen.getByTestId("export-retry-download-btn")).toBeEnabled();

    status = ALL_TOOLS_READY;
    fireEvent.click(screen.getByTestId("export-recheck-tools"));
    await waitFor(() => expect(screen.getByTestId("export-submit-btn")).toBeEnabled());
    expect(screen.queryByTestId("export-download-tools-error")).not.toBeInTheDocument();

    status = missingPandoc;
    fireEvent.click(screen.getByTestId("export-recheck-tools"));
    await screen.findByTestId("export-download-tools-btn");
    expect(screen.queryByTestId("export-download-tools-error")).not.toBeInTheDocument();
    expect(screen.queryByTestId("export-retry-download-btn")).not.toBeInTheDocument();
  });

  it("forgets a DOCX download error when Pandoc recovers while Typst is still missing", async () => {
    const pandocOnly: ExportToolsStatus = {
      ...ALL_TOOLS_READY,
      typstAvailable: false,
      typstPath: null,
      typstVersion: null,
    };
    const bothMissing: ExportToolsStatus = {
      ...pandocOnly,
      pandocAvailable: false,
      pandocPath: null,
      pandocVersion: null,
    };
    let status = bothMissing;
    mockIPC((cmd) => {
      if (cmd === "export_check_tools") return status;
      if (cmd === "export_download_tools") {
        throw { code: "export_tool_busy", message: "pandoc (os error 32)" };
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );
    fireEvent.click(screen.getByTestId("export-format-docx"));
    fireEvent.click(await screen.findByTestId("export-download-tools-btn"));
    await screen.findByTestId("export-download-tools-error");

    status = pandocOnly;
    fireEvent.click(screen.getByTestId("export-recheck-tools"));
    await waitFor(() => expect(screen.getByTestId("export-submit-btn")).toBeEnabled());

    // A later change in availability must not resurrect the previous error.
    status = bothMissing;
    fireEvent.click(screen.getByTestId("export-recheck-tools"));
    await screen.findByTestId("export-download-tools-btn");
    expect(screen.queryByTestId("export-download-tools-error")).not.toBeInTheDocument();

    status = pandocOnly;
    fireEvent.click(screen.getByTestId("export-recheck-tools"));
    await waitFor(() => expect(screen.getByTestId("export-submit-btn")).toBeEnabled());
    fireEvent.click(screen.getByTestId("export-format-pdf"));
    expect(screen.getByTestId("export-download-tools-btn")).toHaveTextContent("Typst");
    expect(screen.queryByTestId("export-retry-download-btn")).not.toBeInTheDocument();
  });

  it("supports 1-click export toolchain download with live MB/% progress, cancel, error retry, and auto-enables submit", async () => {
    let status: ExportToolsStatus = {
      pandocAvailable: false,
      pandocPath: null,
      pandocVersion: null,
      typstAvailable: false,
      typstPath: null,
      typstVersion: null,
      fontsAvailable: true,
      cjkFonts: ["Noto Sans SC"],
    };

    const requestedToolsHistory: Array<string[] | null> = [];
    let cancelCalls = 0;
    let attempt = 0;
    let emitProgress:
      | ((ev: {
          tool: string;
          stage: string;
          downloadedBytes: number;
          totalBytes: number | null;
          percent: number;
        }) => void)
      | null = null;
    let finishDownload: (() => void) | null = null;
    let rejectDownload: ((err: unknown) => void) | null = null;

    mockIPC((cmd, args) => {
      if (cmd === "export_check_tools") return status;
      if (cmd === "export_cancel_download") {
        cancelCalls += 1;
        rejectDownload?.({ code: "cancelled", message: "Download cancelled" });
        return true;
      }
      if (cmd === "export_download_tools") {
        attempt += 1;
        const payload = args as {
          tools?: string[] | null;
          force?: boolean;
          onEvent?: {
            onmessage?: (ev: {
              tool: string;
              stage: string;
              downloadedBytes: number;
              totalBytes: number | null;
              percent: number;
            }) => void;
          };
        };
        requestedToolsHistory.push(payload.tools ?? null);
        if (attempt === 1) {
          throw { code: "network", message: "Mirror connection reset" };
        }
        return new Promise((resolve, reject) => {
          emitProgress = (ev) => payload.onEvent?.onmessage?.(ev);
          rejectDownload = reject;
          finishDownload = () => {
            status = {
              pandocAvailable: true,
              pandocPath: "C:\\AppData\\KnowStar\\binaries\\pandoc-x86_64-pc-windows-msvc.exe",
              pandocVersion: "pandoc 3.10.1",
              typstAvailable: true,
              typstPath: "C:\\AppData\\KnowStar\\binaries\\typst-x86_64-pc-windows-msvc.exe",
              typstVersion: "typst 0.15.1",
              fontsAvailable: true,
              cjkFonts: ["Noto Sans SC"],
            };
            resolve(status);
          };
        });
      }
      return undefined;
    });

    renderWithProviders(
      <ExportModal isOpen onClose={vi.fn()} artifacts={[SAMPLE_ARTIFACT]} />,
    );

    await screen.findByText("未检测到 Pandoc（DOCX / PDF 需要）");

    // Switch to DOCX -> CTA specifically requests Pandoc (~42 MB)
    fireEvent.click(screen.getByTestId("export-format-docx"));
    expect(screen.getByTestId("export-tool-missing-banner")).toBeInTheDocument();
    expect(screen.getByTestId("export-download-tools-btn")).toHaveTextContent(
      "一键下载 Pandoc（约 42 MB）",
    );
    expect(screen.getByTestId("export-submit-btn")).toBeDisabled();

    // Switch to PDF -> CTA requests full PDF toolchain (Pandoc + Typst)
    fireEvent.click(screen.getByTestId("export-format-pdf"));
    expect(screen.getByTestId("export-download-tools-btn")).toHaveTextContent(
      "一键下载 PDF 导出组件（约 64 MB）",
    );

    // Attempt 1: network error -> shows error + Retry button
    fireEvent.click(screen.getByTestId("export-download-tools-btn"));
    expect(await screen.findByTestId("export-download-tools-error")).toHaveTextContent(
      "Mirror connection reset",
    );
    expect(requestedToolsHistory[0]).toEqual(["pandoc", "typst"]);

    // Attempt 2: click Retry -> emits progress, then user clicks Cancel
    fireEvent.click(screen.getByTestId("export-retry-download-btn"));
    const progress1 = await screen.findByTestId("export-download-tools-progress");
    expect(progress1).toHaveAttribute("aria-valuenow", "0");

    await waitFor(() => expect(emitProgress).not.toBeNull());
    act(() => {
      emitProgress?.({
        tool: "pandoc",
        stage: "downloading",
        downloadedBytes: 21 * 1024 * 1024,
        totalBytes: 42 * 1024 * 1024,
        percent: 50,
      });
    });
    expect(screen.getByTestId("export-download-tools-progress")).toHaveAttribute(
      "aria-valuenow",
      "50",
    );
    expect(screen.getByTestId("export-tool-missing-banner")).toHaveTextContent(
      "21.0 / 42.0 MB",
    );

    fireEvent.click(screen.getByTestId("export-cancel-download-btn"));
    await waitFor(() => expect(cancelCalls).toBe(1));
    await waitFor(() =>
      expect(screen.getByTestId("export-download-tools-btn")).toBeInTheDocument(),
    );

    // Attempt 3: re-trigger download -> verifying stage -> finishes and auto-enables Export button!
    fireEvent.click(screen.getByTestId("export-download-tools-btn"));
    await screen.findByTestId("export-download-tools-progress");
    act(() => {
      emitProgress?.({
        tool: "typst",
        stage: "verifying",
        downloadedBytes: 22 * 1024 * 1024,
        totalBytes: 22 * 1024 * 1024,
        percent: 100,
      });
    });
    expect(screen.getByTestId("export-tool-missing-banner")).toHaveTextContent(
      "正在校验 SHA-256 并安装 Typst",
    );

    await act(async () => {
      finishDownload?.();
    });

    await waitFor(() =>
      expect(screen.queryByTestId("export-tool-missing-banner")).not.toBeInTheDocument(),
    );
    expect(screen.getByTestId("export-download-tools-success")).toBeInTheDocument();
    expect(screen.getByText("Pandoc 就绪")).toBeInTheDocument();
    expect(screen.getByText("Typst 就绪")).toBeInTheDocument();
    expect(screen.getByTestId("export-submit-btn")).not.toBeDisabled();
  });
});
