import fs from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { RouterProvider } from "react-router";
import { afterEach, describe, expect, it } from "vitest";
import { preloadRouteForPathname, router } from "@/app/router";
import { initI18n } from "@/i18n";
import {
  mockInvoke,
  resetMockState,
  type MockArtifactDetail,
  type MockArtifactSummary,
  type MockCourse,
  type MockMaterial,
  type MockMaterialDetail,
  type MockSkill,
  type MockSkillDetail,
  type MockTaskDetailView,
} from "./setup";

interface BridgePayloadM5 {
  scenario: string;
  courses: MockCourse[];
  materials: MockMaterial[];
  details: Record<string, MockMaterialDetail>;
  skills?: MockSkill[];
  skillDetails?: Record<string, MockSkillDetail>;
  tasks?: MockTaskDetailView[];
  artifacts?: Array<MockArtifactSummary | MockArtifactDetail>;
  extra?: Record<string, unknown>;
}

function loadBridge(): BridgePayloadM5 {
  const bridgePath = process.env.KS_E2E_BRIDGE_JSON;
  if (!bridgePath || !fs.existsSync(bridgePath)) {
    throw new Error(`KS_E2E_BRIDGE_JSON not set or missing: ${bridgePath ?? "<unset>"}`);
  }
  return JSON.parse(fs.readFileSync(bridgePath, "utf-8")) as BridgePayloadM5;
}

async function hydrateFromBridge(): Promise<BridgePayloadM5> {
  const bridge = loadBridge();
  resetMockState({
    settings: {
      uiLang: "en-US",
      outputLang: null,
      theme: "light",
      roles: {
        main: { providerId: "prov-e2e", model: "deepseek-chat" },
      },
    },
    providers: [
      {
        id: "prov-e2e",
        name: "DeepSeek",
        kind: "deepseek",
        baseUrl: "https://api.deepseek.com",
        hasKey: true,
        models: [
          {
            id: "deepseek-chat",
            caps: { vision: false, json: true, tools: true, reasoning: true, contextWindow: 64_000 },
          },
        ],
      },
    ],
    courses: structuredClone(bridge.courses ?? []),
    materials: structuredClone(bridge.materials ?? []),
    details: structuredClone(bridge.details ?? {}),
    skills: structuredClone(bridge.skills ?? []),
    skillDetails: structuredClone(bridge.skillDetails ?? {}),
    tasks: structuredClone(bridge.tasks ?? []),
    artifacts: (bridge.artifacts ?? []).map((a) =>
      "summary" in a
        ? a
        : { summary: a, contentMd: "", sectionIds: [], citations: {}, metadataJson: "{}" },
    ),
  });
  await initI18n("en-US");
  return bridge;
}

async function renderApp(initialRoute = "/") {
  cleanup();
  window.location.hash = `#${initialRoute}`;
  await act(async () => {
    await preloadRouteForPathname(initialRoute);
    await router.navigate(initialRoute);
  });
  const qc = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return render(
    <QueryClientProvider client={qc}>
      <RouterProvider router={router} />
    </QueryClientProvider>,
  );
}

afterEach(() => {
  cleanup();
});

describe("Cross-Layer M5 Rust -> Frontend E2E", () => {
  it("T3-M5-01: Imported SKILL.md skill and generated artifact render across SkillsPage and ArtifactDetailPage", async () => {
    const bridge = await hydrateFromBridge();
    const imported = (bridge.skills ?? []).find((s) => s.source === "skill_md")!;
    const art = (bridge.artifacts ?? [])
      .map((a) => ("summary" in a ? a.summary : a))
      .find((a) => a.skillId === imported.id) ??
      (bridge.artifacts ?? []).map((a) => ("summary" in a ? a.summary : a))[0]!;

    await renderApp("/skills");
    const card = await screen.findByTestId(`skill-card-${imported.id}`);
    expect(within(card).getByText("SKILL.md")).toBeInTheDocument();
    fireEvent.click(card);

    const inspector = await screen.findByTestId("skill-inspector");
    expect(await within(inspector).findByTestId("skill-edit-btn")).toBeInTheDocument();
    fireEvent.click(within(inspector).getByTestId("skill-tab-yaml"));
    expect(await within(inspector).findByText("SKILL.md")).toBeInTheDocument();

    cleanup();
    await renderApp(`/artifacts/${art.id}`);
    expect(await screen.findByTestId("artifact-detail-page")).toBeInTheDocument();
    expect(await screen.findByText(art.title)).toBeInTheDocument();
  });

  it("T3-M5-02: Custom skill disabled/enabled toggle gates availability in GenerationPanel", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    const customSkill = (bridge.skills ?? []).find((s) => s.source !== "builtin")!;
    const initialEnabled = customSkill.enabled;

    await renderApp(`/courses/${course.id}?tab=generate`);
    expect(await screen.findByTestId("generation-panel")).toBeInTheDocument();
    if (!initialEnabled) {
      expect(screen.queryByTestId(`skill-option-${customSkill.id}`)).not.toBeInTheDocument();
    } else {
      expect(await screen.findByTestId(`skill-option-${customSkill.id}`)).toBeInTheDocument();
    }

    // Toggle custom skill in SkillsPage and verify GenerationPanel updates
    cleanup();
    await renderApp("/skills");
    const toggle = await screen.findByTestId(`skill-toggle-${customSkill.id}`);
    fireEvent.click(toggle);
    await waitFor(() =>
      expect(mockInvoke).toHaveBeenCalledWith("skill_toggle", {
        slug: customSkill.id,
        enabled: !initialEnabled,
      }),
    );

    cleanup();
    await renderApp(`/courses/${course.id}?tab=generate`);
    if (!initialEnabled) {
      expect(await screen.findByTestId(`skill-option-${customSkill.id}`)).toBeInTheDocument();
    } else {
      await waitFor(() =>
        expect(screen.queryByTestId(`skill-option-${customSkill.id}`)).not.toBeInTheDocument(),
      );
    }
  });

  it("T4-M5-01: End-to-end SKILL.md import, execution, and artifact inspection in UI", async () => {
    const bridge = await hydrateFromBridge();
    const imported = (bridge.skills ?? []).find((s) => s.source === "skill_md")!;
    const art = (bridge.artifacts ?? []).map((a) => ("summary" in a ? a.summary : a))[0]!;

    await renderApp("/skills");
    fireEvent.click(await screen.findByTestId(`skill-card-${imported.id}`));
    const inspector = await screen.findByTestId("skill-inspector");
    fireEvent.click(await within(inspector).findByTestId("skill-tab-prompts"));
    expect(await within(inspector).findByText("prompts/skill.md.j2")).toBeInTheDocument();

    cleanup();
    await renderApp(`/artifacts/${art.id}`);
    expect(await screen.findByTestId("artifact-detail-page")).toBeInTheDocument();
    expect(await screen.findByText(art.title)).toBeInTheDocument();
  });

  it("T4-M5-02: Built-in guardrails and duplicated custom skill controls across SkillsPage and GenerationPanel", async () => {
    const bridge = await hydrateFromBridge();
    const course = bridge.courses.find((c) => !c.isImplicit)!;
    const builtin = (bridge.skills ?? []).find((s) => s.source === "builtin")!;
    const custom = (bridge.skills ?? []).find((s) => s.source !== "builtin")!;

    await renderApp("/skills");
    fireEvent.click(await screen.findByTestId(`skill-card-${builtin.id}`));
    const inspector = await screen.findByTestId("skill-inspector");
    expect(within(inspector).queryByTestId("skill-edit-btn")).not.toBeInTheDocument();
    expect(within(inspector).queryByTestId(`skill-delete-${builtin.id}`)).not.toBeInTheDocument();

    fireEvent.click(await screen.findByTestId(`skill-card-${custom.id}`));
    expect(await within(inspector).findByTestId("skill-edit-btn")).toBeInTheDocument();
    expect(within(inspector).getByTestId(`skill-delete-${custom.id}`)).toBeInTheDocument();

    cleanup();
    await renderApp(`/courses/${course.id}?tab=generate`);
    if (custom.enabled) {
      expect(await screen.findByTestId(`skill-option-${custom.id}`)).toBeInTheDocument();
    }
    if (!builtin.enabled) {
      expect(screen.queryByTestId(`skill-option-${builtin.id}`)).not.toBeInTheDocument();
    }
  });
});
