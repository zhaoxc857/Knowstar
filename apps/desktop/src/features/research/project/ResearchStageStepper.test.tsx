import { cleanup, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { renderWithProviders } from "@/test/testUtils";
import { ResearchStageStepper } from "./ResearchStageStepper";
import type { ResearchStageMeta } from "./types";

const SAMPLE_STAGES: readonly ResearchStageMeta[] = [
  {
    id: 1,
    num: "1",
    title: "Topic & Literature",
    short: "1. Topic & Literature",
    desc: "Papers & synthesis",
    kpi: "Papers 2 · PDFs 2",
    ctaLabel: "Launch Literature Scout",
    status: "completed",
  },
  {
    id: 2,
    num: "2",
    title: "Direction & Charter",
    short: "2. Direction & Charter",
    desc: "Charter & screening",
    kpi: "Charter Locked",
    ctaLabel: "Launch Design Advisor",
    status: "completed",
  },
  {
    id: 3,
    num: "3",
    title: "Dataset Curation",
    short: "3. Dataset Curation",
    desc: "Dataset specs",
    kpi: "Datasets 0/1 Validated",
    ctaLabel: "Launch Dataset Architect",
    status: "in_progress",
  },
  {
    id: 4,
    num: "4",
    title: "Experiments & Facts",
    short: "4. Experiments & Facts",
    desc: "Experiments & facts",
    kpi: "Observed Facts 0 · Plans 0",
    ctaLabel: "Launch Experiment Analyst",
    status: "pending",
  },
  {
    id: 5,
    num: "5",
    title: "Manuscript & Audit",
    short: "5. Manuscript & Audit",
    desc: "Manuscript drafting",
    kpi: "Verified Claims 0/0",
    ctaLabel: "Run Claim Auditor",
    status: "pending",
  },
];

describe("ResearchStageStepper", () => {
  afterEach(async () => {
    cleanup();
    await i18n.changeLanguage("en-US");
  });

  it("renders 5-stage completion progress indicators and toggles collapsible secondary tabs while preserving all project-tab-* IDs", async () => {
    await i18n.changeLanguage("en-US");
    const onSelectStage = vi.fn();
    const onSelectTab = vi.fn();

    renderWithProviders(
      <ResearchStageStepper
        stages={SAMPLE_STAGES}
        activeStage={1}
        activeTab="papers"
        epistemicMode="exploration"
        epistemicInspectorOpen={false}
        epistemicQuickText=""
        lastEpistemicReport={null}
        isValidatingEpistemic={false}
        onSelectStage={onSelectStage}
        onSelectTab={onSelectTab}
        onSwitchEpistemicMode={vi.fn()}
        onToggleEpistemicInspector={vi.fn()}
        onCloseEpistemicInspector={vi.fn()}
        onEpistemicQuickTextChange={vi.fn()}
        onValidateEpistemic={vi.fn()}
        onLaunchStageAgent={vi.fn()}
      />,
    );

    expect(screen.getByTestId("research-stepper-progress")).toHaveTextContent(
      "Stage Progress: 2 / 5 completed",
    );
    expect(screen.getByTestId("research-stepper-progress")).toHaveTextContent("40%");
    expect(screen.getByTestId("research-stage-1")).toHaveAttribute("data-completed", "true");
    expect(screen.getByTestId("research-stage-2")).toHaveAttribute("data-completed", "true");
    expect(screen.getByTestId("research-stage-3")).toHaveAttribute("data-status", "in_progress");
    expect(screen.getByTestId("research-stage-4")).toHaveAttribute("data-status", "pending");

    // Secondary tabs start collapsed visually, while all 10 project-tab-* buttons stay mounted in DOM
    const secondary = screen.getByTestId("research-stepper-secondary-tabs");
    expect(secondary).toHaveAttribute("data-expanded", "false");
    expect(screen.getByTestId("project-tab-manuscript")).toBeInTheDocument();

    // Toggling expands secondary tabs
    const toggle = screen.getByTestId("research-stepper-toggle-secondary-tabs");
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(secondary).toHaveAttribute("data-expanded", "true");

    // Clicking a secondary tab still dispatches onSelectTab cleanly
    fireEvent.click(screen.getByTestId("project-tab-manuscript"));
    expect(onSelectTab).toHaveBeenCalledWith("manuscript");
  });
});
