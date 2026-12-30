import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { act, renderHook } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { I18nextProvider } from "react-i18next";
import { afterEach, describe, expect, it, vi } from "vitest";
import i18n from "@/i18n";
import { isLegacyFormatError, useErrorText } from "@/lib/errors";
import {
  api,
  buildKsProtocolUrl,
  getKsMediaUrl,
  getSandboxArtifactUrl,
  type Course,
  type ImportEvent,
  type Material,
  type StudyPlan,
} from "@/lib/ipc";
import { getKsMaterialUrl } from "@/lib/materialAnnotationsIpc";
import { loadPdfDocument, toUint8Array } from "@/lib/pdf";

vi.mock("pdfjs-dist/legacy/build/pdf.mjs", () => ({
  GlobalWorkerOptions: { workerSrc: "" },
  getDocument: vi.fn((opts: { data: Uint8Array }) => ({
    promise: Promise.resolve({ numPages: 1 }),
    destroy: vi.fn(),
    opts,
  })),
}));

vi.mock("pdfjs-dist/legacy/build/pdf.worker.min.mjs?url", () => ({
  default: "/assets/pdf.worker.min.mjs",
}));

describe("M1 IPC contract & PDF/error helpers", () => {
  afterEach(async () => {
    clearMocks();
    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
  });

  it("sends the selected material ID and expected hash when repairing a review source", async () => {
    const calls: Array<{ cmd: string; payload: unknown }> = [];
    mockIPC((cmd, payload) => {
      calls.push({ cmd, payload });
      return null;
    });
    const params = { id: "m1", sha256: "a".repeat(64) };
    await api.materialRepairReviewSource(params);
    expect(calls).toEqual([{ cmd: "material_repair_review_source", payload: params }]);
  });

  it("invokes all 16 M1 commands with camelCase payload keys and preserves M0", async () => {
    const calls: Array<{ cmd: string; payload: unknown }> = [];
    const sampleCourse: Course = {
      id: "c1",
      title: "Calculus",
      description: "MATH 101",
      isImplicit: false,
      materialCount: 1,
      createdAt: 1000,
      updatedAt: 1000,
    };
    const sampleMaterial: Material = {
      id: "m1",
      courseId: "c1",
      kind: "pdf",
      title: "Lecture 1",
      filePath: "/tmp/lec1.pdf",
      sha256: "abc",
      pageCount: 12,
      parseStatus: "ready",
      lang: "en",
      visionUsed: false,
      visionSkippedReason: null,
      warnings: [],
      createdAt: 1000,
      updatedAt: 1000,
    };
    const samplePlan: StudyPlan = {
      id: "p1",
      title: "Midterm",
      goal: "Ace exam",
      deadline: 2000,
      courseId: "c1",
      materialIds: ["m1"],
      createdAt: 1000,
      updatedAt: 1000,
    };

    mockIPC((cmd, payload) => {
      calls.push({ cmd, payload });
      switch (cmd) {
        case "sidecar_ping":
          return { version: "0.1.0", python: "3.12" };
        case "course_list":
          return [sampleCourse];
        case "course_create":
        case "course_update":
        case "course_promote":
          return sampleCourse;
        case "course_delete":
        case "material_delete":
        case "plan_delete":
          return undefined;
        case "material_import":
          return sampleMaterial;
        case "material_list":
          return [sampleMaterial];
        case "material_get":
          return { material: sampleMaterial, sections: [], slideImages: [], textContent: null };
        case "material_move_to_course":
          return sampleMaterial;
        case "material_read_bytes":
          return [37, 80, 68, 70];
        case "material_read_slide_image":
          return "data:image/png;base64,AAAA";
        case "rag_search":
          return [];
        case "plan_list":
          return [samplePlan];
        case "plan_upsert":
          return samplePlan;
        default:
          throw new Error(`Unexpected command: ${cmd}`);
      }
    });

    expect(await api.sidecarPing()).toEqual({ version: "0.1.0", python: "3.12" });
    expect(await api.courseList(false)).toHaveLength(1);
    await api.courseCreate("Calculus", "MATH 101");
    await api.courseUpdate("c1", "Calculus II", null);
    await api.courseDelete("c1");
    await api.coursePromote("c_imp", "Promoted", null);
    await api.materialList({ courseId: "c1", onlyImplicit: false });
    await api.materialGet("m1");
    await api.materialDelete("m1");
    await api.materialMoveToCourse("m1", "c2");
    const bytes = await api.materialReadBytes("m1");
    expect(bytes).toBeInstanceOf(Uint8Array);
    expect(Array.from(bytes)).toEqual([37, 80, 68, 70]);
    expect(await api.materialReadSlideImage("m1", 1)).toBe("data:image/png;base64,AAAA");
    await api.ragSearch({ query: "eigenvalues", courseId: "c1", limit: 5 });
    expect(await api.planList()).toHaveLength(1);
    await api.planUpsert({ title: "Midterm", materialIds: ["m1"] });
    await api.planDelete("p1");

    const receivedEvents: ImportEvent[] = [];
    const imported = await api.materialImport(
      { path: "C:\\docs\\lec1.pdf", courseId: "c1", enableVision: true },
      (e) => receivedEvents.push(e),
    );
    expect(imported.id).toBe("m1");

    expect(calls.map((c) => c.cmd)).toContain("material_read_bytes");
    expect(calls.find((c) => c.cmd === "material_move_to_course")?.payload).toEqual({
      materialId: "m1",
      targetCourseId: "c2",
    });
    expect(calls.find((c) => c.cmd === "course_promote")?.payload).toEqual({
      courseId: "c_imp",
      title: "Promoted",
      description: null,
    });
  });

  it("normalizes PDF bytes defensively and clones via slice()", async () => {
    const fromArray = toUint8Array([1, 2, 3]);
    expect(fromArray).toBeInstanceOf(Uint8Array);
    expect(Array.from(fromArray)).toEqual([1, 2, 3]);

    const ab = new Uint8Array([4, 5, 6]).buffer;
    expect(Array.from(toUint8Array(ab))).toEqual([4, 5, 6]);

    const source = new Uint8Array([10, 20, 30]);
    const task = loadPdfDocument(source);
    expect(task.opts.data).toBeInstanceOf(Uint8Array);
    expect(task.opts.data).not.toBe(source);
    expect(Array.from(task.opts.data)).toEqual([10, 20, 30]);
    const doc = await task.promise;
    expect(doc.numPages).toBe(1);

    mockIPC((cmd) => {
      if (cmd === "material_read_bytes") {
        return new Uint8Array([37, 80, 68, 70]).buffer;
      }
      throw new Error(`Unexpected command: ${cmd}`);
    });
    const binaryBytes = await api.materialReadBytes("m_bin");
    expect(binaryBytes).toBeInstanceOf(Uint8Array);
    expect(Array.from(binaryBytes)).toEqual([37, 80, 68, 70]);
  });

  it("detects legacy_format_needs_libreoffice AppError", () => {
    expect(isLegacyFormatError({ code: "legacy_format_needs_libreoffice", message: "no soffice" })).toBe(true);
    expect(isLegacyFormatError({ code: "parse_failed", message: "bad pdf" })).toBe(false);
    expect(isLegacyFormatError(new Error("generic"))).toBe(false);
  });

  it("formats AppError with locale-aware colon in en-US and zh-CN", async () => {
    const wrapper = ({ children }: { children: ReactNode }) =>
      createElement(I18nextProvider, { i18n, children });

    await act(async () => {
      await i18n.changeLanguage("en-US");
    });
    const { result: enResult } = renderHook(() => useErrorText(), { wrapper });
    expect(enResult.current({ code: "file_not_found", message: "/missing.pdf" })).toBe(
      "File not found: /missing.pdf",
    );
    expect(enResult.current({ code: "export_failed", message: "Invalid input" })).toBe(
      "Export failed: Invalid input",
    );

    await act(async () => {
      await i18n.changeLanguage("zh-CN");
    });
    const { result: zhResult } = renderHook(() => useErrorText(), { wrapper });
    expect(zhResult.current({ code: "file_not_found", message: "/missing.pdf" })).toBe(
      "找不到文件：/missing.pdf",
    );
  });

  it("invokes M5 skill IPC commands with expected camelCase wire payloads", async () => {
    const calls: Array<{ cmd: string; args: unknown }> = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "skill_get" || cmd === "skill_save_custom" || cmd === "skill_import_md") {
        return {
          id: "custom.demo",
          version: "1.0.0",
          source: "custom",
          stage: "learn",
          scope: ["material"],
          name: { "zh-CN": "示例", "en-US": "Demo" },
          description: { "zh-CN": "描述", "en-US": "Desc" },
          params: {},
          enabled: true,
          outputType: "document",
          definitionYaml: "id: custom.demo",
          steps: [],
          output: { type: "document", from: "{{ run.output }}" },
          promptTemplates: {},
          skillMd: "---\nname: Demo\n---\nBody",
          createdAt: 1,
          updatedAt: 1,
        };
      }
      if (cmd === "skill_toggle") {
        return {
          id: "custom.demo",
          version: "1.0.0",
          source: "custom",
          stage: "learn",
          scope: ["material"],
          name: { "zh-CN": "示例", "en-US": "Demo" },
          description: { "zh-CN": "描述", "en-US": "Desc" },
          params: {},
          enabled: false,
          outputType: "document",
        };
      }
      if (cmd === "skill_delete_custom") {
        return null;
      }
      throw new Error(`Unexpected command: ${cmd}`);
    });

    await api.skillGet("custom.demo");
    await api.skillToggle("custom.demo", false);
    await api.skillSaveCustom({
      slug: null,
      id: "custom.demo",
      stage: "learn",
      scope: ["material"],
      name: { "zh-CN": "示例", "en-US": "Demo" },
      description: { "zh-CN": "描述", "en-US": "Desc" },
      promptTemplates: { "prompts/main.zh-CN.md.j2": "zh", "prompts/main.en-US.md.j2": "en" },
    });
    await api.skillImportMd("---\nname: Demo\n---\nBody", "demo.md");
    await api.skillDeleteCustom("custom.demo");

    expect(calls[0]).toEqual({ cmd: "skill_get", args: { slug: "custom.demo" } });
    expect(calls[1]).toEqual({ cmd: "skill_toggle", args: { slug: "custom.demo", enabled: false } });
    expect(calls[2].cmd).toBe("skill_save_custom");
    expect((calls[2].args as { input: { id: string } }).input.id).toBe("custom.demo");
    expect(calls[3]).toEqual({
      cmd: "skill_import_md",
      args: { markdown: "---\nname: Demo\n---\nBody", filename: "demo.md" },
    });
    expect(calls[4]).toEqual({ cmd: "skill_delete_custom", args: { slug: "custom.demo" } });
  });

  it("builds ks-media, ks-material, and ks-sandbox URLs consistently via buildKsProtocolUrl", async () => {
    expect(buildKsProtocolUrl("ks-media", "local/wp-123")).toBe(getKsMediaUrl("local", "wp-123"));
    expect(getKsMediaUrl("local", "wp-123")).toMatch(/\/local\/wp-123$/);
    expect(getKsMediaUrl("workshop", "998877", "preview")).toMatch(
      /\/workshop\/998877\/preview$/,
    );
    expect(getKsMaterialUrl("mat/1")).toMatch(/\/file\/mat%2F1$/);
    expect(getSandboxArtifactUrl("art-9", "dark")).toMatch(/\/artifact\/art-9\?theme=dark$/);

    let capturedArgs: unknown = null;
    mockIPC((cmd, args) => {
      if (cmd === "wallpaper_engine_scan") {
        capturedArgs = args;
        return { detectedDirs: ["C:\\Steam"], items: [] };
      }
      throw new Error(`Unexpected command: ${cmd}`);
    });

    const res = await api.wallpaperEngineScan("D:\\Workshop\\431960");
    expect(res.detectedDirs).toEqual(["C:\\Steam"]);
    expect(capturedArgs).toEqual({ customDir: "D:\\Workshop\\431960" });
  });

  it("invokes home_dashboard_summary with camelCase payload keys", async () => {
    let capturedArgs: unknown = null;
    mockIPC((cmd, args) => {
      if (cmd === "home_dashboard_summary") {
        capturedArgs = args;
        return {
          coursesCount: 3,
          materialsCount: 12,
          plansCount: 2,
          artifactsCount: 5,
          activeTasksCount: 2,
          dueReviewCardsCount: 4,
          firstDueCourseId: "implicit",
          firstDueMaterialId: "single-file",
          firstDueStandalone: true,
          recentMaterials: [],
          recentArtifacts: [],
        };
      }
      throw new Error(`Unexpected command: ${cmd}`);
    });

    const summary = await api.homeDashboardSummary(15);
    expect(capturedArgs).toEqual({ recentLimit: 15 });
    expect(summary.coursesCount).toBe(3);
    expect(summary.materialsCount).toBe(12);
    expect(summary.dueReviewCardsCount).toBe(4);
    expect(summary.firstDueCourseId).toBe("implicit");
    expect(summary.firstDueMaterialId).toBe("single-file");
    expect(summary.firstDueStandalone).toBe(true);
  });
});
