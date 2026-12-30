import { useRef, useState } from "react";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { api, type SkillView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import { TutorComposer } from "./TutorComposer";

const helper: SkillView = {
  id: "community.study-helper", version: "1", source: "community", stage: "tutor", scope: ["course"],
  name: { "zh-CN": "概念辨析", "en-US": "Compare concepts" },
  description: { "zh-CN": "对比易混淆的概念", "en-US": "Clarify differences" },
  enabled: true, outputType: "document", params: {},
};

function mount(items = [helper], hasModel = true) {
  const send = vi.fn();
  const openModel = vi.fn();
  const coach = vi.fn();
  const list = vi.spyOn(api, "skillList").mockResolvedValue(items);
  function Harness() {
    const field = useRef<HTMLTextAreaElement>(null);
    const [input, setInput] = useState("");
    const [selectedIds, onChange] = useState<string[]>([]);
    const [smart, setSmart] = useState(false);
    return (
      <TutorComposer
        field={field}
        input={input}
        onInput={setInput}
        placeholder="Question"
        skills={{ selectedIds, onChange, scopeKind: "course" }}
        smart={smart}
        onSmartChange={setSmart}
        onModelCommand={openModel}
        onCoach={coach}
        hasModel={hasModel}
        streaming={false}
        submitting={false}
        onSend={() => send(input, selectedIds, smart)}
        onCancel={() => {}}
      />
    );
  }
  renderWithProviders(<Harness />);
  const field = screen.getByRole("textbox");
  const type = (value: string) => fireEvent.change(field, { target: { value } });
  const press = (key: string) => fireEvent.keyDown(field, { key });
  return { field, type, press, send, openModel, list, coach };
}

describe("Tutor slash commands", () => {
  afterEach(() => { vi.restoreAllMocks(); });

  it("completes a study command with Tab, sends arguments with Enter and respects IME", () => {
    const { field, type, press, send } = mount([]);
    type("/qu");
    expect(screen.getByTestId("tutor-command-quiz")).toHaveAttribute("aria-selected", "true");
    press("Tab");
    expect(field).toHaveValue("/quiz ");
    expect(send).not.toHaveBeenCalled();
    type("/quiz 条件概率");
    expect(screen.queryByRole("listbox")).toBeNull();
    fireEvent.keyDown(field, { key: "Enter", isComposing: true });
    expect(send).not.toHaveBeenCalled();
    press("Enter");
    expect(send).toHaveBeenCalledWith("/quiz 条件概率", [], false);
    type("/Hint 第一步\n还差一个条件");
    press("Enter");
    expect(send).toHaveBeenLastCalledWith("/Hint 第一步\n还差一个条件", [], false);
  });

  it("applies one study command to an existing draft, replaces it and removes it losslessly", () => {
    const { field, type, send } = mount([]);
    type("  A → B\n检查第 2 步");
    const plus = screen.getByTestId("tutor-commands-btn");
    fireEvent.click(plus);
    fireEvent.click(screen.getByTestId("tutor-command-check"));
    expect(field).toHaveValue("/check   A → B\n检查第 2 步");
    fireEvent.click(plus);
    fireEvent.click(screen.getByTestId("tutor-command-plan"));
    expect(field).toHaveValue("/plan   A → B\n检查第 2 步");
    fireEvent.click(screen.getByTestId("tutor-study-remove"));
    expect(field).toHaveValue("  A → B\n检查第 2 步");
    expect(send).not.toHaveBeenCalled();
  });

  it("opens a specialist explicitly, preserving the pending draft and never sending a chat", () => {
    const { field, type, press, send, coach } = mount([]);
    type("保留这行\n/teach");
    press("Enter");
    expect(field).toHaveValue("保留这行\n");
    expect(coach).toHaveBeenCalledWith("feynman-examiner");
    expect(send).not.toHaveBeenCalled();
  });

  it("opens commands from the plus button without changing a selected draft or sending it", async () => {
    const { type, field, send, press } = mount();
    type("如何理解虚地？");
    (field as HTMLTextAreaElement).setSelectionRange(4, 6);
    const plus = screen.getByTestId("tutor-commands-btn");
    fireEvent.click(plus);
    expect(plus).toHaveAttribute("aria-expanded", "true");
    expect(field).toHaveFocus();
    fireEvent.click(await screen.findByTestId("tutor-skill-" + helper.id));
    expect(field).toHaveValue("如何理解虚地？");
    expect((field as HTMLTextAreaElement).selectionStart).toBe(4);
    expect((field as HTMLTextAreaElement).selectionEnd).toBe(6);
    expect(plus).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(plus);
    press("Escape");
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(send).not.toHaveBeenCalled();
    expect(screen.getByTestId("tutor-send-btn")).toHaveAccessibleName();
  });

  it("opens the model picker without sending or altering other lines, even before model setup", () => {
    const { field, type, press, openModel, send, list } = mount([], false);
    expect(screen.queryByTestId("smart-skill-toggle")).toBeNull();
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(field).toBeEnabled();
    type("How does a/b work?");
    type("https://example.org");
    type("/usr/local/bin");
    expect(list).not.toHaveBeenCalled();
    type("问题\n/模型");
    expect(screen.getByRole("option", { name: /切换模型/ })).toHaveAttribute("aria-selected", "true");
    press("Enter");
    expect(field).toHaveValue("问题\n");
    expect(openModel).toHaveBeenCalledOnce();
    type("/model");
    fireEvent.click(screen.getByTestId("tutor-command-model"));
    expect(openModel).toHaveBeenCalledTimes(2);
    expect(field).toHaveValue("");
    expect(send).not.toHaveBeenCalled();
  });

  it("supports keyboard navigation, case-insensitive lookup, removable chips and plain Enter", async () => {
    const { type, press, field, send } = mount();
    type("/");
    await screen.findByTestId("tutor-skill-" + helper.id);
    press("ArrowUp");
    expect(screen.getByTestId("tutor-skill-" + helper.id)).toHaveAttribute("aria-selected", "true");
    press("ArrowDown");
    expect(screen.getByTestId("tutor-command-model")).toHaveAttribute("aria-selected", "true");
    press("ArrowDown");
    press("Enter");
    expect(screen.getByTestId("smart-skill-chip")).toBeInTheDocument();
    expect(field).toHaveValue("");
    type("Explain\n /cOnCePtS");
    press("Enter");
    expect(field).toHaveValue("Explain\n");
    expect(field).toHaveFocus();
    expect(send).not.toHaveBeenCalled();
    press("Enter");
    expect(send).toHaveBeenCalledWith("Explain\n", [helper.id], true);
    fireEvent.click(screen.getByTestId("skill-addon-chip-" + helper.id));
    fireEvent.click(screen.getByTestId("smart-skill-chip"));
    press("Enter");
    expect(send).toHaveBeenLastCalledWith("Explain\n", [], false);
  });

  it("keeps IME confirmation and Escape local, and never sends an unmatched command by mistake", () => {
    const { field, type, press, send, openModel } = mount();
    type("/");
    fireEvent.compositionStart(field);
    press("Enter");
    fireEvent.keyDown(field, { key: "Escape", isComposing: true });
    fireEvent.compositionEnd(field);
    fireEvent.keyDown(field, { key: "Enter", keyCode: 229 });
    fireEvent.keyDown(field, { key: "Enter", isComposing: true });
    fireEvent.keyDown(field, { key: "Enter", shiftKey: true });
    expect(openModel).not.toHaveBeenCalled();
    expect(screen.getByRole("listbox")).toBeInTheDocument();
    const escape = vi.fn();
    window.addEventListener("keydown", escape);
    try {
      press("Escape");
      expect(escape).not.toHaveBeenCalled();
      expect(screen.queryByRole("listbox")).toBeNull();
      expect(field).toHaveValue("/");
    } finally {
      window.removeEventListener("keydown", escape);
    }
    type("/unknown");
    press("Enter");
    expect(send).not.toHaveBeenCalled();
    fireEvent.blur(field);
    expect(screen.queryByRole("listbox")).toBeNull();
  });

  it("filters stages and scopes, caps manual selections at four and enables on explicit choice", async () => {
    const inactive = { ...helper, enabled: false };
    const items = [
      inactive,
      ...["two", "three", "four", "five"].map((id) => ({ ...helper, id })),
      { ...helper, id: "excluded.builtin", source: "builtin" },
      { ...helper, id: "excluded.stage", stage: "review" },
      { ...helper, id: "excluded.scope", scope: ["plan"] },
    ];
    const { type, list } = mount(items);
    const enable = vi.spyOn(api, "skillToggle").mockImplementation(async () => {
      list.mockResolvedValue([helper, ...items.slice(1)]);
      return helper;
    });
    type("/");
    const first = await screen.findByTestId("tutor-skill-" + helper.id);
    expect(screen.queryByTestId(/^tutor-skill-excluded/)).toBeNull();
    fireEvent.click(within(first).getByText("启用并选用"));
    expect(await screen.findByTestId("skill-addon-chip-" + helper.id)).toBeVisible();
    expect(enable).toHaveBeenCalledWith(helper.id, true);
    for (const id of ["two", "three", "four"]) {
      type("/");
      fireEvent.click(screen.getByTestId("tutor-skill-" + id));
    }
    type("/");
    expect(screen.queryByTestId("tutor-skill-five")).toBeNull();
    expect(screen.getAllByTestId(/^skill-addon-chip-/)).toHaveLength(4);
    fireEvent.click(screen.getByTestId("tutor-skill-two"));
    expect(screen.getAllByTestId(/^skill-addon-chip-/)).toHaveLength(3);
  });

  it("does not attach a late enable result after the user has changed the draft", async () => {
    const { type, field, list } = mount([{ ...helper, enabled: false }]);
    let finish!: (value: SkillView) => void;
    const toggle = vi.spyOn(api, "skillToggle").mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
    type("/概念");
    fireEvent.click(await screen.findByTestId("tutor-skill-" + helper.id));
    await waitFor(() => expect(toggle).toHaveBeenCalledOnce());
    type("Keep this newer draft");
    list.mockResolvedValue([helper]);
    await act(async () => { finish(helper); });
    expect(field).toHaveValue("Keep this newer draft");
    expect(screen.queryByTestId("skill-addon-chip-" + helper.id)).toBeNull();
  });
});
