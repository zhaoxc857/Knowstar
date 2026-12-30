import { cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useState } from "react";
import type { ReviewDocGeneratorFormProps } from "@/components/ReviewDocGeneratorForm";
import { api, type Material, type TaskView } from "@/lib/ipc";
import { reviewApi } from "@/lib/reviewIpc";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { renderWithProviders } from "@/test/testUtils";
import type { Draft } from "./agentDraft";
import { AgentTools } from "./AgentTools";

vi.mock("@/components/ReviewDocGeneratorForm", () => ({
  ReviewDocGeneratorForm: ({ materials, scopeKind, scopeId, initialGoalHint, onTaskStarted }: ReviewDocGeneratorFormProps) => (
    <button type="button" onClick={() => onTaskStarted?.({ id: "guide-run-1" } as TaskView)}>
      {scopeKind} {scopeId} {materials.map(m => m.title).join(",")} {initialGoalHint}
    </button>
  ),
}));

const saved = useTaskDrawerStore.getState();
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  useTaskDrawerStore.setState(saved);
});

function Tools({ send }: { send: () => void }) {
  const [value, change] = useState<Draft>({ text: "Focus on proof", editing: null, materialId: "m", courseIds: ["c"],
    front: "", back: "", mistakeId: "" });
  return <AgentTools busy={false} value={value} update={patch => change(current => ({ ...current, ...patch }))}
    selector={{ courseIds: ["c"], materialId: "m" }} onEdit={() => {}} send={send}
    data={{ courses: [{ id: "c", title: "Math", evidence: 1, tasks: 1, plans: 1 }], note: null,
      materials: [], mistakes: [{ id: "err-3", title: "Wrong sign" }], materialRevision: "r" }} />;
}

it("limits the existing study guide generator to the selected ready file, then opens the returned task", async () => {
  const review = vi.spyOn(reviewApi, "reviewStart");
  const send = vi.fn();
  const material = { id: "m", title: "Matrices", courseId: "c", parseStatus: "ready" } as Material;
  vi.spyOn(api, "materialList").mockResolvedValue([
    material, { ...material, id: "other", title: "Out of scope" }, { ...material, parseStatus: "failed", title: "Failed" },
    { ...material, courseId: "otherCourse", title: "Wrong course" },
  ]);
  renderWithProviders(<Tools send={send} />);
  fireEvent.click(screen.getByRole("button", { name: /生成复习讲义|Create study guide/ }));
  const control = await screen.findByRole("button", { name: "material m Matrices Focus on proof" });
  expect(review).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
  expect(useTaskDrawerStore.getState().isOpen).toBe(false);
  fireEvent.click(control);
  expect(useTaskDrawerStore.getState()).toMatchObject({ isOpen: true, selectedTaskId: "guide-run-1" });
});

it.each(["practice", "flashcard"])("only requests a direct %s addition for the explicit button and links an existing mistake", kind => {
  const send = vi.fn();
  renderWithProviders(<Tools send={send} />);
  fireEvent.click(screen.getByTestId("agent-tool-" + kind));
  fireEvent.change(screen.getByRole("combobox"), { target: { value: "err-3" } });
  const [front, back] = screen.getAllByRole("textbox");
  fireEvent.change(front, { target: { value: "Question" } });
  fireEvent.change(back, { target: { value: "Answer" } });
  const expected = { kind, front: "Question", back: "Answer", mistakeId: "err-3" };
  expect(send).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: /生成预览|Preview/ }));
  expect(send).toHaveBeenLastCalledWith(expect.any(String), expected, false);
  fireEvent.click(screen.getByRole("button", { name: /直接新增这一项|Add this item now/ }));
  expect(send).toHaveBeenLastCalledWith(expect.any(String), expected, true);
});
