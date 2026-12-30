import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BENTO_WIDGET_IDS, UI_STYLE_STORAGE_KEY } from "@/stores/uiStyleStore";
import { HomeWidgetDesktop } from "./HomeWidgetDesktop";
import { HOME_LAYOUT_KEY, readHomeLayout } from "./homeWidgetLayout";

function renderDesktop() {
  return render(
    <HomeWidgetDesktop
      content={{
        hero: <input aria-label="Search" />,
        todayPulse: "Progress", pomodoro: "Timer", modelQuota: "Usage",
        activePipeline: "Jobs", libraryTelemetry: "Library",
        todayTasks: "Tasks", studyPlans: "Plans",
      }}
      label={id => id}
      shortcuts={() => null}
      showCompletion={false}
      dueReviews={null}
    />,
  );
}

const item = (id: string) => screen.getByTestId(`home-widget-${id}`);
const manage = () => fireEvent.click(screen.getByTestId("home-bento-customize-btn"));

describe("Home desktop controls", () => {
  afterEach(() => {
    localStorage.removeItem(HOME_LAYOUT_KEY);
    localStorage.removeItem(UI_STYLE_STORAGE_KEY);
    localStorage.removeItem("knowstar.panel.home.overview");
  });

  it("previews moves, discards cancelled gestures and persists the actual drop and resize", () => {
    const view = renderDesktop();
    expect(screen.queryByTestId("home-widget-move-todayPulse")).toBeNull();
    fireEvent.click(item("edit"));
    const move = item("move-todayPulse");
    move.setPointerCapture = vi.fn();
    const down = { pointerId: 1, button: 0, clientX: 50, clientY: 30 };
    const changed = { ...down, clientX: 114, clientY: 76 };
    fireEvent.pointerDown(move, down);
    fireEvent.pointerMove(move, changed);
    expect(item("todayPulse")).toHaveStyle({ left: "64px", top: "46px" });
    expect(localStorage.getItem(HOME_LAYOUT_KEY)).toBeNull();
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.pointerUp(move, changed);
    expect(item("todayPulse")).toHaveStyle({ left: "0px", top: "0px" });
    expect(localStorage.getItem(HOME_LAYOUT_KEY)).toBeNull();

    fireEvent.pointerDown(move, down);
    fireEvent.pointerUp(move, changed);
    const resize = item("resize-todayPulse");
    const width = parseInt(item("todayPulse").style.width);
    const height = parseInt(item("todayPulse").style.height);
    resize.setPointerCapture = vi.fn();
    fireEvent.pointerDown(resize, down);
    fireEvent.pointerUp(resize, changed);
    fireEvent.keyDown(move, { key: "ArrowDown", shiftKey: true });
    fireEvent.keyDown(resize, { key: "ArrowRight" });
    view.unmount();
    renderDesktop();
    expect(item("todayPulse")).toHaveStyle({
      left: "64px", top: "47px", width: `${width + 64 + 16}px`, height: `${height + 46}px`,
    });
    expect(screen.queryByTestId("home-widget-move-todayPulse")).toBeNull();
  });

  it("remembers individual opacity and visibility, and keeps management accessible when all are off", () => {
    const view = renderDesktop();
    fireEvent.click(item("edit"));
    manage();
    fireEvent.change(item("opacity-studyPlans"), { target: { value: "0" } });
    fireEvent.click(screen.getByRole("button", { name: "整体" }));
    fireEvent.change(item("opacity-studyPlans"), { target: { value: "62" } });
    expect(item("studyPlans").style.getPropertyValue("--widget-background")).toBe("0");
    expect(item("studyPlans").style.getPropertyValue("--widget-opacity")).toBe("0.62");
    expect(item("todayTasks").style.getPropertyValue("--widget-opacity")).toBe("1");
    for (const id of BENTO_WIDGET_IDS) fireEvent.click(item(`toggle-${id}`));
    fireEvent.click(item("edit"));
    expect(screen.getByRole("textbox")).toBeEnabled();
    view.unmount();
    renderDesktop();
    expect(screen.queryByText("Plans")).toBeNull();
    manage();
    fireEvent.click(item("toggle-studyPlans"));
    expect(item("studyPlans").style.getPropertyValue("--widget-opacity")).toBe("0.62");
    expect(item("studyPlans").style.getPropertyValue("--widget-background")).toBe("0");
    fireEvent.click(screen.getByTestId("home-bento-reset-btn"));
    expect(readHomeLayout()).toEqual({ placements: [], opacity: {} });
    for (const id of BENTO_WIDGET_IDS) expect(item(id)).toBeVisible();
  });

  it("preserves an explicitly collapsed overview after entering and leaving edit mode", () => {
    localStorage.setItem("knowstar.panel.home.overview", "0");
    renderDesktop();
    expect(screen.queryByText("Timer")).toBeNull();
    fireEvent.click(item("edit"));
    expect(screen.getByText("Timer")).toBeVisible();
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.queryByText("Timer")).toBeNull();
    expect(localStorage.getItem("knowstar.panel.home.overview")).toBe("0");
  });

  it("auto-arranges without resetting opacity and undoes only the layout change", () => {
    const layout = {
      placements: [{ id: "todayPulse", left: 0.2, top: 300, width: 0.3, height: 80 }],
      opacity: { todayPulse: 25 },
    };
    localStorage.setItem(HOME_LAYOUT_KEY, JSON.stringify(layout));
    renderDesktop();
    expect(item("desktop").parentElement).toHaveClass("isolate");
    fireEvent.click(item("edit"));
    fireEvent.click(screen.getByRole("button", { name: "自动排列" }));
    expect(readHomeLayout()).toEqual({ placements: [], opacity: layout.opacity });
    fireEvent.click(screen.getByRole("button", { name: "撤销移动或缩放" }));
    expect(readHomeLayout()).toEqual(layout);
    expect(item("todayPulse")).toHaveStyle({ top: "300px" });
  });
});
