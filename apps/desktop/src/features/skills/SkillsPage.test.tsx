import { open, save } from "@tauri-apps/plugin-dialog";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { SkillsPage } from "@/features/skills/SkillsPage";
import { replaceYamlIdLine } from "@/features/skills/SkillEditorModal";
import { MAX_SKILL_MD_BYTES, detectVisionInSkillMd } from "@/features/skills/SkillImportModal";
import type { SaveCustomSkillInput, SkillDetail, SkillView } from "@/lib/ipc";
import { renderWithProviders } from "@/test/testUtils";

const BUILTIN_DETAIL: SkillDetail = {
  id: "ks.learn.lecture-notes",
  version: "1.0.0",
  source: "builtin",
  stage: "learn",
  scope: ["section", "material", "course", "plan"],
  name: { "zh-CN": "章节讲义", "en-US": "Chapter Lecture Notes" },
  description: { "zh-CN": "生成讲义", "en-US": "Generate lecture notes" },
  params: { detail: { type: "enum", values: ["brief", "standard", "deep"] } },
  enabled: true,
  outputType: "document",
  definitionYaml:
    "id: ks.learn.lecture-notes\nversion: '1.0.0'\nname:\n  zh-CN: 章节讲义\n  en-US: Chapter Lecture Notes\n",
  steps: [
    { id: "ctx", use: "retrieve", with: { top_k: 40 } },
    { id: "draft", use: "llm", role: "main", prompt: "prompts/lecture.{{ out_lang }}.md.j2" },
  ],
  output: { type: "document", from: "{{ draft.output }}" },
  promptTemplates: {
    "prompts/lecture.zh-CN.md.j2": "<!-- SYSTEM -->\n中文讲义\n<!-- USER -->\n{{ ctx.output.formattedContext }}",
    "prompts/lecture.en-US.md.j2": "<!-- SYSTEM -->\nEnglish notes\n<!-- USER -->\n{{ ctx.output.formattedContext }}",
  },
  skillMd: "---\nid: ks.learn.lecture-notes\n---\n\nLecture notes prompt",
  createdAt: 1000,
  updatedAt: 1000,
};

const CUSTOM_DETAIL: SkillDetail = {
  id: "custom.formula-sheet",
  version: "1.0.0",
  source: "custom",
  stage: "any",
  scope: ["course", "material"],
  name: { "zh-CN": "公式速查", "en-US": "Formula Sheet" },
  description: { "zh-CN": "汇总核心公式", "en-US": "Summarize core formulas" },
  params: {},
  enabled: true,
  outputType: "document",
  definitionYaml: "id: custom.formula-sheet\nversion: '1.0.0'\n",
  steps: [
    { id: "ctx", use: "retrieve", with: { top_k: 24 } },
    { id: "run", use: "llm", role: "main", prompt: "prompts/main.{{ out_lang }}.md.j2" },
  ],
  output: { type: "document", from: "{{ run.output }}" },
  promptTemplates: {
    "prompts/main.zh-CN.md.j2": "<!-- SYSTEM -->\n公式\n<!-- USER -->\n{{ ctx.output.formattedContext }}",
    "prompts/main.en-US.md.j2": "<!-- SYSTEM -->\nFormulas\n<!-- USER -->\n{{ ctx.output.formattedContext }}",
  },
  skillMd: "---\nid: custom.formula-sheet\n---\n\nFormula Sheet",
  createdAt: 2000,
  updatedAt: 2000,
};

function toSummary(detail: SkillDetail): SkillView {
  return {
    id: detail.id,
    version: detail.version,
    source: detail.source,
    stage: detail.stage,
    scope: detail.scope,
    name: detail.name,
    description: detail.description,
    params: detail.params,
    enabled: detail.enabled,
    outputType: detail.outputType,
    ...(detail.attribution !== undefined ? { attribution: detail.attribution } : {}),
  };
}

describe("SkillsPage", () => {
  let store: Map<string, SkillDetail>;

  beforeEach(() => {
    store = new Map([
      [BUILTIN_DETAIL.id, { ...BUILTIN_DETAIL }],
      [CUSTOM_DETAIL.id, { ...CUSTOM_DETAIL }],
    ]);
  });

  afterEach(async () => {
    clearMocks();
    vi.restoreAllMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("lists, filters, inspects, and toggles skills", async () => {
    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") {
        return Array.from(store.values()).map(toSummary);
      }
      if (cmd === "skill_get") {
        const d = store.get(String(a.slug));
        if (!d) throw { code: "skill_not_found", message: "missing" };
        return d;
      }
      if (cmd === "skill_toggle") {
        const d = store.get(String(a.slug))!;
        const updated = { ...d, enabled: Boolean(a.enabled) };
        store.set(d.id, updated);
        return toSummary(updated);
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });

    await screen.findByTestId("skill-card-ks.learn.lecture-notes");
    expect(screen.getByTestId("skill-card-custom.formula-sheet")).toBeInTheDocument();

    // Builtin cannot be deleted or edited directly
    await screen.findByTestId("skill-duplicate-btn");
    expect(screen.queryByTestId("skill-edit-btn")).not.toBeInTheDocument();
    expect(screen.queryByTestId("skill-delete-ks.learn.lecture-notes")).not.toBeInTheDocument();

    // Switch inspector tabs
    fireEvent.click(screen.getByTestId("skill-tab-prompts"));
    expect(screen.getByText("prompts/lecture.zh-CN.md.j2")).toBeInTheDocument();
    fireEvent.click(screen.getByTestId("skill-tab-yaml"));
    expect(screen.getAllByText(/id: ks\.learn\.lecture-notes/).length).toBeGreaterThanOrEqual(1);

    // Toggle builtin enabled -> false
    fireEvent.click(screen.getByTestId("skill-toggle-ks.learn.lecture-notes"));
    await waitFor(() => {
      expect(screen.getByTestId("skill-toggle-ks.learn.lecture-notes")).toHaveAttribute(
        "aria-checked",
        "false",
      );
    });

    // Filter by source = custom
    fireEvent.change(screen.getByTestId("skills-source-filter"), {
      target: { value: "custom" },
    });
    expect(screen.queryByTestId("skill-card-ks.learn.lecture-notes")).not.toBeInTheDocument();
    expect(screen.getByTestId("skill-card-custom.formula-sheet")).toBeInTheDocument();

    // Search filter
    fireEvent.change(screen.getByTestId("skills-source-filter"), {
      target: { value: "all" },
    });
    fireEvent.change(screen.getByTestId("skills-search-input"), {
      target: { value: "公式" },
    });
    expect(screen.getByTestId("skill-card-custom.formula-sheet")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-card-ks.learn.lecture-notes")).not.toBeInTheDocument();
  });

  it("creates custom skill and displays backend validation errors inline", async () => {
    const savedInputs: SaveCustomSkillInput[] = [];

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") {
        return Array.from(store.values()).map(toSummary);
      }
      if (cmd === "skill_get") {
        return store.get(String(a.slug))!;
      }
      if (cmd === "skill_save_custom") {
        const input = a.input as SaveCustomSkillInput;
        savedInputs.push(input);
        if (input.id === "ks.learn.lecture-notes") {
          throw { code: "skill_invalid", message: "Cannot overwrite builtin skill" };
        }
        const created: SkillDetail = {
          ...CUSTOM_DETAIL,
          id: input.id ?? "custom.new-skill",
          name: input.name ?? { "zh-CN": "新技能", "en-US": "New Skill" },
          description: input.description ?? { "zh-CN": "描述", "en-US": "Desc" },
        };
        store.set(created.id, created);
        return created;
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    await screen.findByTestId("skills-create-btn");

    fireEvent.click(screen.getByTestId("skills-create-btn"));
    await screen.findByTestId("skill-editor-modal");

    // Attempt invalid overwrite -> role="alert"
    fireEvent.change(screen.getByTestId("skill-editor-slug"), {
      target: { value: "ks.learn.lecture-notes" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-zh"), {
      target: { value: "冲突" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-en"), {
      target: { value: "Conflict" },
    });
    fireEvent.click(screen.getByTestId("skill-editor-save"));

    const alert = await screen.findByTestId("skill-editor-error");
    expect(alert).toHaveAttribute("role", "alert");
    expect(alert.textContent).toContain("Cannot overwrite builtin skill");

    // Fix slug & save
    fireEvent.change(screen.getByTestId("skill-editor-slug"), {
      target: { value: "custom.derivation-map" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-zh"), {
      target: { value: "推导梳理" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-en"), {
      target: { value: "Derivation Map" },
    });
    fireEvent.click(screen.getByTestId("skill-editor-save"));

    await waitFor(() => {
      expect(screen.queryByTestId("skill-editor-modal")).not.toBeInTheDocument();
    });
    expect(savedInputs).toHaveLength(2);
    expect(savedInputs[1].id).toBe("custom.derivation-map");
    await screen.findByTestId("skill-card-custom.derivation-map");
  });

  it("imports SKILL.md via file picker or paste, exports SKILL.md, and deletes custom skill via ConfirmModal", async () => {
    const confirmSpy = vi.spyOn(window, "confirm").mockReturnValue(true);
    const createObjectUrlSpy = vi
      .spyOn(URL, "createObjectURL")
      .mockReturnValue("blob:mock-skill");
    const revokeObjectUrlSpy = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    const anchorClickSpy = vi
      .spyOn(HTMLAnchorElement.prototype, "click")
      .mockImplementation(() => {});

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") {
        return Array.from(store.values()).map(toSummary);
      }
      if (cmd === "skill_get") {
        return store.get(String(a.slug))!;
      }
      if (cmd === "skill_import_md") {
        const md = String(a.markdown ?? "");
        if (!md.startsWith("---")) {
          throw { code: "skill_invalid", message: "Missing frontmatter" };
        }
        const imported: SkillDetail = {
          ...CUSTOM_DETAIL,
          id: "custom.proof-coach",
          source: "skill_md",
          name: { "zh-CN": "Proof Coach", "en-US": "Proof Coach" },
          skillMd: md,
        };
        store.set(imported.id, imported);
        return imported;
      }
      if (cmd === "skill_delete_custom") {
        store.delete(String(a.slug));
        return null;
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    await screen.findByTestId("skills-import-btn");

    // Open import modal & test invalid input alert
    fireEvent.click(screen.getByTestId("skills-import-btn"));
    await screen.findByTestId("skill-import-modal");
    fireEvent.change(screen.getByTestId("skill-import-textarea"), {
      target: { value: "invalid markdown" },
    });
    fireEvent.click(screen.getByTestId("skill-import-submit"));
    const importErr = await screen.findByTestId("skill-import-error");
    expect(importErr).toHaveAttribute("role", "alert");

    // Upload valid .md file via file input
    const mdContent = "---\nname: Proof Coach\n---\n\nGuide proofs step by step.\n";
    const file = new File([mdContent], "proof-coach.md", { type: "text/markdown" });
    fireEvent.change(screen.getByTestId("skill-import-file-input"), {
      target: { files: [file] },
    });
    await waitFor(() => {
      expect(screen.getByTestId("skill-import-textarea")).toHaveValue(mdContent);
    });
    fireEvent.click(screen.getByTestId("skill-import-submit"));

    await waitFor(() => {
      expect(screen.queryByTestId("skill-import-modal")).not.toBeInTheDocument();
    });
    await screen.findByTestId("skill-card-custom.proof-coach");

    // Export SKILL.md
    fireEvent.click(await screen.findByTestId("skill-export-md-btn"));
    expect(createObjectUrlSpy).toHaveBeenCalledTimes(1);
    expect(anchorClickSpy).toHaveBeenCalledTimes(1);
    expect(revokeObjectUrlSpy).toHaveBeenCalledWith("blob:mock-skill");

    // Delete via ConfirmModal (NOT window.confirm)
    fireEvent.click(screen.getByTestId("skill-delete-custom.proof-coach"));
    await screen.findByTestId("confirm-modal");
    fireEvent.click(screen.getByTestId("confirm-modal-confirm"));

    await waitFor(() => {
      expect(screen.queryByTestId("skill-card-custom.proof-coach")).not.toBeInTheDocument();
    });
    expect(confirmSpy).not.toHaveBeenCalled();
  });

  it("preserves visual name edits (with safe YAML quoting) when toggling Visual -> Advanced YAML on an existing skill", async () => {
    const savedInputs: SaveCustomSkillInput[] = [];

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") {
        return Array.from(store.values()).map(toSummary);
      }
      if (cmd === "skill_get") {
        return store.get(String(a.slug))!;
      }
      if (cmd === "skill_save_custom") {
        const input = a.input as SaveCustomSkillInput;
        savedInputs.push(input);
        const updated: SkillDetail = {
          ...CUSTOM_DETAIL,
          definitionYaml: input.definitionYaml ?? CUSTOM_DETAIL.definitionYaml,
          name: { "zh-CN": "公式速查", "en-US": "Formula: Updated Sheet" },
        };
        store.set(updated.id, updated);
        return updated;
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });

    fireEvent.click(await screen.findByTestId("skill-card-custom.formula-sheet"));
    fireEvent.click(await screen.findByTestId("skill-edit-btn"));
    await screen.findByTestId("skill-editor-modal");

    fireEvent.change(screen.getByTestId("skill-editor-name-en"), {
      target: { value: "Formula: Updated Sheet" },
    });
    fireEvent.click(screen.getByTestId("skill-editor-yaml-toggle"));

    const yamlBox = await screen.findByTestId("skill-editor-yaml-textarea");
    expect((yamlBox as HTMLTextAreaElement).value).toContain('"Formula: Updated Sheet"');

    fireEvent.click(screen.getByTestId("skill-editor-save"));
    await waitFor(() => {
      expect(screen.queryByTestId("skill-editor-modal")).not.toBeInTheDocument();
    });
    expect(savedInputs).toHaveLength(1);
    expect(savedInputs[0].definitionYaml).toContain('"Formula: Updated Sheet"');
  });

  it("duplicates an advanced-YAML skill with updated id and custom name suffixes in definitionYaml", async () => {
    const savedInputs: SaveCustomSkillInput[] = [];

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") {
        return Array.from(store.values()).map(toSummary);
      }
      if (cmd === "skill_get") {
        return store.get(String(a.slug))!;
      }
      if (cmd === "skill_save_custom") {
        const input = a.input as SaveCustomSkillInput;
        savedInputs.push(input);
        const created: SkillDetail = {
          ...BUILTIN_DETAIL,
          id: "custom.learn.lecture-notes-custom",
          source: "custom",
          definitionYaml: input.definitionYaml ?? "",
          name: {
            "zh-CN": "章节讲义（自定义）",
            "en-US": "Chapter Lecture Notes (Custom)",
          },
        };
        store.set(created.id, created);
        return created;
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });

    fireEvent.click(await screen.findByTestId("skill-duplicate-btn"));
    const yamlBox = await screen.findByTestId("skill-editor-yaml-textarea");
    const yamlVal = (yamlBox as HTMLTextAreaElement).value;
    expect(yamlVal).toContain('id: "custom.learn.lecture-notes-custom"');
    expect(yamlVal).toContain('zh-CN: "章节讲义（自定义）"');
    expect(yamlVal).toContain('en-US: "Chapter Lecture Notes (Custom)"');

    fireEvent.click(screen.getByTestId("skill-editor-save"));
    await waitFor(() => {
      expect(screen.queryByTestId("skill-editor-modal")).not.toBeInTheDocument();
    });
    expect(savedInputs).toHaveLength(1);
    expect(savedInputs[0].definitionYaml).toContain('zh-CN: "章节讲义（自定义）"');
    expect(savedInputs[0].definitionYaml).toContain('en-US: "Chapter Lecture Notes (Custom)"');
  });

  it("configures JSON format, schema, and structured default prompts when selecting structured outputType in Visual Mode", async () => {
    const savedInputs: SaveCustomSkillInput[] = [];

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") {
        return Array.from(store.values()).map(toSummary);
      }
      if (cmd === "skill_get") {
        return store.get(String(a.slug))!;
      }
      if (cmd === "skill_save_custom") {
        const input = a.input as SaveCustomSkillInput;
        savedInputs.push(input);
        const created: SkillDetail = {
          ...CUSTOM_DETAIL,
          id: input.id ?? "custom.flash-deck",
          outputType: input.outputType ?? "flashcards",
          output: { type: input.outputType ?? "flashcards", from: "{{ run.output }}" },
          promptTemplates: input.promptTemplates,
        };
        store.set(created.id, created);
        return created;
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    fireEvent.click(await screen.findByTestId("skills-create-btn"));
    await screen.findByTestId("skill-editor-modal");

    fireEvent.change(screen.getByTestId("skill-editor-slug"), {
      target: { value: "custom.flash-deck" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-zh"), {
      target: { value: "闪卡生成器" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-en"), {
      target: { value: "Flash Deck" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-output-type"), {
      target: { value: "flashcards" },
    });

    const enPrompt = screen.getByTestId("skill-editor-template-prompts/main.en-US.md.j2") as HTMLTextAreaElement;
    expect(enPrompt.value).toContain("flashcards_v1");

    // Toggling to Advanced YAML must emit format: json + schema: flashcards_v1
    fireEvent.click(screen.getByTestId("skill-editor-yaml-toggle"));
    const yamlBox = (await screen.findByTestId("skill-editor-yaml-textarea")) as HTMLTextAreaElement;
    expect(yamlBox.value).toContain("format: json");
    expect(yamlBox.value).toContain("schema: flashcards_v1");

    // Toggle back to visual mode and save
    fireEvent.click(screen.getByTestId("skill-editor-yaml-toggle"));
    fireEvent.click(screen.getByTestId("skill-editor-save"));

    await waitFor(() => {
      expect(screen.queryByTestId("skill-editor-modal")).not.toBeInTheDocument();
    });
    expect(savedInputs).toHaveLength(1);
    expect(savedInputs[0].outputType).toBe("flashcards");
    expect(savedInputs[0].promptTemplates["prompts/main.en-US.md.j2"]).toContain("flashcards_v1");
  });

  it("filters community skills via tabs and select, renders attribution inspector, hides edit/delete, bulk toggles, and duplicates community.* -> custom.*", async () => {
    const communityObsidian: SkillDetail = {
      ...CUSTOM_DETAIL,
      id: "community.obsidian-markdown",
      source: "community",
      stage: "any",
      enabled: false,
      name: { "zh-CN": "Obsidian 笔记规范", "en-US": "Obsidian Markdown" },
      description: {
        "zh-CN": "使用 Obsidian 双链与 Callout 语法",
        "en-US": "Wikilinks, callouts, and YAML properties",
      },
      definitionYaml: "id: community.obsidian-markdown\nversion: '1.0.0'\nname:\n  zh-CN: Obsidian 笔记规范\n  en-US: Obsidian Markdown\n",
      attribution: {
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
        adaptedNote: "Adapted for pure-prompt execution inside KnowStar RAG pipeline.",
      },
    };
    const communityNudge: SkillDetail = {
      ...CUSTOM_DETAIL,
      id: "community.discernment-nudge",
      source: "community",
      stage: "any",
      enabled: false,
      name: { "zh-CN": "思辨追问", "en-US": "Discernment Nudge" },
      description: {
        "zh-CN": "生成 2-3 个反思问题",
        "en-US": "Generate 2-3 reflection questions",
      },
      definitionYaml: "id: community.discernment-nudge\nversion: '1.0.0'\n",
      attribution: {
        repo: "anthropics/skills",
        repoUrl: "https://github.com/anthropics/skills",
        url: "https://github.com/anthropics/skills/blob/c82f95bc9d46711013adb11f692bcd915f559ce0/skills/discernment-nudge/SKILL.md",
        stars: 204489,
        starsVerifiedAt: "2026-12-05",
        license: "Apache-2.0",
        author: "Anthropic",
        commitSha: "c82f95bc9d46711013adb11f692bcd915f559ce0",
        category: "reflection",
        path: "skills/discernment-nudge/SKILL.md",
        adaptedNote: null,
      },
    };
    const importedSkill: SkillDetail = {
      ...CUSTOM_DETAIL,
      id: "custom.imported-md",
      source: "skill_md",
      name: { "zh-CN": "导入技能", "en-US": "Imported Skill" },
    };

    store.set(communityObsidian.id, communityObsidian);
    store.set(communityNudge.id, communityNudge);
    store.set(importedSkill.id, importedSkill);

    const toggledCalls: Array<{ slug: string; enabled: boolean }> = [];
    const openedUrls: string[] = [];

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") {
        return Array.from(store.values()).map(toSummary);
      }
      if (cmd === "skill_get") {
        return store.get(String(a.slug))!;
      }
      if (cmd === "skill_toggle") {
        const slug = String(a.slug);
        const enabled = Boolean(a.enabled);
        toggledCalls.push({ slug, enabled });
        const cur = store.get(slug)!;
        const next = { ...cur, enabled };
        store.set(slug, next);
        return toSummary(next);
      }
      if (cmd === "plugin:opener|open_url") {
        openedUrls.push(String(a.url));
        return undefined;
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });

    await screen.findByTestId("skill-card-community.obsidian-markdown");

    // Star and SPDX license badges appear on community cards
    expect(screen.getByTestId("skill-stars-community.obsidian-markdown").textContent).toContain(
      "56.3k",
    );
    expect(screen.getByTestId("skill-license-community.obsidian-markdown").textContent).toBe("MIT");
    expect(screen.getByTestId("skill-stars-community.discernment-nudge").textContent).toContain(
      "204.5k",
    );
    expect(screen.getByTestId("skill-license-community.discernment-nudge").textContent).toBe(
      "Apache-2.0",
    );

    // Custom filter includes custom + skill_md, excludes community + builtin
    fireEvent.click(screen.getByTestId("skills-source-tab-custom"));
    expect((screen.getByTestId("skills-source-filter") as HTMLSelectElement).value).toBe("custom");
    expect(screen.getByTestId("skill-card-custom.formula-sheet")).toBeInTheDocument();
    expect(screen.getByTestId("skill-card-custom.imported-md")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-card-community.obsidian-markdown")).not.toBeInTheDocument();
    expect(screen.queryByTestId("skill-card-ks.learn.lecture-notes")).not.toBeInTheDocument();

    // Select filter syncs with community tab
    fireEvent.change(screen.getByTestId("skills-source-filter"), {
      target: { value: "community" },
    });
    expect(screen.getByTestId("skills-source-tab-community")).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByTestId("skill-card-community.obsidian-markdown")).toBeInTheDocument();
    expect(screen.getByTestId("skill-card-community.discernment-nudge")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-card-custom.formula-sheet")).not.toBeInTheDocument();

    // Inspector attribution card & read-only protection (no Edit/Delete)
    const attrCard = await screen.findByTestId("skill-attribution-card");
    expect(attrCard.textContent).toContain("obsidianmd/obsidian-skills");
    expect(attrCard.textContent).toContain("56,284");
    expect(attrCard.textContent).toContain("2026-12-05");
    expect(attrCard.textContent).toContain("MIT");
    expect(attrCard.textContent).toContain("Obsidian");
    expect(attrCard.textContent).toContain("9c9560a8");
    expect(screen.getByTestId("skill-adapted-note").textContent).toContain("pure-prompt");

    expect(screen.queryByTestId("skill-edit-btn")).not.toBeInTheDocument();
    expect(
      screen.queryByTestId("skill-delete-community.obsidian-markdown"),
    ).not.toBeInTheDocument();
    expect(screen.getByTestId("skill-duplicate-btn")).toBeInTheDocument();
    expect(screen.getByTestId("skill-export-md-btn")).toBeInTheDocument();
    expect(screen.getByTestId("skill-copy-md-btn")).toBeInTheDocument();

    // Clicking GitHub link opens via opener plugin
    fireEvent.click(screen.getByTestId("skill-attribution-repo-link"));
    await waitFor(() => {
      expect(openedUrls).toEqual(["https://github.com/obsidianmd/obsidian-skills"]);
    });

    // Bulk enable all & disable all community skills
    fireEvent.click(screen.getByTestId("skills-community-enable-all"));
    await waitFor(() => {
      expect(screen.getByTestId("skill-toggle-community.obsidian-markdown")).toHaveAttribute(
        "aria-checked",
        "true",
      );
      expect(screen.getByTestId("skill-toggle-community.discernment-nudge")).toHaveAttribute(
        "aria-checked",
        "true",
      );
    });
    expect(toggledCalls).toHaveLength(2);

    fireEvent.click(screen.getByTestId("skills-community-disable-all"));
    await waitFor(() => {
      expect(screen.getByTestId("skill-toggle-community.obsidian-markdown")).toHaveAttribute(
        "aria-checked",
        "false",
      );
      expect(screen.getByTestId("skill-toggle-community.discernment-nudge")).toHaveAttribute(
        "aria-checked",
        "false",
      );
    });
    expect(toggledCalls).toHaveLength(4);

    // Duplicate community skill maps community.* -> custom.*
    fireEvent.click(screen.getByTestId("skill-duplicate-btn"));
    const slugInput = (await screen.findByTestId("skill-editor-slug")) as HTMLInputElement;
    expect(slugInput.value).toBe("custom.obsidian-markdown-custom");
  });

  it("imports .ksskill package with disabled-script warning banner and exports .ksskill", async () => {
    const importedSkill: SkillDetail = {
      ...CUSTOM_DETAIL,
      id: "custom.pkg-skill",
      name: { "zh-CN": "打包技能", "en-US": "Packaged Skill" },
    };
    const exportCalls: Array<{ slug: string; outputPath: string }> = [];

    vi.mocked(open).mockResolvedValue("C:\\tmp\\demo.ksskill");
    vi.mocked(save).mockResolvedValue("C:\\tmp\\out.ksskill");

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") return Array.from(store.values()).map(toSummary);
      if (cmd === "skill_get") return store.get(String(a.slug))!;
      if (cmd === "skill_import_ksskill") {
        store.set(importedSkill.id, importedSkill);
        return {
          skill: importedSkill,
          warnings: ["skill_scripts_disabled"],
          skippedScripts: ["scripts/helper.py"],
        };
      }
      if (cmd === "skill_export_ksskill") {
        exportCalls.push({ slug: String(a.slug), outputPath: String(a.outputPath) });
        return {
          outputPath: String(a.outputPath),
          slug: String(a.slug),
          bytesWritten: 2048,
          fileCount: 4,
        };
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    await screen.findByTestId("skill-card-ks.learn.lecture-notes");

    // Export .ksskill
    fireEvent.click(await screen.findByTestId("skill-export-ksskill-btn"));
    await waitFor(() => expect(exportCalls).toHaveLength(1));
    expect(exportCalls[0]).toEqual({
      slug: "ks.learn.lecture-notes",
      outputPath: "C:\\tmp\\out.ksskill",
    });

    // Import .ksskill -> keeps modal open to show disabled-script warning
    fireEvent.click(screen.getByTestId("skills-import-btn"));
    fireEvent.click(await screen.findByTestId("skill-import-ksskill-btn"));

    const warnBanner = await screen.findByTestId("skill-import-warnings");
    expect(warnBanner).toHaveTextContent("附带脚本已默认禁用");
    expect(warnBanner).toHaveTextContent("scripts/helper.py");
  });

  it("supports creating a custom research skill with research stage and paper/research_project scopes in Visual Mode", async () => {
    const savedInputs: SaveCustomSkillInput[] = [];

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") return Array.from(store.values()).map(toSummary);
      if (cmd === "skill_get") return store.get(String(a.slug))!;
      if (cmd === "skill_save_custom") {
        const input = a.input as SaveCustomSkillInput;
        savedInputs.push(input);
        const created: SkillDetail = {
          ...CUSTOM_DETAIL,
          id: input.id ?? "custom.paper-critic",
          stage: input.stage ?? "research",
          scope: input.scope ?? ["paper", "research_project"],
          promptTemplates: input.promptTemplates,
        };
        store.set(created.id, created);
        return created;
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    fireEvent.click(await screen.findByTestId("skills-create-btn"));
    await screen.findByTestId("skill-editor-modal");

    fireEvent.change(screen.getByTestId("skill-editor-slug"), {
      target: { value: "custom.paper-critic" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-zh"), {
      target: { value: "论文批判阅读" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-name-en"), {
      target: { value: "Paper Critic" },
    });
    fireEvent.change(screen.getByTestId("skill-editor-stage"), {
      target: { value: "research" },
    });
    expect((screen.getByTestId("skill-editor-stage") as HTMLSelectElement).value).toBe("research");

    fireEvent.click(screen.getByTestId("skill-editor-scope-paper"));
    fireEvent.click(screen.getByTestId("skill-editor-scope-research_project"));
    fireEvent.click(screen.getByTestId("skill-editor-save"));

    await waitFor(() => expect(savedInputs).toHaveLength(1));
    expect(savedInputs[0].stage).toBe("research");
    expect(savedInputs[0].scope).toContain("paper");
    expect(savedInputs[0].scope).toContain("research_project");
  });

  it("escapes YAML id via JSON.stringify, honors YAML-declared id in Advanced YAML mode, deduplicates import warnings, and resets file input value", async () => {
    // 1. JSON.stringify escaping prevents newline/colon YAML injection
    const injected = replaceYamlIdLine(
      "id: custom.safe\nversion: '1.0.0'",
      'custom.bad: id\nsteps: ["injected"]',
    );
    expect(injected.split("\n")).toHaveLength(2);
    expect(injected.split("\n")[0]).toBe(
      `id: ${JSON.stringify('custom.bad: id\nsteps: ["injected"]')}`,
    );

    const savedInputs: SaveCustomSkillInput[] = [];
    vi.mocked(open).mockResolvedValue("C:\\tmp\\dupwarn.ksskill");

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") return Array.from(store.values()).map(toSummary);
      if (cmd === "skill_get") return store.get(String(a.slug))!;
      if (cmd === "skill_save_custom") {
        const input = a.input as SaveCustomSkillInput;
        savedInputs.push(input);
        return {
          ...BUILTIN_DETAIL,
          id: "custom.yaml-authoritative",
          source: "custom",
          definitionYaml: input.definitionYaml ?? "",
        };
      }
      if (cmd === "skill_import_ksskill") {
        return {
          skill: CUSTOM_DETAIL,
          warnings: ["skill_scripts_disabled", "skill_scripts_disabled"],
          skippedScripts: ["run.py", "run.py"],
        };
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    await screen.findByTestId("skill-card-ks.learn.lecture-notes");

    // 2. Duplicate advanced-YAML skill, switch to visual to change slug, switch back to YAML and edit id inside YAML -> YAML id wins!
    fireEvent.click(await screen.findByTestId("skill-duplicate-btn"));
    const yamlToggle = await screen.findByTestId("skill-editor-yaml-toggle");
    fireEvent.click(yamlToggle); // -> visual mode
    fireEvent.change(screen.getByTestId("skill-editor-slug"), {
      target: { value: "custom.visual-stale-id" },
    });
    fireEvent.click(yamlToggle); // -> back to advanced YAML
    const yamlArea = screen.getByTestId("skill-editor-yaml-textarea") as HTMLTextAreaElement;
    fireEvent.change(yamlArea, {
      target: {
        value: yamlArea.value.replace(
          'id: "custom.visual-stale-id"',
          'id: "custom.yaml-authoritative"',
        ),
      },
    });
    fireEvent.click(screen.getByTestId("skill-editor-save"));

    await waitFor(() => expect(savedInputs).toHaveLength(1));
    expect(savedInputs[0].definitionYaml).toContain('id: "custom.yaml-authoritative"');
    expect(savedInputs[0].definitionYaml).not.toContain("custom.visual-stale-id");

    // 3. SkillImportModal deduplicates warnings & resets file input value after selection
    fireEvent.click(screen.getByTestId("skills-import-btn"));
    const fileInput = (await screen.findByTestId("skill-import-file-input")) as HTMLInputElement;
    const f = new File(["---\nname: Demo\n---\nBody"], "same.md", { type: "text/markdown" });
    Object.defineProperty(fileInput, "value", {
      writable: true,
      value: "C:\\fakepath\\same.md",
    });
    fireEvent.change(fileInput, { target: { files: [f] } });
    await waitFor(() => expect(fileInput.value).toBe(""));

    fireEvent.click(screen.getByTestId("skill-import-ksskill-btn"));
    const warnBanner = await screen.findByTestId("skill-import-warnings");
    expect(warnBanner.textContent?.match(/附带脚本已默认禁用/g)?.length).toBe(1);
  });

  it("opens imported SKILL.md skills in visual editor, filters by status/category, backs up custom skills, and imports from URL with localized vision warning", async () => {
    const importedSkillMd: SkillDetail = {
      ...CUSTOM_DETAIL,
      id: "custom.imported-visual",
      source: "skill_md",
      enabled: false,
      name: { "zh-CN": "导入可视化技能", "en-US": "Imported Visual Skill" },
      promptTemplates: {
        "prompts/skill.md.j2": "<!-- KS_SYSTEM -->\nBe concise\n<!-- KS_USER -->\n{{ ctx.output.formattedContext }}",
      },
    };
    store.set(importedSkillMd.id, importedSkillMd);

    const backupPaths: string[] = [];
    const urlCalls: Array<{ url: string; options?: unknown }> = [];
    vi.mocked(save).mockResolvedValue("C:\\tmp\\custom-skills-backup.zip");

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") return Array.from(store.values()).map(toSummary);
      if (cmd === "skill_get") return store.get(String(a.slug))!;
      if (cmd === "skill_export_custom_bundle") {
        backupPaths.push(String(a.outputPath));
        return {
          outputPath: String(a.outputPath),
          exportedCount: 2,
          bytesWritten: 4096,
        };
      }
      if (cmd === "skill_import_from_url") {
        urlCalls.push({ url: String(a.url), options: a.options });
        const remote: SkillDetail = {
          ...importedSkillMd,
          id: "custom.remote-vision",
          enabled: true,
          name: { "zh-CN": "远程视觉技能", "en-US": "Remote Vision Skill" },
        };
        store.set(remote.id, remote);
        return {
          skill: remote,
          warnings: ["skill_vision_step_security"],
          skippedScripts: [],
        };
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    await screen.findByTestId("skill-card-custom.imported-visual");

    // Status filter: disabled only -> hides enabled skills, keeps disabled imported skill
    fireEvent.change(screen.getByTestId("skills-status-filter"), {
      target: { value: "disabled" },
    });
    expect(screen.getByTestId("skill-card-custom.imported-visual")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-card-ks.learn.lecture-notes")).not.toBeInTheDocument();

    // Edit imported single-template skill opens directly in Visual Mode (not Advanced YAML!)
    fireEvent.click(await screen.findByTestId("skill-edit-btn"));
    expect(await screen.findByTestId("skill-editor-slug")).toBeInTheDocument();
    expect(screen.queryByTestId("skill-editor-yaml-textarea")).not.toBeInTheDocument();
    expect(screen.getByTestId("skill-editor-template-prompts/skill.md.j2")).toBeInTheDocument();
    fireEvent.keyDown(window, { key: "Escape" });

    // Backup custom skills bundle
    fireEvent.click(screen.getByTestId("skills-backup-custom-btn"));
    await waitFor(() => expect(backupPaths).toEqual(["C:\\tmp\\custom-skills-backup.zip"]));

    // Import from GitHub URL with overwrite option -> renders vision security warning
    fireEvent.click(screen.getByTestId("skills-import-btn"));
    fireEvent.click(await screen.findByTestId("skill-import-overwrite"));
    fireEvent.change(screen.getByTestId("skill-import-url-input"), {
      target: { value: "https://github.com/org/repo/blob/main/skills/vision/SKILL.md" },
    });
    fireEvent.click(screen.getByTestId("skill-import-url-btn"));

    const warnBanner = await screen.findByTestId("skill-import-warnings");
    expect(warnBanner.textContent).toContain("vision");
    expect(urlCalls).toHaveLength(1);
    expect(urlCalls[0].options).toEqual({ overwrite: true });
  });

  it("detects flow-YAML and commented vision declarations and rejects > 512 KiB SKILL.md files before file.text()", async () => {
    expect(
      detectVisionInSkillMd(
        "---\nname: Flow Vision\nsteps: [{ id: ocr, use: vision }]\n---\n\nInspect image.\n",
      ),
    ).toBe(true);
    expect(
      detectVisionInSkillMd(
        "---\nname: Commented Vision\nrole: 'vision' # inline comment\n---\n\nInspect image.\n",
      ),
    ).toBe(true);
    expect(
      detectVisionInSkillMd(
        "---\nname: Text Only\nrole: main\n---\n\nBody mentions use: vision outside frontmatter.\n",
      ),
    ).toBe(false);

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") return Array.from(store.values()).map(toSummary);
      if (cmd === "skill_get") return store.get(String(a.slug))!;
      if (cmd === "skill_import_md") {
        const md = String(a.markdown ?? "");
        const imported: SkillDetail = {
          ...CUSTOM_DETAIL,
          id: "custom.flow-vision",
          source: "skill_md",
          name: { "zh-CN": "Flow Vision", "en-US": "Flow Vision" },
          skillMd: md,
        };
        store.set(imported.id, imported);
        return imported;
      }
      return undefined;
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    fireEvent.click(await screen.findByTestId("skills-import-btn"));
    await screen.findByTestId("skill-import-modal");

    // 1. Oversized (> 512 KiB) file rejected prior to calling file.text()
    const oversizedPayload = new Uint8Array(MAX_SKILL_MD_BYTES + 1024);
    const oversizedFile = new File([oversizedPayload], "huge-skill.md", {
      type: "text/markdown",
    });
    const textSpy = vi.spyOn(oversizedFile, "text");
    fireEvent.change(screen.getByTestId("skill-import-file-input"), {
      target: { files: [oversizedFile] },
    });

    const errBanner = await screen.findByTestId("skill-import-error");
    expect(errBanner).toHaveAttribute("role", "alert");
    expect(errBanner.textContent).toContain("512 KiB");
    expect(textSpy).not.toHaveBeenCalled();

    // 2. Flow-YAML `{ id: ocr, use: vision }` triggers vision security warning banner on submit
    const flowVisionMd =
      "---\nname: Flow Vision\nsteps: [{ id: ocr, use: vision }]\n---\n\nRead diagram text.\n";
    fireEvent.change(screen.getByTestId("skill-import-textarea"), {
      target: { value: flowVisionMd },
    });
    fireEvent.click(screen.getByTestId("skill-import-submit"));

    const warnBanner = await screen.findByTestId("skill-import-warnings");
    expect(warnBanner.textContent).toContain("vision");
  });

  it("translates structured package warning codes in both zh-CN and en-US", async () => {
    vi.mocked(open).mockResolvedValue("C:\\tmp\\bilingual-warn.ksskill");

    mockIPC((cmd, args) => {
      const a = (args ?? {}) as Record<string, unknown>;
      if (cmd === "skill_list") return Array.from(store.values()).map(toSummary);
      if (cmd === "skill_get") return store.get(String(a.slug))!;
      if (cmd === "skill_import_ksskill") {
        return {
          skill: CUSTOM_DETAIL,
          warnings: [
            "skill_scripts_disabled",
            "skill_vision_step_security",
            "skill_references_truncated",
          ],
          skippedScripts: ["scripts/bootstrap.sh"],
        };
      }
      return undefined;
    });

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });

    renderWithProviders(<SkillsPage />, { route: "/skills", path: "/skills" });
    fireEvent.click(await screen.findByTestId("skills-import-btn"));
    fireEvent.click(await screen.findByTestId("skill-import-ksskill-btn"));

    const warnBanner = await screen.findByTestId("skill-import-warnings");
    expect(warnBanner).toHaveTextContent(
      "Bundled scripts are disabled by default; only prompts and metadata were imported.",
    );
    expect(warnBanner).toHaveTextContent(
      "Security notice: this skill declares vision image reading",
    );
    expect(warnBanner).toHaveTextContent(
      "Bundled references/examples markdown exceeded the 32 KB limit and was truncated.",
    );
    expect(warnBanner).toHaveTextContent("scripts/bootstrap.sh");

    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
    expect(warnBanner).toHaveTextContent("附带脚本已默认禁用，仅导入提示词与元数据。");
    expect(warnBanner).toHaveTextContent("安全提示：该技能包含 vision 图像读取步骤");
    expect(warnBanner).toHaveTextContent("已自动截断保留前半部分");
  });
});
