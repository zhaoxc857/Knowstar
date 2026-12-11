import { useEffect, useRef, useState, type ChangeEvent, type FormEvent } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { AlertTriangle, CheckCircle2, FileUp, FolderOpen, Loader2, Package, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input, Label, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type SkillDetail } from "@/lib/ipc";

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
  const [importing, setImporting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [skippedScripts, setSkippedScripts] = useState<string[]>([]);
  const [successMsg, setSuccessMsg] = useState<string | null>(null);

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
      const res = await api.skillImportKsskill(picked.trim());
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

    const foundScripts = fileList
      .map((f) => f.webkitRelativePath || f.name)
      .filter((rel) => isExecutableScriptName(rel));

    setImporting(true);
    try {
      const text = await targetMd.text();
      const relParts = (targetMd.webkitRelativePath || targetMd.name)
        .replace(/\\/g, "/")
        .split("/")
        .filter(Boolean);
      const derivedFilename = relParts.length >= 2 ? `${relParts[0]}.md` : targetMd.name;
      const detail = await api.skillImportMd(text, derivedFilename);
      if (foundScripts.length > 0) {
        setWarnings([t("skills.scriptsDisabledWarning")]);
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
    setImporting(true);
    setError(null);
    try {
      const detail = await api.skillImportMd(markdown, filename.trim() || null);
      onImported(detail);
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

        <form onSubmit={(e) => void handleSubmit(e)} className="flex-1 space-y-4 overflow-y-auto p-5">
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
              onClick={() => folderRef.current?.click()}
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
            <Label htmlFor="skill-import-textarea">{t("skills.import.markdownLabel")}</Label>
            <Textarea
              id="skill-import-textarea"
              data-testid="skill-import-textarea"
              rows={11}
              className="font-mono text-xs"
              value={markdown}
              onChange={(e) => setMarkdown(e.target.value)}
              placeholder={t("skills.import.pastePlaceholder")}
            />
          </div>

          {(() => {
            const scriptsDisabledText = t("skills.scriptsDisabledWarning");
            const uniqueWarnings = Array.from(
              new Set(warnings.map((w) => w.trim()).filter(Boolean)),
            );
            const uniqueSkipped = Array.from(
              new Set(skippedScripts.map((s) => s.trim()).filter(Boolean)),
            );
            if (uniqueWarnings.length === 0 && uniqueSkipped.length === 0) {
              return null;
            }
            const isScriptDisabledWarn = (w: string) =>
              w === scriptsDisabledText ||
              w.includes("附带脚本已默认禁用") ||
              w.toLowerCase().includes("bundled scripts are disabled");
            const showScriptsHeader =
              uniqueSkipped.length > 0 || uniqueWarnings.some(isScriptDisabledWarn);
            const extraWarnings = showScriptsHeader
              ? uniqueWarnings.filter((w) => !isScriptDisabledWarn(w))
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
