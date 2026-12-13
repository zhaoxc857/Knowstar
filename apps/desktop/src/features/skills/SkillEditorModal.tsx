import { useEffect, useState, type FormEvent } from "react";
import { Loader2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type SaveCustomSkillInput,
  type SkillDetail,
  type SkillScope,
  type SkillStage,
} from "@/lib/ipc";

const STAGES: SkillStage[] = [
  "learn",
  "any",
  "preview",
  "practice",
  "mistakes",
  "review",
  "research",
];
const SCOPES: SkillScope[] = [
  "course",
  "plan",
  "material",
  "section",
  "mistake",
  "paper",
  "research_project",
];
const OUTPUT_TYPES = [
  "document",
  "knowledge_points",
  "questions",
  "quiz",
  "flashcards",
  "mistake_classification",
  "mistake_variants",
] as const;

function structuredSchemaForOutputType(outputType: string): string | null {
  switch (outputType.trim()) {
    case "knowledge_points":
      return "knowledge_points_v1";
    case "questions":
    case "quiz":
    case "mistake_variants":
      return "questions_v1";
    case "flashcards":
      return "flashcards_v1";
    case "mistake_classification":
      return "mistake_classification_v1";
    case "grade_result":
      return "grade_result_v1";
    default:
      return null;
  }
}

function defaultSchemaHint(schema: string): string {
  switch (schema) {
    case "knowledge_points_v1":
      return '{"knowledgePoints": [{"title": "...", "summary": "...", "difficulty": 1, "importance": 3, "tags": ["..."], "chunkIds": ["..."], "prerequisites": []}]}';
    case "questions_v1":
      return '{"questions": [{"kind": "single_choice", "difficulty": "basic", "stem": "...", "options": ["..."], "answer_key": "...", "rubric": null, "explanation": "...", "tags": ["practice"]}]}';
    case "flashcards_v1":
      return '{"flashcards": [{"front": "...", "back": "...", "hint": null, "citations": ["..."], "tags": ["review"]}]}';
    case "mistake_classification_v1":
      return '{"error_type": "concept_unclear", "error_reason": "...", "diagnosis": "...", "kp_title": null}';
    default:
      return "{}";
  }
}

function buildDefaultPromptsForOutputType(outputType: string): Record<string, string> {
  const schema = structuredSchemaForOutputType(outputType);
  if (!schema) {
    return {
      "prompts/main.zh-CN.md.j2": DEFAULT_PROMPT_ZH,
      "prompts/main.en-US.md.j2": DEFAULT_PROMPT_EN,
    };
  }
  const sample = defaultSchemaHint(schema);
  return {
    "prompts/main.zh-CN.md.j2": `<!-- SYSTEM -->\n你是 KnowStar 智能学习助手。请基于提供的教材上下文生成严格符合 JSON Schema（${schema}）的结构化输出。\n- 输出语言：{{ out_lang }}\n- 仅返回合法 JSON，不要包含 Markdown 代码块或额外解释文字\n- 示例结构：${sample}\n\n<!-- USER -->\n资料上下文：\n{{ ctx.output.formattedContext }}\n\n{% if custom_prompt %}\n补充要求：\n{{ custom_prompt }}\n{% endif %}`,
    "prompts/main.en-US.md.j2": `<!-- SYSTEM -->\nYou are KnowStar's study assistant. Generate strict JSON matching schema ${schema} grounded in the provided context.\n- Language: {{ out_lang }}\n- Return ONLY valid JSON (no markdown fences or extra prose)\n- Schema shape: ${sample}\n\n<!-- USER -->\nSource context:\n{{ ctx.output.formattedContext }}\n\n{% if custom_prompt %}\nAdditional instructions:\n{{ custom_prompt }}\n{% endif %}`,
  };
}

const DEFAULT_PROMPT_ZH = `<!-- SYSTEM -->
你是 KnowStar 智能学习助手。请基于提供的教材上下文生成高质量学习内容。
- 输出语言：{{ out_lang }}
- 使用规范 Markdown 与 LaTeX 公式（$...$ / $$...$$）
- 关键事实请附带原文引用 [[cite:<chunkId>|p.<page>]]

<!-- USER -->
资料上下文：
{{ ctx.output.formattedContext }}

{% if custom_prompt %}
补充要求：
{{ custom_prompt }}
{% endif %}`;

const DEFAULT_PROMPT_EN = `<!-- SYSTEM -->
You are KnowStar's study assistant. Generate structured, accurate study material grounded in the provided context.
- Language: {{ out_lang }}
- Use clean Markdown and KaTeX math ($...$ / $$...$$)
- Attach inline citations [[cite:<chunkId>|p.<page>]] copied from [chunk:<chunkId>|p.<page>]

<!-- USER -->
Source context:
{{ ctx.output.formattedContext }}

{% if custom_prompt %}
Additional instructions:
{{ custom_prompt }}
{% endif %}`;

export function replaceYamlIdLine(yaml: string, newId: string): string {
  const safeId = JSON.stringify(newId);
  const lines = yaml.split(/\r?\n/);
  let replaced = false;
  const next = lines.map((line) => {
    if (!replaced && /^id:\s*/.test(line)) {
      replaced = true;
      return `id: ${safeId}`;
    }
    return line;
  });
  return next.join("\n");
}

function extractYamlDeclaredId(yaml: string): string | null {
  for (const line of yaml.split(/\r?\n/)) {
    const match = /^id:\s*(.+?)\s*$/.exec(line);
    if (!match) continue;
    let raw = match[1];
    if (raw.startsWith('"')) {
      try {
        const parsed: unknown = JSON.parse(raw);
        if (typeof parsed === "string" && parsed.trim()) return parsed.trim();
      } catch {
        // Fall through to manual unquote
      }
    }
    if (
      (raw.startsWith("'") && raw.endsWith("'") && raw.length >= 2) ||
      (raw.startsWith('"') && raw.endsWith('"') && raw.length >= 2)
    ) {
      raw = raw.slice(1, -1);
    } else {
      raw = raw.replace(/\s+#.*$/, "");
    }
    return raw.trim() || null;
  }
  return null;
}

function replaceYamlNameBlock(yaml: string, nameZh: string, nameEn: string): string {
  const lines = yaml.split(/\r?\n/);
  const nameIdx = lines.findIndex((line) => /^name:\s*(?:#.*)?$/.test(line) || /^name:\s+\S/.test(line));
  if (nameIdx === -1) {
    return yaml;
  }

  const nameLine = lines[nameIdx];
  const isInlineScalar = /^name:\s+\S/.test(nameLine) && !/^name:\s*#/.test(nameLine);
  if (isInlineScalar) {
    lines.splice(
      nameIdx,
      1,
      "name:",
      `  zh-CN: ${JSON.stringify(nameZh)}`,
      `  en-US: ${JSON.stringify(nameEn)}`,
    );
    return lines.join("\n");
  }

  let blockEnd = nameIdx + 1;
  let indent = "  ";
  let zhIdx = -1;
  let enIdx = -1;
  while (blockEnd < lines.length) {
    const line = lines[blockEnd];
    if (line.trim() === "" || /^\s*#/.test(line)) {
      if (line.trim() !== "" && !/^\s+/.test(line)) {
        break;
      }
      blockEnd += 1;
      continue;
    }
    const indentMatch = line.match(/^(\s+)/);
    if (!indentMatch) {
      break;
    }
    indent = indentMatch[1];
    if (/^\s+['"]?zh-CN['"]?\s*:/.test(line)) {
      zhIdx = blockEnd;
    } else if (/^\s+['"]?en-US['"]?\s*:/.test(line)) {
      enIdx = blockEnd;
    }
    blockEnd += 1;
  }

  if (zhIdx !== -1) {
    lines[zhIdx] = `${indent}zh-CN: ${JSON.stringify(nameZh)}`;
  }
  if (enIdx !== -1) {
    lines[enIdx] = `${indent}en-US: ${JSON.stringify(nameEn)}`;
  }

  const missing: string[] = [];
  if (zhIdx === -1) missing.push(`${indent}zh-CN: ${JSON.stringify(nameZh)}`);
  if (enIdx === -1) missing.push(`${indent}en-US: ${JSON.stringify(nameEn)}`);
  if (missing.length > 0) {
    lines.splice(nameIdx + 1, 0, ...missing);
  }

  return lines.join("\n");
}

function isSimpleTwoStepVisualSkill(detail: SkillDetail): boolean {
  const keys = Object.keys(detail.promptTemplates);
  const isTwoStep =
    detail.steps.length === 2 &&
    detail.steps[0]?.use === "retrieve" &&
    detail.steps[1]?.use === "llm";
  if (!isTwoStep) return false;
  const isBilingual =
    keys.length === 2 &&
    keys.includes("prompts/main.zh-CN.md.j2") &&
    keys.includes("prompts/main.en-US.md.j2");
  const isUnifiedSkillMd = keys.length === 1 && keys[0] === "prompts/skill.md.j2";
  return isBilingual || isUnifiedSkillMd;
}

function buildVisualSkillYaml(opts: {
  id: string;
  version: string;
  stage: string;
  scopes: string[];
  nameZh: string;
  nameEn: string;
  descZh: string;
  descEn: string;
  detailEnabled: boolean;
  outputType: string;
  promptRef: string;
}): string {
  const fallbackId = opts.id.trim() || "custom.my-skill";
  const ver = opts.version.trim() || "1.0.0";
  const nZh = opts.nameZh.trim() || opts.nameEn.trim() || fallbackId;
  const nEn = opts.nameEn.trim() || opts.nameZh.trim() || fallbackId;
  const dZh = opts.descZh.trim() || nZh;
  const dEn = opts.descEn.trim() || nEn;
  const outType = opts.outputType.trim() || "document";
  const schema = structuredSchemaForOutputType(outType);
  const scopeList = opts.scopes.length > 0 ? opts.scopes : ["course", "material"];
  const detailBlock = opts.detailEnabled
    ? `\n  detail:\n    type: enum\n    values:\n      - brief\n      - standard\n      - deep\n    default: "standard"`
    : "";
  const stepOutputLines = schema
    ? [`    output:`, `      format: json`, `      schema: ${schema}`]
    : [`    output:`, `      format: ks-markdown`];
  return [
    `id: ${JSON.stringify(fallbackId)}`,
    `version: ${JSON.stringify(ver)}`,
    `name:`,
    `  zh-CN: ${JSON.stringify(nZh)}`,
    `  en-US: ${JSON.stringify(nEn)}`,
    `description:`,
    `  zh-CN: ${JSON.stringify(dZh)}`,
    `  en-US: ${JSON.stringify(dEn)}`,
    `stage: ${JSON.stringify(opts.stage)}`,
    `scope:`,
    ...scopeList.map((s) => `  - ${JSON.stringify(s)}`),
    `params:`,
    `  out_lang:`,
    `    type: lang`,
    `    default: "@ui"`,
    `  custom_prompt:`,
    `    type: text`,
    `    optional: true${detailBlock}`,
    `steps:`,
    `  - id: ctx`,
    `    use: retrieve`,
    `    with:`,
    `      top_k: 24`,
    `      include_neighbors: true`,
    `  - id: run`,
    `    use: llm`,
    `    role: main`,
    `    prompt: ${JSON.stringify(opts.promptRef)}`,
    ...stepOutputLines,
    `output:`,
    `  type: ${JSON.stringify(outType)}`,
    `  from: "{{ run.output }}"`,
  ].join("\n");
}

export interface SkillEditorModalProps {
  mode: "create" | "edit" | "duplicate";
  initialSkill?: SkillDetail | null;
  onClose: () => void;
  onSaved: (detail: SkillDetail) => void;
}

export function SkillEditorModal({
  mode,
  initialSkill,
  onClose,
  onSaved,
}: SkillEditorModalProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();

  const initialSuggestedId =
    mode === "duplicate" && initialSkill
      ? `${initialSkill.id.replace(/^(?:ks|community)\./, "custom.")}-custom`
      : mode === "edit" && initialSkill
        ? initialSkill.id
        : "";

  const startInAdvancedYaml = Boolean(
    initialSkill && !isSimpleTwoStepVisualSkill(initialSkill),
  );

  const initialNameZh = initialSkill
    ? mode === "duplicate"
      ? `${initialSkill.name["zh-CN"] ?? initialSkill.id}（自定义）`
      : (initialSkill.name["zh-CN"] ?? "")
    : "";
  const initialNameEn = initialSkill
    ? mode === "duplicate"
      ? `${initialSkill.name["en-US"] ?? initialSkill.id} (Custom)`
      : (initialSkill.name["en-US"] ?? "")
    : "";

  const [id, setId] = useState(initialSuggestedId);
  const [version, setVersion] = useState(initialSkill?.version ?? "1.0.0");
  const [stage, setStage] = useState<string>(initialSkill?.stage ?? "learn");
  const [scopes, setScopes] = useState<string[]>(
    initialSkill?.scope ?? ["course", "plan", "material", "section"],
  );
  const [nameZh, setNameZh] = useState(initialNameZh);
  const [nameEn, setNameEn] = useState(initialNameEn);
  const [descZh, setDescZh] = useState(initialSkill?.description["zh-CN"] ?? "");
  const [descEn, setDescEn] = useState(initialSkill?.description["en-US"] ?? "");
  const [detailEnabled, setDetailEnabled] = useState(
    Boolean(initialSkill?.params && "detail" in initialSkill.params),
  );
  const [outputType, setOutputType] = useState(initialSkill?.outputType ?? "document");
  const [advancedYaml, setAdvancedYaml] = useState(startInAdvancedYaml);
  const [visualDirty, setVisualDirty] = useState(false);
  const [promptsDirty, setPromptsDirty] = useState(Boolean(initialSkill));
  const [definitionYaml, setDefinitionYaml] = useState(() => {
    if (!initialSkill) return "";
    if (mode !== "duplicate") return initialSkill.definitionYaml;
    return replaceYamlNameBlock(
      replaceYamlIdLine(initialSkill.definitionYaml, initialSuggestedId),
      initialNameZh,
      initialNameEn,
    );
  });
  const [promptTemplates, setPromptTemplates] = useState<Record<string, string>>(() => {
    if (initialSkill && Object.keys(initialSkill.promptTemplates).length > 0) {
      return { ...initialSkill.promptTemplates };
    }
    return {
      "prompts/main.zh-CN.md.j2": DEFAULT_PROMPT_ZH,
      "prompts/main.en-US.md.j2": DEFAULT_PROMPT_EN,
    };
  });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !saving) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose, saving]);

  const toggleScope = (sc: SkillScope) => {
    setVisualDirty(true);
    setScopes((prev) =>
      prev.includes(sc) ? prev.filter((item) => item !== sc) : [...prev, sc],
    );
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (saving) return;
    setSaving(true);
    setError(null);
    try {
      const payload: SaveCustomSkillInput = advancedYaml
        ? {
            slug: mode === "edit" && initialSkill ? initialSkill.id : null,
            definitionYaml,
            promptTemplates,
            enabled: mode === "edit" && initialSkill ? initialSkill.enabled : true,
          }
        : {
            slug: mode === "edit" && initialSkill ? initialSkill.id : null,
            id: id.trim(),
            version: version.trim() || "1.0.0",
            stage,
            scope: scopes,
            name: {
              "zh-CN": nameZh.trim(),
              "en-US": nameEn.trim(),
            },
            description: {
              "zh-CN": descZh.trim(),
              "en-US": descEn.trim(),
            },
            detailEnabled,
            outputType: outputType.trim() || "document",
            promptTemplates,
            enabled: mode === "edit" && initialSkill ? initialSkill.enabled : true,
          };

      const saved = await api.skillSaveCustom(payload);
      onSaved(saved);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setSaving(false);
    }
  };

  const title =
    mode === "edit"
      ? t("skills.editor.editTitle")
      : mode === "duplicate"
        ? t("skills.editor.duplicateTitle")
        : t("skills.editor.createTitle");

  const templateEntries = Object.entries(promptTemplates).sort(([a], [b]) =>
    a.localeCompare(b),
  );

  return (
    <div
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      data-testid="skill-editor-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget && !saving) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        data-testid="skill-editor-modal"
        className="ks-glass-dense flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-2xl border"
      >
        <div className="flex items-center justify-between border-b border-border px-5 py-3.5">
          <h2 className="text-base font-semibold">{title}</h2>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            disabled={saving}
            onClick={onClose}
            aria-label={t("common.cancel")}
          >
            <X className="size-4" />
          </Button>
        </div>

        <form onSubmit={(e) => void handleSubmit(e)} className="flex-1 space-y-4 overflow-y-auto p-5">
          <div className="flex items-center justify-between rounded-lg border border-border bg-muted/30 px-3 py-2">
            <label className="flex cursor-pointer items-center gap-2 text-xs font-medium">
              <input
                type="checkbox"
                data-testid="skill-editor-yaml-toggle"
                checked={advancedYaml}
                onChange={(e) => {
                  const next = e.target.checked;
                  setAdvancedYaml(next);
                  if (next) {
                    if (initialSkill && !isSimpleTwoStepVisualSkill(initialSkill)) {
                      if (visualDirty || !definitionYaml.trim()) {
                        const baseYaml = definitionYaml.trim()
                          ? definitionYaml
                          : initialSkill.definitionYaml;
                        setDefinitionYaml(
                          replaceYamlNameBlock(
                            replaceYamlIdLine(baseYaml, id.trim() || initialSuggestedId),
                            nameZh.trim() || initialNameZh,
                            nameEn.trim() || initialNameEn,
                          ),
                        );
                        setVisualDirty(false);
                      }
                    } else if (!definitionYaml.trim() || visualDirty) {
                      const hasBilingual =
                        "prompts/main.zh-CN.md.j2" in promptTemplates ||
                        "prompts/main.en-US.md.j2" in promptTemplates;
                      const promptRef = hasBilingual
                        ? "prompts/main.{{ out_lang }}.md.j2"
                        : "prompts/skill.md.j2" in promptTemplates
                          ? "prompts/skill.md.j2"
                          : (Object.keys(promptTemplates)[0] ??
                            "prompts/main.{{ out_lang }}.md.j2");
                      setDefinitionYaml(
                        buildVisualSkillYaml({
                          id,
                          version,
                          stage,
                          scopes,
                          nameZh,
                          nameEn,
                          descZh,
                          descEn,
                          detailEnabled,
                          outputType,
                          promptRef,
                        }),
                      );
                      setVisualDirty(false);
                    }
                  } else {
                    const declaredId = extractYamlDeclaredId(definitionYaml);
                    if (declaredId) {
                      setId(declaredId);
                    }
                  }
                }}
              />
              <span>{t("skills.editor.advancedYamlToggle")}</span>
            </label>
          </div>

          {!advancedYaml ? (
            <>
              <div className="grid gap-3 sm:grid-cols-3">
                <div className="space-y-1.5 sm:col-span-2">
                  <Label htmlFor="skill-editor-slug">{t("skills.editor.slugLabel")}</Label>
                  <Input
                    id="skill-editor-slug"
                    data-testid="skill-editor-slug"
                    value={id}
                    onChange={(e) => {
                      setVisualDirty(true);
                      setId(e.target.value);
                    }}
                    placeholder={t("skills.editor.slugPlaceholder")}
                    required
                  />
                </div>
                <div className="space-y-1.5">
                  <Label htmlFor="skill-editor-version">{t("skills.editor.versionLabel")}</Label>
                  <Input
                    id="skill-editor-version"
                    value={version}
                    onChange={(e) => {
                      setVisualDirty(true);
                      setVersion(e.target.value);
                    }}
                  />
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label htmlFor="skill-editor-stage">{t("skills.editor.stageLabel")}</Label>
                  <Select
                    id="skill-editor-stage"
                    data-testid="skill-editor-stage"
                    value={stage}
                    onChange={(e) => {
                      setVisualDirty(true);
                      setStage(e.target.value);
                    }}
                  >
                    {STAGES.map((st) => (
                      <option key={st} value={st}>
                        {t(`skills.stages.${st}`)}
                      </option>
                    ))}
                  </Select>
                </div>
                <div className="space-y-1.5">
                  <Label htmlFor="skill-editor-output-type">{t("skills.editor.outputTypeLabel")}</Label>
                  <Select
                    id="skill-editor-output-type"
                    data-testid="skill-editor-output-type"
                    value={outputType}
                    onChange={(e) => {
                      const nextType = e.target.value;
                      setVisualDirty(true);
                      setOutputType(nextType);
                      if (mode === "create" && !promptsDirty) {
                        setPromptTemplates(buildDefaultPromptsForOutputType(nextType));
                      }
                    }}
                  >
                    {OUTPUT_TYPES.map((ot) => (
                      <option key={ot} value={ot}>
                        {t(`skills.editor.outputTypes.${ot}`)}
                      </option>
                    ))}
                    {!OUTPUT_TYPES.includes(outputType as (typeof OUTPUT_TYPES)[number]) && (
                      <option value={outputType}>{outputType}</option>
                    )}
                  </Select>
                </div>
              </div>

              <div className="space-y-1.5">
                <Label>{t("skills.editor.scopeLabel")}</Label>
                <div className="flex flex-wrap gap-3 pt-1">
                  {SCOPES.map((sc) => (
                    <label key={sc} className="flex cursor-pointer items-center gap-1.5 text-xs">
                      <input
                        type="checkbox"
                        data-testid={`skill-editor-scope-${sc}`}
                        checked={scopes.includes(sc)}
                        onChange={() => toggleScope(sc)}
                      />
                      <span>{t(`skills.scopes.${sc}`)}</span>
                    </label>
                  ))}
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label htmlFor="skill-editor-name-zh">{t("skills.editor.nameZhLabel")}</Label>
                  <Input
                    id="skill-editor-name-zh"
                    data-testid="skill-editor-name-zh"
                    value={nameZh}
                    onChange={(e) => {
                      setVisualDirty(true);
                      setNameZh(e.target.value);
                    }}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label htmlFor="skill-editor-name-en">{t("skills.editor.nameEnLabel")}</Label>
                  <Input
                    id="skill-editor-name-en"
                    data-testid="skill-editor-name-en"
                    value={nameEn}
                    onChange={(e) => {
                      setVisualDirty(true);
                      setNameEn(e.target.value);
                    }}
                  />
                </div>
              </div>

              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1.5">
                  <Label htmlFor="skill-editor-desc-zh">{t("skills.editor.descZhLabel")}</Label>
                  <Input
                    id="skill-editor-desc-zh"
                    data-testid="skill-editor-desc-zh"
                    value={descZh}
                    onChange={(e) => {
                      setVisualDirty(true);
                      setDescZh(e.target.value);
                    }}
                  />
                </div>
                <div className="space-y-1.5">
                  <Label htmlFor="skill-editor-desc-en">{t("skills.editor.descEnLabel")}</Label>
                  <Input
                    id="skill-editor-desc-en"
                    data-testid="skill-editor-desc-en"
                    value={descEn}
                    onChange={(e) => {
                      setVisualDirty(true);
                      setDescEn(e.target.value);
                    }}
                  />
                </div>
              </div>

              <label className="flex cursor-pointer items-center gap-2 text-xs">
                <input
                  type="checkbox"
                  data-testid="skill-editor-detail-toggle"
                  checked={detailEnabled}
                  onChange={(e) => {
                    setVisualDirty(true);
                    setDetailEnabled(e.target.checked);
                  }}
                />
                <span>{t("skills.editor.detailToggleLabel")}</span>
              </label>
            </>
          ) : (
            <div className="space-y-1.5">
              <Label htmlFor="skill-editor-yaml">{t("skills.editor.yamlLabel")}</Label>
              <Textarea
                id="skill-editor-yaml"
                data-testid="skill-editor-yaml-textarea"
                rows={10}
                className="font-mono text-xs"
                value={definitionYaml}
                onChange={(e) => setDefinitionYaml(e.target.value)}
              />
            </div>
          )}

          <div className="space-y-3 border-t border-border pt-3">
            <h3 className="text-sm font-medium">{t("skills.editor.promptTemplatesTitle")}</h3>
            {templateEntries.map(([key, val]) => {
              const labelText =
                key === "prompts/main.zh-CN.md.j2"
                  ? t("skills.editor.promptZhLabel")
                  : key === "prompts/main.en-US.md.j2"
                    ? t("skills.editor.promptEnLabel")
                    : key === "prompts/skill.md.j2"
                      ? t("skills.editor.promptUnifiedLabel")
                      : key;
              return (
                <div key={key} className="space-y-1">
                  <Label className="text-xs text-muted-foreground">{labelText}</Label>
                  <Textarea
                    data-testid={`skill-editor-template-${key}`}
                    rows={5}
                    className="font-mono text-xs"
                    value={val}
                    onChange={(e) => {
                      setPromptsDirty(true);
                      setPromptTemplates((prev) => ({
                        ...prev,
                        [key]: e.target.value,
                      }));
                    }}
                  />
                </div>
              );
            })}
          </div>

          {error && (
            <div
              role="alert"
              data-testid="skill-editor-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {error}
            </div>
          )}

          <div className="flex justify-end gap-2 border-t border-border pt-3">
            <Button type="button" variant="outline" size="sm" disabled={saving} onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" size="sm" data-testid="skill-editor-save" disabled={saving}>
              {saving && <Loader2 className="size-3.5 animate-spin" />}
              {saving ? t("skills.editor.saving") : t("skills.editor.saveAction")}
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}
