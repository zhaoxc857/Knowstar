import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, screen, waitFor } from "@testing-library/react";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { afterEach, describe, expect, it } from "vitest";
import i18n from "@/i18n";
import type { ArtifactDetail, TaskDetailView } from "@/lib/ipc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { renderWithProviders } from "@/test/testUtils";
import { GuideInspector } from "./GuideInspector";

const source = {
  materialId: "mat-a", materialTitle: "Textbook", chunkId: "real-1", sectionTitle: "Chapter",
  sectionId: "s1", pageStart: 6, pageEnd: 6, snippet: "Evidence one", bboxJson: null,
};
const metadata = {
  guideCanRewrite: true,
  guideCoverage: [
    { id: "c1", title: "Matrices", source, cited: true },
    { id: "c2", title: "Eigenvalues", source: { ...source, chunkId: "real-2", snippet: "Evidence two" }, cited: false },
    { id: "c3", title: "Rank", source: null, cited: false },
  ],
};
const guide: ArtifactDetail = {
  summary: {
    id: "original", taskId: "task-a", skillId: "ks.review.study-guide", planId: null,
    courseId: "course", materialId: "mat-a", stage: "review", outputType: "document",
    title: "Algebra", outLang: "zh-CN", detailTier: "deep", createdAt: 1, updatedAt: 2,
  },
  sectionIds: ["s1"], contentMd: "## Matrices", citations: { "real-1": source }, metadataJson: JSON.stringify(metadata),
};
const detail: TaskDetailView = {
  task: {
    id: "task-a", kind: "skill", skillId: guide.summary.skillId, scopeKind: "material", scopeId: "mat-a",
    title: "Algebra", status: "completed", totalSteps: 9, completedSteps: 9, progressPct: 100,
    actualPromptTokens: 120, actualCompletionTokens: 60, actualCostCny: 0.01,
    errorCode: null, errorMessage: null, artifactId: "original", createdAt: 1, updatedAt: 2,
  },
  steps: [],
  guideUnits: [
    { index: 0, title: "First", materialTitle: "Textbook", contentMd: "First unit text" },
    { index: 1, title: "Second", materialTitle: "Textbook", contentMd: "Second unit text" },
  ],
};

describe("GuideInspector", () => {
  afterEach(async () => {
    cleanup();
    clearMocks();
    useTaskDrawerStore.setState({ isOpen: false, selectedTaskId: null });
    await i18n.changeLanguage("zh-CN");
  });

  it("shows actual source links and gaps, without loading tasks or invoking a model", async () => {
    await i18n.changeLanguage("en-US");
    const commands: string[] = [];
    mockIPC((cmd) => { commands.push(cmd); });
    renderWithProviders(<GuideInspector artifact={guide} />);
    fireEvent.click(screen.getByRole("button", { name: /Source coverage/ }));
    expect(screen.getByText("1/3")).toBeInTheDocument();
    expect(screen.getByText("Evidence one")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Source not cited/ }));
    expect(screen.queryByText("Matrices")).not.toBeInTheDocument();
    expect(screen.getByText("Evidence two")).toBeInTheDocument();
    expect(screen.getByRole("link")).toHaveAttribute("href", "/reader/mat-a?page=6&chunkId=real-2");
    fireEvent.click(screen.getByRole("button", { name: /No linked source/ }));
    expect(screen.getByText("Rank")).toBeInTheDocument();
    expect(screen.queryByRole("link")).not.toBeInTheDocument();
    expect(commands).toEqual([]);
  });

  it("quotes only after selecting a unit and starts only after explicit confirmation", async () => {
    await i18n.changeLanguage("zh-CN");
    const quotes: unknown[] = [];
    const starts: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "task_get") return detail;
      const { req } = args as { req: unknown };
      if (cmd === "skill_estimate_cost") {
        quotes.push(req);
        return { estimatedCostCny: 0.012, currency: "CNY", isDeepseekPricing: true, modelUsed: "test-model" };
      }
      if (cmd === "task_start_skill") {
        starts.push(req);
        return { ...detail.task, id: "revision", status: "running", artifactId: null };
      }
      return undefined;
    });
    renderWithProviders(<GuideInspector artifact={guide} />);
    fireEvent.click(screen.getByRole("button", { name: "讲义单元" }));
    fireEvent.click(await screen.findByRole("button", { name: /2\. Second/ }));
    expect(await screen.findByText("Second unit text", {}, { timeout: 5000 })).toBeInTheDocument();
    expect(quotes).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: "重写 Second" }));
    const dialog = await screen.findByRole("dialog");
    expect(dialog).toHaveTextContent(/所有单元.*总览.*原讲义.*预估费用 ¥0\.01/);
    expect(dialog).not.toHaveTextContent(/test-model|tokens|0\.012/i);
    fireEvent.click(screen.getByTestId("confirm-modal-cancel"));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(starts).toHaveLength(0);
    fireEvent.click(screen.getByRole("button", { name: "重写 Second" }));
    fireEvent.click(await screen.findByRole("button", { name: "生成修订版" }));
    await waitFor(() => {
      expect(screen.queryByRole("alert")?.textContent).toBeUndefined();
      expect(starts).toHaveLength(1);
      expect(useTaskDrawerStore.getState().selectedTaskId).toBe("revision");
    });
    const expected = { scopeKind: "material", scopeId: "mat-a", skillId: "ks.review.study-guide",
      rewriteGuideUnit: { artifactId: "original", unitIndex: 1 } };
    expect(quotes).toEqual([expected, expected]);
    expect(starts).toEqual([expected]);
  });

  it("reuses only the confirmed unit quote after cancelling an earlier one", async () => {
    const starts: unknown[] = [];
    let count = 0;
    mockIPC((cmd, args) => {
      if (cmd === "task_get") return detail;
      if (cmd === "skill_estimate_cost") return {
        chapterQuoteId: "rewrite-" + ++count,
        estimatedCostCny: 0.07, currency: "CNY", isDeepseekPricing: true,
      };
      if (cmd === "task_start_skill") {
        starts.push((args as { req: unknown }).req);
        return { ...detail.task, id: "revision", status: "running", artifactId: null };
      }
    });
    renderWithProviders(<GuideInspector artifact={guide} />);
    fireEvent.click(screen.getByRole("button", { name: "讲义单元" }));
    fireEvent.click(await screen.findByRole("button", { name: /2\. Second/ }));
    fireEvent.click(screen.getByRole("button", { name: "重写 Second" }));
    fireEvent.click(await screen.findByTestId("confirm-modal-cancel"));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(starts).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "重写 Second" }));
    fireEvent.click(await screen.findByRole("button", { name: "生成修订版" }));
    await waitFor(() => expect(starts).toHaveLength(1));
    expect(starts[0]).toMatchObject({
      chapterQuoteId: "rewrite-2", rewriteGuideUnit: { artifactId: "original", unitIndex: 1 },
    });
  });

  it("keeps failed rewrite quotes private and does not start a paid task", async () => {
    const starts: string[] = [];
    mockIPC((cmd) => {
      if (cmd === "task_get") return detail;
      if (cmd === "skill_estimate_cost") throw new Error("test-model · 2500 tokens · ¥0.012");
      if (cmd === "task_start_skill") starts.push(cmd);
    });
    renderWithProviders(<GuideInspector artifact={guide} />);
    fireEvent.click(screen.getByRole("button", { name: "讲义单元" }));
    fireEvent.click(await screen.findByRole("button", { name: /2\. Second/ }));
    fireEvent.click(screen.getByRole("button", { name: "重写 Second" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("暂无法估价，请重试");
    expect(document.body).not.toHaveTextContent(/test-model|2500|tokens|0\.012/i);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(starts).toHaveLength(0);
  });

  it("drops a pending unit approval when another workspace replaces the saved guide", async () => {
    let client!: QueryClient;
    const starts: string[] = [];
    function Inspector() {
      client = useQueryClient();
      return <GuideInspector artifact={guide} />;
    }
    mockIPC((cmd) => {
      if (cmd === "task_get") return detail;
      if (cmd === "skill_estimate_cost") return {
        chapterQuoteId: "old-workspace",
        estimatedCostCny: 0.03, currency: "CNY", isDeepseekPricing: true,
      };
      if (cmd === "task_start_skill") starts.push(cmd);
    });
    renderWithProviders(<Inspector />);
    fireEvent.click(screen.getByRole("button", { name: "讲义单元" }));
    fireEvent.click(await screen.findByRole("button", { name: "重写 Second" }));
    await screen.findByRole("dialog");
    act(() => materialImportQueue(client).workspace.setState({ generation: 1 }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(starts).toEqual([]);
  });

  it("falls back to read-only when the original checkpoints are unavailable", () => {
    renderWithProviders(<GuideInspector artifact={{ ...guide, metadataJson: "{}" }} />);
    expect(screen.getByText(/仍可阅读/)).toBeInTheDocument();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });
});
