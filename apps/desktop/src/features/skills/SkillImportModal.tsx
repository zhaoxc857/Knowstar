import { useEffect, useRef, useState, type ChangeEvent, type FormEvent } from "react";
import { FileUp, Loader2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input, Label, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import { api, type SkillDetail } from "@/lib/ipc";

export interface SkillImportModalProps {
  onClose: () => void;
  onImported: (detail: SkillDetail) => void;
}

export function SkillImportModal({ onClose, onImported }: SkillImportModalProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const fileRef = useRef<HTMLInputElement>(null);

  const [markdown, setMarkdown] = useState("");
  const [filename, setFilename] = useState("");
  const [loadedFileName, setLoadedFileName] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);
  const [error, setError] = useState<string | null>(null);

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
    const file = e.target.files?.[0];
    if (!file) return;
    const text = await file.text();
    setMarkdown(text);
    setFilename(file.name);
    setLoadedFileName(file.name);
    setError(null);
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
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4"
      data-testid="skill-import-backdrop"
      onClick={(e) => {
        if (e.target === e.currentTarget && !importing) onClose();
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        data-testid="skill-import-modal"
        className="flex max-h-[90vh] w-full max-w-xl flex-col overflow-hidden rounded-xl border border-border bg-card shadow-xl"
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
          <div className="flex flex-wrap items-center gap-3">
            <input
              ref={fileRef}
              type="file"
              accept=".md,.markdown,.txt"
              data-testid="skill-import-file-input"
              className="hidden"
              onChange={(e) => void handleFileChange(e)}
            />
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => fileRef.current?.click()}
            >
              <FileUp className="size-4" />
              {t("skills.import.chooseFile")}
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
