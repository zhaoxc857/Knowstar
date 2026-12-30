import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { renderWithProviders } from "@/test/testUtils";
import { WorkspaceAgent } from "./WorkspaceAgent";

afterEach(() => {
  clearMocks();
  vi.unstubAllGlobals();
});

it("keeps keyboard focus within compact context and restores it without swallowing IME input", async () => {
  let resize!: (width: number) => void;
  vi.stubGlobal("ResizeObserver", class {
    constructor(callback: ResizeObserverCallback) {
      resize = width => callback([{ contentRect: { width } } as ResizeObserverEntry], this);
    }
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  mockIPC(cmd => {
    if (cmd === "settings_get") return { uiLang: "zh-CN", theme: "light", roles: {} };
    if (cmd === "course_list") return [];
    if (cmd === "workspace_agent_preferences") return {
      morning: false, evening: false, due: false, exam: false,
      morningHour: 8, eveningHour: 20, quietStart: 22, quietEnd: 7, maxDaily: 3, dailyTokens: 65536,
    };
  });
  renderWithProviders(<WorkspaceAgent context={{ scopeType: "global" }} sessionId={null} onCreated={vi.fn()} />);
  const name = i18n.t("workspaceAgent.context");
  const toggle = screen.getByRole("button", { name });
  expect(screen.getByRole("complementary", { name })).toBeVisible();
  act(() => resize(410));
  expect(toggle).toHaveAttribute("aria-haspopup", "dialog");
  fireEvent.click(toggle);
  const overlay = screen.getByRole("dialog", { name });
  const first = within(overlay).getByRole("button", { name: i18n.t("workspaceAgent.refresh") });
  const summary = within(overlay).getByText(i18n.t("workspaceControl.preferences"));
  expect(first).toHaveFocus();
  fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
  expect(summary).toHaveFocus();
  fireEvent.keyDown(summary, { key: "Tab" });
  expect(first).toHaveFocus();
  fireEvent.click(summary);
  const last = await within(overlay).findByRole("spinbutton", { name: i18n.t("workspaceControl.dailyTokens") });
  fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
  expect(last).toHaveFocus();
  fireEvent.keyDown(last, { key: "Escape", isComposing: true });
  expect(overlay).toBeVisible();
  fireEvent.keyDown(last, { key: "Escape" });
  await waitFor(() => expect(toggle).toHaveFocus());
  expect(overlay).not.toBeInTheDocument();
  act(() => resize(960));
  expect(toggle).not.toHaveAttribute("aria-haspopup");
  const pinned = screen.getByRole("complementary", { name });
  const refresh = within(pinned).getByRole("button", { name: i18n.t("workspaceAgent.refresh") });
  expect(fireEvent.keyDown(refresh, { key: "Tab", shiftKey: true })).toBe(true);
});

it("keeps the jump control beside the context toggle and outside the editable cards", () => {
  mockIPC(cmd => {
    if (cmd === "settings_get") return { uiLang: "zh-CN", theme: "light", roles: {} };
  });
  renderWithProviders(<WorkspaceAgent drawer context={{ scopeType: "global" }} sessionId={null} onCreated={vi.fn()} />);
  const toggle = screen.getByRole("button", { name: i18n.t("workspaceAgent.context") });
  const header = toggle.parentElement!;
  const viewport = header.nextElementSibling!;
  Object.defineProperties(viewport, { scrollHeight: { value: 4000 }, clientHeight: { value: 460 } });
  fireEvent.scroll(viewport);
  const jump = within(header).getByRole("button", { name: i18n.t("tutor.actions.latest") });
  fireEvent.click(jump);
  expect(viewport.scrollTop).toBe(3540);
  expect(jump).not.toBeInTheDocument();
});
