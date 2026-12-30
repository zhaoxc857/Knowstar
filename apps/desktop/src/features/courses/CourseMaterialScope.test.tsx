import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { useLocation } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import type { Material } from "@/lib/ipc";
import { useTutorDrawerStore } from "@/stores/tutorDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import { CourseDetailPage } from "./CourseDetailPage";

function LocationProbe() {
  return <output data-testid="url">{useLocation().search}</output>;
}

function setup(search = "") {
  const calls: Array<{ cmd: string; args: Record<string, unknown> }> = [];
  let materials: Material[] = ["a", "b", "c"].map((id, i) => ({
    id, title: "讲义", kind: "pdf", courseId: "course", filePath: id + ".pdf",
    pageCount: 12, createdAt: 100 + i, updatedAt: 100 + i,
    parseStatus: i === 2 ? "failed" : "ready", lang: null, sha256: id,
    visionSkippedReason: null, visionUsed: false, warnings: [],
  }));
  mockIPC((cmd, payload) => {
    const args = payload as Record<string, unknown>;
    calls.push({ cmd, args });
    if (cmd === "course_list") return [{ id: "course", title: "物理", isImplicit: false }];
    if (cmd === "material_list") return materials;
    if (cmd === "material_rename") {
      materials = materials.map((m) => m.id === args.materialId ? { ...m, title: String(args.title) } : m);
      return materials.find((m) => m.id === args.materialId);
    }
    if (cmd === "preview_prereq_check") return { overallStatus: "no_kp_data", items: [] };
    if (cmd === "knowledge_graph_get") return { nodes: [], edges: [] };
    return [];
  });
  renderWithProviders(<><CourseDetailPage /><LocationProbe /></>, {
    route: "/courses/course" + search, path: "/courses/:courseId",
  });
  return calls;
}

describe("Course file study", () => {
  afterEach(() => {
    clearMocks();
    useTutorDrawerStore.getState().closeTutor();
  });

  it("renames just the chosen copy, validates drafts and refreshes the list", async () => {
    const calls = setup();
    const card = within(await screen.findByTestId("material-card-b"));
    fireEvent.click(card.getByRole("button", { name: /重命名/ }));
    const input = card.getByRole("textbox", { name: "资料名称" });
    expect(input).toHaveValue("讲义");
    fireEvent.change(input, { target: { value: "  " } });
    const save = card.getByRole("button", { name: "保存" });
    expect(save).toBeDisabled();
    fireEvent.change(input, { target: { value: "名".repeat(201) } });
    expect(save).toBeDisabled();
    fireEvent.change(input, { target: { value: "  电磁学讲义  " } });
    fireEvent.click(save);
    expect(await card.findByText("电磁学讲义")).toBeInTheDocument();
    expect(within(screen.getByTestId("material-card-a")).getByText("讲义")).toBeInTheDocument();
    expect(calls.filter(({ cmd }) => cmd === "material_rename").map(({ args }) => args))
      .toEqual([{ materialId: "b", title: "电磁学讲义" }]);
  });

  it("keeps the same file across stages, switches within a stage, then restores course mode", async () => {
    const calls = setup();
    fireEvent.click(within(await screen.findByTestId("material-card-b")).getByRole("button", { name: "单文件学习" }));
    const selector = await screen.findByRole("combobox", { name: "学习范围" });
    expect(selector).toHaveValue("b");
    const options = within(selector).getAllByRole("option");
    expect(options[1].textContent).not.toEqual(options[2].textContent);
    expect(options[3]).toBeDisabled();
    expect(await screen.findByTestId("preview-panel")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("course-ask-tutor-btn"));
    expect(useTutorDrawerStore.getState().context).toMatchObject({ scopeType: "material", scopeId: "b" });
    for (const [tab, command] of [
      ["generate", "material_get"], ["knowledgePoints", "knowledge_points_list"],
      ["artifacts", "artifacts_list"], ["practice", "questions_list"],
      ["mistakes", "mistakes_list"], ["review", "review_due_cards"],
    ]) {
      const start = calls.length;
      fireEvent.click(screen.getByTestId("course-tab-" + tab));
      expect(screen.getByRole("combobox", { name: "学习范围" })).toHaveValue("b");
      if (tab === "generate") {
        const customize = await screen.findByTestId("chapters-mode-custom");
        expect(calls.slice(start).some(({ cmd }) => cmd === "material_get")).toBe(false);
        fireEvent.click(customize);
        await waitFor(() => expect(calls.slice(start).filter(({ cmd }) => cmd === "material_get"))
          .toEqual([{ cmd: "material_get", args: { id: "b" } }]));
      } else {
        await waitFor(() => expect(calls.slice(start)).toContainEqual({
          cmd: command, args: expect.objectContaining({ materialId: "b" }),
        }));
      }
    }
    fireEvent.change(selector, { target: { value: "a" } });
    await waitFor(() => expect(calls).toContainEqual({
      cmd: "review_due_cards", args: expect.objectContaining({ materialId: "a" }),
    }));
    fireEvent.change(selector, { target: { value: "" } });
    expect(screen.getByTestId("url")).toHaveTextContent("?tab=review");
    expect(screen.getByTestId("url")).not.toHaveTextContent("materialId");
  });

  it("blocks stale links instead of silently studying the whole course", async () => {
    const calls = setup("?tab=practice&materialId=removed");
    expect(await screen.findByText(/资料已移出课程或尚未就绪/)).toBeInTheDocument();
    expect(calls.some(({ cmd }) => cmd === "questions_list")).toBe(false);
  });

  it("rejects another file's question ID and clears dependent filters on a file switch", async () => {
    const calls = setup("?tab=practice&materialId=b&source=variant&questionId=other&kpId=old");
    const selector = await screen.findByRole("combobox", { name: "学习范围" });
    await waitFor(() => expect(calls.some(({ cmd }) => cmd === "questions_list")).toBe(true));
    fireEvent.change(selector, { target: { value: "a" } });
    expect(screen.getByTestId("url").textContent).toBe("?tab=practice&materialId=a");
    expect(calls.some(({ cmd }) => cmd === "question_get")).toBe(false);
  });
});
