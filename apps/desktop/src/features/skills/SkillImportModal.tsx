import { useEffect, useRef, useState, type ChangeEvent, type DragEvent, type FormEvent } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AlertTriangle,
  CheckCircle2,
  FileUp,
  FolderOpen,
  Globe,
  Loader2,
  Package,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type SkillDetail, type SkillImportMdOptions } from "@/lib/ipc";
import { cn } from "@/lib/utils";

const EXECUTABLE_SCRIPT_EXTENSIONS = new Set([
  "py",
  "sh",
  "bash",
  "zsh",
  "ps1",
  "bat",
  "cmd",
  "js",
  "mjs",
  "cjs",
  "ts",
  "exe",
  "dll",
  "so",
  "dylib",
]);

function isExecutableScriptName(name: string): boolean {
  const dot = name.lastIndexOf(".");
  if (dot < 0) return false;
  return EXECUTABLE_SCRIPT_EXTENSIONS.has(name.slice(dot + 1).toLowerCase());
}

const GENERIC_SKILL_FOLDER_NAMES = new Set(["skill", "skills", "readme", "index"]);
const MAX_CLIENT_REFERENCE_BYTES = 32 * 1024;
export const MAX_SKILL_MD_BYTES = 512 * 1024;

export const SKILL_WARNING_SCRIPTS_DISABLED = "skill_scripts_disabled";
export const SKILL_WARNING_VISION_SECURITY = "skill_vision_step_security";
export const SKILL_WARNING_REFERENCES_TRUNCATED = "skill_references_truncated";

export function normalizeSkillPackageWarningCode(raw: string): string {
  const trimmed = raw.trim();
  if (!trimmed) return "";
  const lower = trimmed.toLowerCase();
  if (
    trimmed === SKILL_WARNING_SCRIPTS_DISABLED ||
    trimmed.startsWith(`${SKILL_WARNING_SCRIPTS_DISABLED}:`) ||
    trimmed.startsWith(`${SKILL_WARNING_SCRIPTS_DISABLED}：`) ||
    trimmed.includes("附带脚本已默认禁用") ||
    lower.includes("bundled scripts are disabled")
  ) {
    return SKILL_WARNING_SCRIPTS_DISABLED;
  }
  if (
    trimmed === SKILL_WARNING_VISION_SECURITY ||
    trimmed.includes("vision 图像读取步骤") ||
    lower.includes("vision image reading")
  ) {
    return SKILL_WARNING_VISION_SECURITY;
  }
  if (
    trimmed === SKILL_WARNING_REFERENCES_TRUNCATED ||
    trimmed.includes("32 KB") && (trimmed.includes("截断") || lower.includes("truncated"))
  ) {
    return SKILL_WARNING_REFERENCES_TRUNCATED;
  }
  return trimmed;
}

export function detectVisionInSkillMd(md: string): boolean {
  const normalized = md.replace(/\r\n/g, "\n").trimStart();
  if (!normalized.startsWith("---")) return false;
  const rest = normalized.slice(3);
  const endIdx = rest.search(/\n(?:---|\.\.\.)\s*(?:\n|$)/);
  if (endIdx < 0) return false;
  const fm = rest.slice(0, endIdx);
  return /(?:^|[{,\s])(?:role|use)\s*:\s*['"]?vision['"]?(?:\s*(?:[#},]|$))/im.test(fm);
}

export interface SkillImportModalProps {
  onClose: () => void;
  onImported: (detail: SkillDetail, opts?: { keepOpen?: boolean }) => void;
}

export function SkillImportModal({ onClose, onImported }: SkillImportModalProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const fileRef = useRef<HTMLInputElement>(null);
  const folderRef = useRef<HTMLInputElement>(null);

  const [markdown, setMarkdown] = useState("");
  const [filename, setFilename] = useState("");
  const [loadedFileName, setLoadedFileName] = useState<string | null>(null);
  const [urlInput, setUrlInput] = useState("");
  const [stageOverride, setStageOverride] = useState("");
  const [overwrite, setOverwrite] = useState(false);
  const [dragging, setDragging] = useState(false);
  const [importing, setImporting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [skippedScripts, setSkippedScripts] = useState<string[]>([]);
  const [successMsg, setSuccessMsg] = useState<string | null>(null);

  const buildImportOptions = (): SkillImportMdOptions | undefined => {
    const trimmedStage = stageOverride.trim();
    if (!overwrite && !trimmedStage) return undefined;
    return {
      ...(trimmedStage ? { stageOverride: trimmedStage } : {}),
      ...(overwrite ? { overwrite: true } : {}),
    };
  };

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !importing) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [importing, onClose]);

  const handleFileChange = async (e: ChangeEvent<HTMLInputElement>) => {
    const inputEl = e.target;
    const file = inputEl.files?.[0];
    inputEl.value = "";
    if (!file) return;
    if (file.size > MAX_SKILL_MD_BYTES) {
      setError(
        errorText({
          code: "invalid_input",
          message: "SKILL.md exceeds maximum size (512 KiB)",
        }),
      );
      setWarnings([]);
      setSkippedScripts([]);
      setSuccessMsg(null);
      return;
    }
    const text = await file.text();
    setMarkdown(text);
    setFilename(file.name);
    setLoadedFileName(file.name);
    setError(null);
    setWarnings([]);
    setSkippedScripts([]);
    setSuccessMsg(null);
  };

  const localizedSkillName = (detail: SkillDetail) =>
    detail.name[i18n.language] ?? detail.name["en-US"] ?? detail.name["zh-CN"] ?? detail.id;

  const handleImportKsskill = async () => {
    if (importing) return;
    setError(null);
    setWarnings([]);
    setSkippedScripts([]);
    setSuccessMsg(null);
    try {
      const selected = await open({
        multiple: false,
        filters: [{ name: "KnowStar Skill Package", extensions: ["ksskill"] }],
      });
      const picked = Array.isArray(selected) ? selected[0] : selected;
      if (typeof picked !== "string" || !picked.trim()) return;

      setImporting(true);
      const res = await api.skillImportKsskill(picked.trim(), overwrite ? true : undefined);
      if (res.warnings.length > 0 || res.skippedScripts.length > 0) {
        setWarnings(res.warnings);
        setSkippedScripts(res.skippedScripts);
        setSuccessMsg(t("skills.importKsskillSuccess", { name: localizedSkillName(res.skill) }));
        onImported(res.skill, { keepOpen: true });
      } else {
        onImported(res.skill);
      }
    } catch (err) {
      setError(errorText(err));
    } finally {
      setImporting(false);
    }
  };

  const handleChooseFolder = async () => {
    if (importing) return;
    setError(null);
    setWarnings([]);
    setSkippedScripts([]);
    setSuccessMsg(null);
    try {
      const selected = await open({ directory: true, multiple: false });
      const picked = Array.isArray(selected) ? selected[0] : selected;
      if (typeof picked !== "string" || !picked.trim()) return;
      setImporting(true);
      const res = await api.skillImportFolder(picked.trim(), overwrite ? true : undefined);
      if (res.warnings.length > 0 || res.skippedScripts.length > 0) {
        setWarnings(res.warnings);
        setSkippedScripts(res.skippedScripts);
        setSuccessMsg(t("skills.importKsskillSuccess", { name: localizedSkillName(res.skill) }));
        onImported(res.skill, { keepOpen: true });
      } else {
        onImported(res.skill);
      }
    } catch (err) {
      // Fallback to browser webkitdirectory input if native dialog is unavailable
      if (typeof window !== "undefined" && !("__TAURI_INTERNALS__" in window)) {
        folderRef.current?.click();
      } else {
        setError(errorText(err));
      }
    } finally {
      setImporting(false);
    }
  };

  const handleImportUrl = async () => {
    const trimmed = urlInput.trim();
    if (!trimmed || importing) return;
    setError(null);
    setWarnings([]);
    setSkippedScripts([]);
    setSuccessMsg(null);
    setImporting(true);
    try {
      const res = await api.skillImportFromUrl(trimmed, buildImportOptions());
      if (res.warnings.length > 0 || res.skippedScripts.length > 0) {
        setWarnings(res.warnings);
        setSkippedScripts(res.skippedScripts);
        setSuccessMsg(t("skills.importKsskillSuccess", { name: localizedSkillName(res.skill) }));
        onImported(res.skill, { keepOpen: true });
      } else {
        onImported(res.skill);
      }
    } catch (err) {
      setError(errorText(err));
    } finally {
      setImporting(false);
    }
  };

  const handleDrop = async (e: DragEvent<HTMLFormElement>) => {
    e.preventDefault();
    setDragging(false);
    if (importing) return;
    const dropped = Array.from(e.dataTransfer?.files ?? []);
    const mdFile = dropped.find((f) => /\.(md|markdown|txt)$/i.test(f.name));
    if (!mdFile) return;
    if (mdFile.size > MAX_SKILL_MD_BYTES) {
      setError(
        errorText({
          code: "invalid_input",
          message: "SKILL.md exceeds maximum size (512 KiB)",
        }),
      );
      setWarnings([]);
      setSkippedScripts([]);
      setSuccessMsg(null);
      return;
    }
    try {
      const text = await mdFile.text();
      setMarkdown(text);
      setFilename(mdFile.name);
      setLoadedFileName(mdFile.name);
      setError(null);
      setWarnings([]);
      setSkippedScripts([]);
      setSuccessMsg(null);
    } catch (err) {
      setError(errorText(err));
    }
  };

  const handleFolderChange = async (e: ChangeEvent<HTMLInputElement>) => {
    const fileList = Array.from(e.target.files ?? []);
    e.target.value = "";
    if (fileList.length === 0 || importing) return;

    setError(null);
    setWarnings([]);
    setSkippedScripts([]);
    setSuccessMsg(null);

    const skillMdFiles = fileList.filter((f) => {
      const rel = (f.webkitRelativePath || f.name).replace(/\\/g, "/");
      const base = rel.split("/").pop() ?? f.name;
      return base.toLowerCase() === "skill.md";
    });
    skillMdFiles.sort((a, b) => {
      const da = (a.webkitRelativePath || a.name).split("/").length;
      const db = (b.webkitRelativePath || b.name).split("/").length;
      return da - db;
    });

    const targetMd = skillMdFiles[0];
    if (!targetMd) {
      setError(errorText({ code: "skill_invalid", message: "No SKILL.md found in selected folder" }));
      return;
    }
    if (targetMd.size > MAX_SKILL_MD_BYTES) {
      setError(
        errorText({
          code: "invalid_input",
          message: "SKILL.md exceeds maximum size (512 KiB)",
        }),
      );
      return;
    }

    const foundScripts = fileList
      .map((f) => f.webkitRelativePath || f.name)
      .filter((rel) => isExecutableScriptName(rel));

    setImporting(true);
    try {
      let text = await targetMd.text();
      const targetRel = (targetMd.webkitRelativePath || targetMd.name).replace(/\\/g, "/");
      const relParts = targetRel.split("/").filter(Boolean);
      const immediateParent = relParts.length >= 2 ? relParts[relParts.length - 2] : null;
      const derivedFilename =
        immediateParent && !GENERIC_SKILL_FOLDER_NAMES.has(immediateParent.toLowerCase())
          ? `${immediateParent}.md`
          : targetMd.name;

      const basePrefix =
        relParts.length >= 2 ? `${relParts.slice(0, -1).join("/")}/` : "";
      const refFiles = fileList
        .filter((f) => {
          const rel = (f.webkitRelativePath || f.name).replace(/\\/g, "/");
          if (rel === targetRel) return false;
          const sub = basePrefix && rel.startsWith(basePrefix) ? rel.slice(basePrefix.length) : rel;
          const lower = sub.toLowerCase();
          return (
            (lower.startsWith("references/") || lower.startsWith("examples/")) &&
            /\.(md|markdown|txt)$/i.test(lower)
          );
        })
        .sort((a, b) =>
          (a.webkitRelativePath || a.name).localeCompare(b.webkitRelativePath || b.name),
        );

      const folderWarnings: string[] = [];
      let refBytes = 0;
      for (const rf of refFiles) {
        if (rf.size > MAX_SKILL_MD_BYTES) {
          folderWarnings.push("skill_references_truncated");
          break;
        }
        const rfText = (await rf.text()).trim();
        if (!rfText) continue;
        const rfRel = (rf.webkitRelativePath || rf.name).replace(/\\/g, "/");
        const section = `\n\n---\n\n## Bundled Reference: ${rfRel}\n\n${rfText}`;
        if (refBytes + section.length > MAX_CLIENT_REFERENCE_BYTES) {
          folderWarnings.push("skill_references_truncated");
          break;
        }
        text += section;
        refBytes += section.length;
      }

      const detail = await api.skillImportMd(text, derivedFilename, buildImportOptions());
      if (foundScripts.length > 0) {
        folderWarnings.unshift(SKILL_WARNING_SCRIPTS_DISABLED);
      }
      if (detectVisionInSkillMd(text)) {
        folderWarnings.push(SKILL_WARNING_VISION_SECURITY);
      }
      if (folderWarnings.length > 0 || foundScripts.length > 0) {
        setWarnings(folderWarnings);
        setSkippedScripts(foundScripts);
        setSuccessMsg(t("skills.importKsskillSuccess", { name: localizedSkillName(detail) }));
        onImported(detail, { keepOpen: true });
      } else {
        onImported(detail);
      }
    } catch (err) {
      setError(errorText(err));
    } finally {
      setImporting(false);
    }
  };

  const handleSubmit = async (e: FormEvent) => {
    e.preventDefault();
    if (importing) return;
    if (new TextEncoder().encode(markdown).length > MAX_SKILL_MD_BYTES) {
      setError(
        errorText({
          code: "invalid_input",
          message: "SKILL.md exceeds maximum size (512 KiB)",
        }),
      );
      setWarnings([]);
      setSkippedScripts([]);
      setSuccessMsg(null);
      return;
    }
    setImporting(true);
    setError(null);
    setWarnings([]);
    setSkippedScripts([]);
    setSuccessMsg(null);
    try {
      const detail = await api.skillImportMd(
        markdown,
        filename.trim() || null,
        buildImportOptions(),
      );
      if (detectVisionInSkillMd(markdown)) {
        setWarnings([SKILL_WARNING_VISION_SECURITY]);
        setSuccessMsg(t("skills.importKsskillSuccess", { name: localizedSkillName(detail) }));
        onImported(detail, { keepOpen: true });
      } else {
        onImported(detail);
      }
    } catch (err) {
      setError(errorText(err));
    } finally {
      setImporting(false);
    }
  };

  return (
    <div
      className="ks-glass-backdrop fixed inset-0 z-50 flex items-center justify-center p-4"
      data-testid="skill-import-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget && !importing) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        data-testid="skill-import-modal"
        className="ks-glass-dense flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-2xl border"
      >
        <div className="flex items-center justify-between border-b border-border px-5 py-3.5">
          <div>
            <h2 className="text-base font-semibold">{t("skills.import.title")}</h2>
            <p className="mt-0.5 text-xs text-muted-foreground">{t("skills.import.desc")}</p>
          </div>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            disabled={importing}
            onClick={onClose}
            aria-label={t("common.cancel")}
          >
            <X className="size-4" />
          </Button>
        </div>

        <form
          onSubmit={(e) => void handleSubmit(e)}
          onDragOver={(e) => {
            e.preventDefault();
            if (!dragging) setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={(e) => void handleDrop(e)}
          className={cn(
            "flex-1 space-y-4 overflow-y-auto p-5 transition-colors",
            dragging && "bg-primary/5 ring-2 ring-inset ring-primary/40",
          )}
        >
          <div className="flex flex-wrap items-center gap-2">
            <input
              ref={fileRef}
              type="file"
              accept=".md,.markdown,.txt"
              data-testid="skill-import-file-input"
              className="hidden"
              onChange={(e) => void handleFileChange(e)}
            />
            <input
              ref={folderRef}
              type="file"
              multiple
              data-testid="skill-import-folder-input"
              className="hidden"
              {...({ webkitdirectory: "", directory: "" } as Record<string, string>)}
              onChange={(e) => void handleFolderChange(e)}
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={importing}
              onClick={() => fileRef.current?.click()}
            >
              <FileUp className="size-4" />
              {t("skills.import.chooseFile")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="skill-import-ksskill-btn"
              disabled={importing}
              onClick={() => void handleImportKsskill()}
            >
              <Package className="size-4" />
              {t("skills.importKsskillBtn")}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              data-testid="skill-import-folder-btn"
              disabled={importing}
              onClick={() => void handleChooseFolder()}
            >
              <FolderOpen className="size-4" />
              {t("skills.importFolderBtn")}
            </Button>
            {loadedFileName && (
              <span className="text-xs text-muted-foreground">
                {t("skills.import.selectedFile", { name: loadedFileName })}
              </span>
            )}
          </div>

          <div className="space-y-1.5 rounded-lg border border-border/80 bg-muted/20 p-3">
            <Label htmlFor="skill-import-url">{t("skills.import.urlLabel")}</Label>
            <div className="flex gap-2">
              <Input
                id="skill-import-url"
                data-testid="skill-import-url-input"
                value={urlInput}
                disabled={importing}
                onChange={(e) => setUrlInput(e.target.value)}
                placeholder={t("skills.import.urlPlaceholder")}
              />
              <Button
                type="button"
                variant="outline"
                size="sm"
                data-testid="skill-import-url-btn"
                disabled={importing || !urlInput.trim()}
                onClick={() => void handleImportUrl()}
                className="shrink-0"
              >
                <Globe className="size-3.5" />
                {t("skills.import.urlSubmit")}
              </Button>
            </div>
          </div>

          <div className="grid gap-3 sm:grid-cols-2">
            <div className="space-y-1">
              <Label htmlFor="skill-import-stage-override" className="text-xs">
                {t("skills.import.stageOverrideLabel")}
              </Label>
              <Select
                id="skill-import-stage-override"
                data-testid="skill-import-stage-override"
                value={stageOverride}
                disabled={importing}
                onChange={(e) => setStageOverride(e.target.value)}
                className="h-8 text-xs"
              >
                <option value="">{t("skills.import.stageAutoOption")}</option>
                {(["any", "learn", "preview", "practice", "mistakes", "review", "research"] as const).map(
                  (st) => (
                    <option key={st} value={st}>
                      {t(`skills.stages.${st}`)}
                    </option>
                  ),
                )}
              </Select>
            </div>
            <div className="flex items-end pb-1">
              <label className="flex cursor-pointer items-center gap-2 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  data-testid="skill-import-overwrite"
                  checked={overwrite}
                  disabled={importing}
                  onChange={(e) => setOverwrite(e.target.checked)}
                  className="size-4 accent-primary"
                />
                <span>{t("skills.import.overwriteLabel")}</span>
              </label>
            </div>
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="skill-import-filename">{t("skills.import.filenameLabel")}</Label>
            <Input
              id="skill-import-filename"
              data-testid="skill-import-filename"
              value={filename}
              onChange={(e) => setFilename(e.target.value)}
              placeholder={t("skills.import.filenamePlaceholder")}
            />
          </div>

          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <Label htmlFor="skill-import-textarea">{t("skills.import.markdownLabel")}</Label>
              <span className="text-[11px] text-muted-foreground">{t("skills.import.dropHint")}</span>
            </div>
            <Textarea
              id="skill-import-textarea"
              data-testid="skill-import-textarea"
              rows={9}
              className="font-mono text-xs"
              value={markdown}
              onChange={(e) => setMarkdown(e.target.value)}
              placeholder={t("skills.import.pastePlaceholder")}
            />
          </div>

          {(() => {
            const scriptsDisabledText = t("skills.packageWarnings.skill_scripts_disabled");
            const visionSecurityText = t("skills.packageWarnings.skill_vision_step_security");
            const refsTruncatedText = t("skills.packageWarnings.skill_references_truncated");
            const localizeWarning = (w: string): string => {
              const code = normalizeSkillPackageWarningCode(w);
              if (code === SKILL_WARNING_SCRIPTS_DISABLED) return scriptsDisabledText;
              if (code === SKILL_WARNING_VISION_SECURITY) return visionSecurityText;
              if (code === SKILL_WARNING_REFERENCES_TRUNCATED) return refsTruncatedText;
              return code;
            };
            const uniqueWarnings = Array.from(
              new Set(warnings.map((w) => localizeWarning(w)).filter(Boolean)),
            );
            const uniqueSkipped = Array.from(
              new Set(skippedScripts.map((s) => s.trim()).filter(Boolean)),
            );
            if (uniqueWarnings.length === 0 && uniqueSkipped.length === 0) {
              return null;
            }
            const showScriptsHeader =
              uniqueSkipped.length > 0 ||
              uniqueWarnings.includes(scriptsDisabledText);
            const extraWarnings = showScriptsHeader
              ? uniqueWarnings.filter((w) => w !== scriptsDisabledText)
              : uniqueWarnings;

            return (
              <div
                role="status"
                data-testid="skill-import-warnings"
                className="space-y-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-xs text-amber-900 dark:text-amber-200"
              >
                {successMsg && (
                  <div className="flex items-center gap-1.5 font-medium text-emerald-700 dark:text-emerald-300">
                    <CheckCircle2 className="size-4 shrink-0" />
                    <span>{successMsg}</span>
                  </div>
                )}
                <div className="flex items-start gap-2">
                  <AlertTriangle className="mt-0.5 size-4 shrink-0 text-amber-600 dark:text-amber-400" />
                  <div className="space-y-1">
                    {showScriptsHeader && (
                      <div className="font-semibold">{scriptsDisabledText}</div>
                    )}
                    {extraWarnings.map((w, idx) => (
                      <div key={idx}>{w}</div>
                    ))}
                    {uniqueSkipped.length > 0 && (
                      <div className="font-mono text-[11px]">
                        {t("skills.skippedScriptsLabel", {
                          scripts: uniqueSkipped.join(", "),
                        })}
                      </div>
                    )}
                  </div>
                </div>
                <div className="flex justify-end">
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    data-testid="skill-import-warnings-close"
                    onClick={onClose}
                  >
                    {t("common.close")}
                  </Button>
                </div>
              </div>
            );
          })()}

          {error && (
            <div
              role="alert"
              data-testid="skill-import-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {error}
            </div>
          )}

          <div className="flex justify-end gap-2 border-t border-border pt-3">
            <Button type="button" variant="outline" size="sm" disabled={importing} onClick={onClose}>
              {t("common.cancel")}
            </Button>
            <Button
              type="submit"
              size="sm"
              data-testid="skill-import-submit"
              disabled={importing}
            >
              {importing && <Loader2 className="size-3.5 animate-spin" />}
              {importing ? t("skills.import.importing") : t("skills.import.submitAction")}
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}
