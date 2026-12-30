import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { usePanelOpen } from "./usePanelOpen";

describe("usePanelOpen", () => {
  afterEach(() => {
    vi.restoreAllMocks();
    localStorage.removeItem("knowstar.panel.outline");
    localStorage.removeItem("knowstar.panel.search");
  });

  it("remembers manual choices independently across remounts and ignores temporary reveals", () => {
    const usePanels = () => ({ outline: usePanelOpen("outline", true), search: usePanelOpen("search") });
    const page = renderHook(usePanels);
    act(() => {
      page.result.current.outline[1](false);
      page.result.current.search[1](true);
    });
    act(() => page.result.current.outline[1](true, false));
    expect(page.result.current.outline[0]).toBe(true);
    page.unmount();
    const restored = renderHook(usePanels);
    expect(restored.result.current.outline[0]).toBe(false);
    expect(restored.result.current.search[0]).toBe(true);
  });

  it("still toggles when the WebView blocks storage", () => {
    const blocked = () => { throw new Error("storage disabled"); };
    vi.spyOn(Storage.prototype, "getItem").mockImplementation(blocked);
    vi.spyOn(Storage.prototype, "setItem").mockImplementation(blocked);
    const page = renderHook(() => usePanelOpen("outline", true));
    expect(page.result.current[0]).toBe(true);
    act(() => page.result.current[1](false));
    expect(page.result.current[0]).toBe(false);
  });
});
