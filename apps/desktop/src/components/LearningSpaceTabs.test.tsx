import { cleanup, fireEvent, screen } from "@testing-library/react";
import { Route, useLocation } from "react-router";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as routerMod from "@/app/router";
import { renderWithProviders } from "@/test/testUtils";
import { LearningSpaceTabs, resolveLearningSpaceTab } from "./LearningSpaceTabs";

function LocationProbe() {
  const loc = useLocation();
  return <div data-testid="learning-space-location">{loc.pathname}</div>;
}

describe("LearningSpaceTabs", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("resolves active Learning Hub tab across nested routes", () => {
    expect(resolveLearningSpaceTab("/courses")).toBe("courses");
    expect(resolveLearningSpaceTab("/courses/c-123")).toBe("courses");
    expect(resolveLearningSpaceTab("/files")).toBe("files");
    expect(resolveLearningSpaceTab("/notes")).toBe("notes");
    expect(resolveLearningSpaceTab("/reader/m-1")).toBe("files");
    expect(resolveLearningSpaceTab("/artifacts/a-1")).toBe("files");
    expect(resolveLearningSpaceTab("/review-studio")).toBe("reviewStudio");
    expect(resolveLearningSpaceTab("/plans")).toBe("plans");
    expect(resolveLearningSpaceTab("/plans/p-1")).toBe("plans");
  });

  it("renders accessible tabs without link-role collisions, preloads routes on hover/focus, and switches routes on click", () => {
    const preloadSpy = vi.spyOn(routerMod, "preloadRouteForPathname").mockResolvedValue();

    renderWithProviders(
      <>
        <LearningSpaceTabs />
        <LocationProbe />
      </>,
      {
        route: "/courses",
        path: "/courses",
        extraRoutes: [
          <Route
            key="files"
            path="/files"
            element={
              <>
                <LearningSpaceTabs />
                <LocationProbe />
              </>
            }
          />,
          <Route
            key="review"
            path="/review-studio"
            element={
              <>
                <LearningSpaceTabs />
                <LocationProbe />
              </>
            }
          />,
          <Route
            key="plans"
            path="/plans"
            element={
              <>
                <LearningSpaceTabs />
                <LocationProbe />
              </>
            }
          />,
        ],
      },
    );

    expect(screen.getByRole("tablist")).toBeInTheDocument();
    expect(screen.getAllByRole("tab")).toHaveLength(5);
    expect(screen.queryAllByRole("link")).toHaveLength(0);

    const coursesTab = screen.getByTestId("learning-space-tab-courses");
    const filesTab = screen.getByTestId("learning-space-tab-files");
    const reviewTab = screen.getByTestId("learning-space-tab-reviewStudio");
    const plansTab = screen.getByTestId("learning-space-tab-plans");

    expect(coursesTab).toHaveAttribute("aria-selected", "true");
    expect(filesTab).toHaveAttribute("aria-selected", "false");

    // Hover & focus trigger lazy route preload
    fireEvent.mouseEnter(filesTab);
    expect(preloadSpy).toHaveBeenCalledWith("/files");

    fireEvent.focus(plansTab);
    expect(preloadSpy).toHaveBeenCalledWith("/plans");

    // Clicking switches route and updates aria-selected
    fireEvent.click(reviewTab);
    expect(screen.getByTestId("learning-space-location")).toHaveTextContent("/review-studio");
    expect(screen.getByTestId("learning-space-tab-reviewStudio")).toHaveAttribute(
      "aria-selected",
      "true",
    );

    fireEvent.click(screen.getByTestId("learning-space-tab-plans"));
    expect(screen.getByTestId("learning-space-location")).toHaveTextContent("/plans");
    expect(screen.getByTestId("learning-space-tab-plans")).toHaveAttribute(
      "aria-selected",
      "true",
    );

    // Keyboard roving focus
    const activePlans = screen.getByTestId("learning-space-tab-plans");
    activePlans.focus();
    fireEvent.keyDown(activePlans, { key: "ArrowRight" });
    expect(document.activeElement).toBe(screen.getByTestId("learning-space-tab-courses"));

    fireEvent.keyDown(screen.getByTestId("learning-space-tab-courses"), { key: "End" });
    expect(document.activeElement).toBe(screen.getByTestId("learning-space-tab-plans"));

    fireEvent.keyDown(screen.getByTestId("learning-space-tab-plans"), { key: "Home" });
    expect(document.activeElement).toBe(screen.getByTestId("learning-space-tab-courses"));
  });
});
