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

const STAGES: SkillStage[] = ["learn", "any", "preview", "practice", "mistakes", "review"];
const SCOPES: SkillScope[] = ["course", "plan", "material", "section", "mistake"];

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

function replaceYamlIdLine(yaml: string, newId: string): string {
  const lines = yaml.split(/\r?\n/);
  let replaced = false;
  const next = lines.map((line) => {
    if (!replaced && /^id:\s*/.test(line)) {
      replaced = true;
      return `id: ${newId}`;
    }
    return line;
  });
  return next.join("\n");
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
  return (
    keys.length === 2 &&
    keys.includes("prompts/main.zh-CN.md.j2") &&
    keys.includes("prompts/main.en-US.md.j2") &&
    detail.steps.length === 2 &&
    detail.steps[0]?.use === "retrieve" &&
    detail.steps[1]?.use === "llm"
  );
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
  const scopeList = opts.scopes.length > 0 ? opts.scopes : ["course", "material"];
  const detailBlock = opts.detailEnabled
    ? `\n  detail:\n    type: enum\n    values:\n      - brief\n      - standard\n      - deep\n    default: "standard"`
    : "";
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
    `    output:`,
    `      format: ks-markdown`,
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
      ? `${initialSkill.id.replace(/^ks\./, "custom.")}-custom`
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
            definitionYaml:
              mode === "duplicate" && initialSkill && id.trim() !== initialSuggestedId
                ? replaceYamlIdLine(definitionYaml, id.trim())
                : definitionYaml,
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
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4"
      data-testid="skill-editor-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget && !saving) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        data-testid="skill-editor-modal"
        className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-border bg-card shadow-xl"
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
                  if (next && (!definitionYaml.trim() || visualDirty)) {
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
                  <Input
                    id="skill-editor-output-type"
                    value={outputType}
                    onChange={(e) => {
                      setVisualDirty(true);
                      setOutputType(e.target.value);
                    }}
                  />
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
                    : key;
              return (
                <div key={key} className="space-y-1">
                  <Label className="text-xs text-muted-foreground">{labelText}</Label>
                  <Textarea
                    data-testid={`skill-editor-template-${key}`}
                    rows={5}
                    className="font-mono text-xs"
                    value={val}
                    onChange={(e) =>
                      setPromptTemplates((prev) => ({
                        ...prev,
                        [key]: e.target.value,
                      }))
                    }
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
