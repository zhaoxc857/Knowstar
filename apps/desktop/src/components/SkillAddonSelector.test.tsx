import { useState } from "react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { isSafeGitHubUrl, openExternalGitHubUrl } from "@/lib/external";
import type { SkillAttribution, SkillView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";
import {
  formatSkillStars,
  MAX_ADDON_SKILLS,
  SkillAddonSelector,
  type AddonStage,
} from "./SkillAddonSelector";

function makeAttribution(overrides: Partial<SkillAttribution> = {}): SkillAttribution {
  return {
    repo: "obsidianmd/obsidian-skills",
    repoUrl: "https://github.com/obsidianmd/obsidian-skills",
    url: "https://github.com/obsidianmd/obsidian-skills/blob/9c9560a870fd490b0e1a847f2c8401a50e2d931d/plugins/obsidian/skills/obsidian-markdown/SKILL.md",
    stars: 56284,
    starsVerifiedAt: "2026-12-05",
    license: "MIT",
    author: "Obsidian",
    commitSha: "9c9560a870fd490b0e1a847f2c8401a50e2d931d",
    category: "notes",
    path: "plugins/obsidian/skills/obsidian-markdown/SKILL.md",
    adaptedNote: "Pure prompt mode inside KnowStar.",
    ...overrides,
  };
}

function makeSkill(overrides: Partial<SkillView> & { id: string }): SkillView {
  return {
    version: "1.0.0",
    source: "community",
    stage: "any",
    scope: ["course", "plan", "material", "section"],
    name: { "zh-CN": overrides.id, "en-US": overrides.id },
    description: { "zh-CN": `描述 ${overrides.id}`, "en-US": `Desc ${overrides.id}` },
    params: {},
    enabled: true,
    outputType: "document",
    attribution: makeAttribution(),
    ...overrides,
  };
}

function SelectorHarness({
  stage = "learn",
  scopeKind = "course",
  excludeSkillId = null,
  initialSelected = [],
  compact = false,
  onChangeSpy,
}: {
  stage?: AddonStage;
  scopeKind?: "course" | "plan" | "material";
  excludeSkillId?: string | null;
  initialSelected?: string[];
  compact?: boolean;
  onChangeSpy?: (ids: string[]) => void;
}) {
  const [selectedIds, setSelectedIds] = useState<string[]>(initialSelected);
  return (
    <div>
      <div data-testid="selected-ids-readout">{selectedIds.join(",")}</div>
      <SkillAddonSelector
        stage={stage}
        scopeKind={scopeKind}
        excludeSkillId={excludeSkillId}
        selectedIds={selectedIds}
        compact={compact}
        onChange={(next) => {
          setSelectedIds(next);
          onChangeSpy?.(next);
        }}
      />
    </div>
  );
}

describe("formatSkillStars", () => {
  it("formats star counts cleanly across magnitudes", () => {
    expect(formatSkillStars(56284)).toBe("56.3k");
    expect(formatSkillStars(204489)).toBe("204.5k");
    expect(formatSkillStars(332962)).toBe("333.0k");
    expect(formatSkillStars(842)).toBe("842");
    expect(formatSkillStars(1_250_000)).toBe("1.3M");
  });
});

describe("external GitHub URL helper", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
  });

  it("allows only https://github.com/ URLs", () => {
    expect(isSafeGitHubUrl("https://github.com/obsidianmd/obsidian-skills")).toBe(true);
    expect(isSafeGitHubUrl("http://github.com/obsidianmd/obsidian-skills")).toBe(false);
    expect(isSafeGitHubUrl("https://github.com.evil.com/a/b")).toBe(false);
    expect(isSafeGitHubUrl("https://evil.com/github.com")).toBe(false);
    expect(isSafeGitHubUrl("https://evil.example/https://github.com/a/b")).toBe(false);
    expect(isSafeGitHubUrl("javascript:alert(1)")).toBe(false);
    expect(isSafeGitHubUrl("")).toBe(false);
    expect(isSafeGitHubUrl(null)).toBe(false);
  });

  it("invokes plugin:opener|open_url and falls back to safe anchor on rejection", async () => {
    const opened: string[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "plugin:opener|open_url") {
        opened.push(String((args as { url: string }).url));
        return undefined;
      }
      return undefined;
    });

    const ok = await openExternalGitHubUrl("https://github.com/blader/humanizer");
    expect(ok).toBe(true);
    expect(opened).toEqual(["https://github.com/blader/humanizer"]);

    const rejected = await openExternalGitHubUrl("https://gitlab.com/foo/bar");
    expect(rejected).toBe(false);

    mockIPC((cmd) => {
      if (cmd === "plugin:opener|open_url") {
        throw new Error("no tauri runtime");
      }
      return undefined;
    });

    const clickSpy = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
    const fallbackOk = await openExternalGitHubUrl("https://github.com/anthropics/skills");
    expect(fallbackOk).toBe(true);
    expect(clickSpy).toHaveBeenCalledTimes(1);
  });
});

describe("SkillAddonSelector", () => {
  afterEach(() => {
    clearMocks();
    vi.restoreAllMocks();
  });

  it("returns null when only builtin skills exist or skill_list returns undefined", async () => {
    mockIPC((cmd) => {
      if (cmd === "skill_list") {
        return [
          makeSkill({
            id: "ks.learn.lecture-notes",
            source: "builtin",
            stage: "learn",
            attribution: null,
          }),
        ];
      }
      return undefined;
    });

    const { unmount } = renderWithProviders(<SelectorHarness />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    await waitFor(() => {
      expect(screen.queryByTestId("skill-addon-selector")).not.toBeInTheDocument();
    });
    unmount();

    mockIPC(() => undefined);
    renderWithProviders(<SelectorHarness />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });
    await waitFor(() => {
      expect(screen.queryByTestId("skill-addon-selector")).not.toBeInTheDocument();
    });
  });

  it("toggles enabled chips up to MAX_ADDON_SKILLS (4) and disables extra unselected chips", async () => {
    const skills = [1, 2, 3, 4, 5].map((i) =>
      makeSkill({
        id: `community.skill-${i}`,
        name: { "zh-CN": `技能 ${i}`, "en-US": `Skill ${i}` },
        attribution: makeAttribution({ stars: i * 10_000 }),
      }),
    );

    mockIPC((cmd) => (cmd === "skill_list" ? skills : undefined));

    renderWithProviders(<SelectorHarness />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    for (let i = 1; i <= MAX_ADDON_SKILLS; i += 1) {
      const chip = await screen.findByTestId(`skill-addon-chip-community.skill-${i}`);
      expect(chip).toHaveAttribute("aria-pressed", "false");
      fireEvent.click(chip);
      expect(chip).toHaveAttribute("aria-pressed", "true");
    }

    const fifth = screen.getByTestId("skill-addon-chip-community.skill-5");
    expect(fifth).toBeDisabled();
    fireEvent.click(fifth);
    expect(screen.getByTestId("selected-ids-readout").textContent).toBe(
      "community.skill-1,community.skill-2,community.skill-3,community.skill-4",
    );

    // Deselecting frees a slot
    fireEvent.click(screen.getByTestId("skill-addon-chip-community.skill-2"));
    expect(fifth).not.toBeDisabled();
    fireEvent.click(fifth);
    expect(screen.getByTestId("selected-ids-readout").textContent).toBe(
      "community.skill-1,community.skill-3,community.skill-4,community.skill-5",
    );

    // Clear resets all selections
    fireEvent.click(screen.getByTestId("skill-addon-clear"));
    expect(screen.getByTestId("selected-ids-readout").textContent).toBe("");
  });

  it("enables and selects disabled community skills in 1 click from the popover", async () => {
    const store = new Map<string, SkillView>([
      [
        "community.obsidian-markdown",
        makeSkill({
          id: "community.obsidian-markdown",
          name: { "zh-CN": "Obsidian 笔记", "en-US": "Obsidian Markdown" },
          enabled: false,
          attribution: makeAttribution({ stars: 56284, license: "MIT" }),
        }),
      ],
      [
        "community.discernment-nudge",
        makeSkill({
          id: "community.discernment-nudge",
          name: { "zh-CN": "思辨追问", "en-US": "Discernment Nudge" },
          enabled: false,
          attribution: makeAttribution({ stars: 204489, license: "Apache-2.0" }),
        }),
      ],
    ]);

    const toggled: Array<{ slug: string; enabled: boolean }> = [];
    mockIPC((cmd, args) => {
      if (cmd === "skill_list") {
        return Array.from(store.values());
      }
      if (cmd === "skill_toggle") {
        const a = args as { slug: string; enabled: boolean };
        toggled.push(a);
        const cur = store.get(a.slug)!;
        const next = { ...cur, enabled: a.enabled };
        store.set(a.slug, next);
        return next;
      }
      return undefined;
    });

    renderWithProviders(<SelectorHarness compact />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    const trigger = await screen.findByTestId("skill-addon-popover-trigger");
    expect(trigger.textContent).toContain("2");
    fireEvent.click(trigger);

    const popover = await screen.findByTestId("skill-addon-popover");
    expect(popover.textContent).toContain("56.3k");
    expect(popover.textContent).toContain("204.5k");
    expect(screen.getByTestId("skill-addon-manage-link")).toHaveAttribute("href", "/skills");

    fireEvent.click(screen.getByTestId("skill-addon-enable-community.obsidian-markdown"));

    await waitFor(() => {
      expect(toggled).toEqual([{ slug: "community.obsidian-markdown", enabled: true }]);
      expect(screen.getByTestId("selected-ids-readout").textContent).toBe(
        "community.obsidian-markdown",
      );
    });

    const chip = await screen.findByTestId("skill-addon-chip-community.obsidian-markdown");
    expect(chip).toHaveAttribute("aria-pressed", "true");
    expect(chip.textContent).toContain("56.3k");
  });

  it("tucks tutor-socratic brainstorming into popover with hint outside tutor, and shows inline in tutor", async () => {
    const skills: SkillView[] = [
      makeSkill({
        id: "community.brainstorming",
        name: { "zh-CN": "头脑风暴引导", "en-US": "Brainstorming" },
        enabled: true,
        stage: "any",
        attribution: makeAttribution({
          repo: "obra/superpowers",
          stars: 332962,
          category: "tutor-socratic",
        }),
      }),
      makeSkill({
        id: "community.humanizer",
        name: { "zh-CN": "自然化润色", "en-US": "Humanizer" },
        enabled: true,
        stage: "any",
        attribution: makeAttribution({
          repo: "blader/humanizer",
          stars: 77165,
          category: "writing-polish",
        }),
      }),
    ];

    mockIPC((cmd) => (cmd === "skill_list" ? skills : undefined));

    const { unmount } = renderWithProviders(<SelectorHarness stage="learn" />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    // Humanizer is inline; brainstorming is tucked in the popover
    await screen.findByTestId("skill-addon-chip-community.humanizer");
    expect(screen.queryByTestId("skill-addon-chip-community.brainstorming")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("skill-addon-popover-trigger"));
    expect(await screen.findByTestId("skill-addon-tutor-hint-community.brainstorming")).toBeInTheDocument();

    // Explicitly selecting brainstorming surfaces it inline with hint
    fireEvent.click(screen.getByTestId("skill-addon-select-community.brainstorming"));
    const selectedChip = await screen.findByTestId("skill-addon-chip-community.brainstorming");
    expect(selectedChip).toHaveAttribute("aria-pressed", "true");
    expect(screen.getByTestId("skill-addon-tutor-hint-community.brainstorming")).toBeInTheDocument();
    unmount();

    // In tutor stage, brainstorming appears directly inline with no warning hint
    renderWithProviders(<SelectorHarness stage="tutor" />, {
      route: "/playground",
      path: "/playground",
    });
    await screen.findByTestId("skill-addon-chip-community.brainstorming");
    expect(
      screen.queryByTestId("skill-addon-tutor-hint-community.brainstorming"),
    ).not.toBeInTheDocument();
  });

  it("shows inline error alert if enabling a disabled skill fails", async () => {
    mockIPC((cmd) => {
      if (cmd === "skill_list") {
        return [makeSkill({ id: "community.humanizer", enabled: false })];
      }
      if (cmd === "skill_toggle") {
        throw { code: "skill_invalid", message: "toggle blocked" };
      }
      return undefined;
    });

    renderWithProviders(<SelectorHarness />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    fireEvent.click(await screen.findByTestId("skill-addon-popover-trigger"));
    fireEvent.click(await screen.findByTestId("skill-addon-enable-community.humanizer"));

    const alert = await screen.findByTestId("skill-addon-error");
    expect(alert).toHaveAttribute("role", "alert");
    expect(alert.textContent).toContain("toggle blocked");
  });

  it("preserves concurrent chip changes made while skill_toggle is awaiting IPC", async () => {
    let resolveToggle!: (s: SkillView) => void;
    const enabledChip = makeSkill({ id: "community.fast-chip", enabled: true });
    const disabledSkill = makeSkill({ id: "community.slow-enable", enabled: false });

    mockIPC((cmd) => {
      if (cmd === "skill_list") {
        return [enabledChip, disabledSkill];
      }
      if (cmd === "skill_toggle") {
        return new Promise<SkillView>((resolve) => {
          resolveToggle = resolve;
        });
      }
      return undefined;
    });

    renderWithProviders(<SelectorHarness />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    fireEvent.click(await screen.findByTestId("skill-addon-popover-trigger"));
    fireEvent.click(await screen.findByTestId("skill-addon-enable-community.slow-enable"));

    // While skill_toggle is still in flight, user selects community.fast-chip
    fireEvent.click(screen.getByTestId("skill-addon-chip-community.fast-chip"));
    expect(screen.getByTestId("selected-ids-readout").textContent).toBe("community.fast-chip");

    resolveToggle({ ...disabledSkill, enabled: true });
    await waitFor(() =>
      expect(screen.getByTestId("selected-ids-readout").textContent).toBe(
        "community.fast-chip,community.slow-enable",
      ),
    );
  });

  it("filters popover candidates using the built-in search box when 4+ candidates are tucked", async () => {
    const skills = [
      makeSkill({ id: "community.obsidian-markdown", enabled: false, name: { "zh-CN": "Obsidian 双链", "en-US": "Obsidian Markdown" } }),
      makeSkill({ id: "community.humanizer", enabled: false, name: { "zh-CN": "英文润色", "en-US": "Humanizer" } }),
      makeSkill({ id: "community.mermaid", enabled: false, name: { "zh-CN": "Mermaid 图表", "en-US": "Mermaid Diagrams" } }),
      makeSkill({ id: "community.adhd", enabled: false, name: { "zh-CN": "ADHD 结构", "en-US": "ADHD Output" } }),
    ];
    mockIPC((cmd) => (cmd === "skill_list" ? skills : undefined));

    renderWithProviders(<SelectorHarness />, {
      route: "/courses/c1",
      path: "/courses/:courseId",
    });

    fireEvent.click(await screen.findByTestId("skill-addon-popover-trigger"));
    const searchInput = await screen.findByTestId("skill-addon-search-input");
    fireEvent.change(searchInput, { target: { value: "mermaid" } });

    expect(screen.getByTestId("skill-addon-enable-community.mermaid")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-addon-enable-community.obsidian-markdown")).not.toBeInTheDocument();
  });
});
