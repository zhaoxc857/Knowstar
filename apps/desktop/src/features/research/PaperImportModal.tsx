import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { CheckCircle2, FileUp, FolderOpen, Info, Loader2, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/card";
import { Input, Label, Select, Textarea } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type BatchPaperImportResult,
  type PaperIngestEvent,
  type PaperView,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";

type ImportTab = "identifier" | "bib" | "zotero" | "localPdf";

export interface PaperImportModalProps {
  isOpen: boolean;
  onClose: () => void;
  defaultProjectId?: string | null;
  defaultTab?: ImportTab;
  onImported?: (papers: PaperView[]) => void;
}

export function PaperImportModal({
  isOpen,
  onClose,
  defaultProjectId = null,
  defaultTab = "identifier",
  onImported,
}: PaperImportModalProps) {
  if (!isOpen) return null;
  return (
    <PaperImportModalBody
      key={`${defaultProjectId ?? ""}:${defaultTab}`}
      onClose={onClose}
      defaultProjectId={defaultProjectId}
      defaultTab={defaultTab}
      onImported={onImported}
    />
  );
}

function PaperImportModalBody({
  onClose,
  defaultProjectId = null,
  defaultTab = "identifier",
  onImported,
}: Omit<PaperImportModalProps, "isOpen">) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const bibFileRef = useRef<HTMLInputElement | null>(null);

  const [tab, setTab] = useState<ImportTab>(defaultTab);
  const [targetProjectId, setTargetProjectId] = useState<string>(defaultProjectId ?? "");
  const [identifier, setIdentifier] = useState("");
  const [downloadPdf, setDownloadPdf] = useState(true);

  const [bibContent, setBibContent] = useState("");
  const [bibFormatHint, setBibFormatHint] = useState<"auto" | "bibtex" | "ris">("auto");
  const [bibImportPdfs, setBibImportPdfs] = useState(false);
  const [bibBaseDir, setBibBaseDir] = useState("");

  const [zoteroDir, setZoteroDir] = useState("");
  const [zoteroCollection, setZoteroCollection] = useState("");
  const [zoteroImportPdfs, setZoteroImportPdfs] = useState(true);

  const [localPdfPath, setLocalPdfPath] = useState("");

  const [busy, setBusy] = useState(false);
  const [ingestEvent, setIngestEvent] = useState<PaperIngestEvent | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [batchResult, setBatchResult] = useState<BatchPaperImportResult | null>(null);
  const [singlePaperResult, setSinglePaperResult] = useState<PaperView | null>(null);

  const projectsQuery = useQuery({
    queryKey: ["researchProjects"],
    queryFn: async () => (await api.researchProjectList()) ?? [],
  });

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !busy) {
        onClose();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [busy, onClose]);

  const projectIdOrNull = targetProjectId.trim() || null;

  const invalidateResearch = async () => {
    await Promise.all([
      qc.invalidateQueries({ queryKey: ["researchPapers"] }),
      qc.invalidateQueries({ queryKey: ["researchProjects"] }),
      qc.invalidateQueries({ queryKey: ["researchProject"] }),
    ]);
  };

  const handleIdentifierSubmit = async () => {
    const trimmed = identifier.trim();
    if (!trimmed || busy) return;
    setBusy(true);
    setErrorMsg(null);
    setBatchResult(null);
    setSinglePaperResult(null);
    setIngestEvent(null);
    try {
      const paper = await api.researchPaperImportByIdentifier(
        {
          identifier: trimmed,
          projectId: projectIdOrNull,
          downloadPdf,
        },
        (ev) => setIngestEvent(ev),
      );
      setSinglePaperResult(paper);
      setIdentifier("");
      await invalidateResearch();
      onImported?.([paper]);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const handleBibSubmit = async () => {
    if (!bibContent.trim() || busy) return;
    setBusy(true);
    setErrorMsg(null);
    setBatchResult(null);
    setSinglePaperResult(null);
    try {
      const res = await api.researchPaperImportBib({
        content: bibContent,
        formatHint: bibFormatHint,
        projectId: projectIdOrNull,
        importAttachedPdfs: bibImportPdfs,
        baseDir: bibBaseDir.trim() || null,
      });
      setBatchResult(res);
      await invalidateResearch();
      onImported?.(res.papers);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const handleZoteroSubmit = async () => {
    if (!zoteroDir.trim() || busy) return;
    setBusy(true);
    setErrorMsg(null);
    setBatchResult(null);
    setSinglePaperResult(null);
    try {
      const res = await api.researchZoteroScanImport({
        zoteroDir: zoteroDir.trim(),
        projectId: projectIdOrNull,
        importPdfs: zoteroImportPdfs,
        collectionName: zoteroCollection.trim() || null,
      });
      setBatchResult(res);
      await invalidateResearch();
      onImported?.(res.papers);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const handleLocalPdfSubmit = async () => {
    if (!localPdfPath.trim() || busy) return;
    setBusy(true);
    setErrorMsg(null);
    setBatchResult(null);
    setSinglePaperResult(null);
    setIngestEvent(null);
    try {
      const paper = await api.researchPaperImportLocalPdf(
        {
          path: localPdfPath.trim(),
          projectId: projectIdOrNull,
        },
        (ev) => setIngestEvent(ev),
      );
      setSinglePaperResult(paper);
      setLocalPdfPath("");
      await invalidateResearch();
      onImported?.([paper]);
    } catch (err) {
      setErrorMsg(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const pickDirectory = async (setter: (dir: string) => void) => {
    try {
      const picked = await open({ directory: true, multiple: false });
      if (typeof picked === "string" && picked.trim()) {
        setter(picked.trim());
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  };

  const pickLocalPdf = async () => {
    try {
      const picked = await open({
        multiple: false,
        filters: [{ name: "PDF", extensions: ["pdf"] }],
      });
      if (typeof picked === "string" && picked.trim()) {
        setLocalPdfPath(picked.trim());
      }
    } catch (err) {
      setErrorMsg(errorText(err));
    }
  };

  const renderProgressText = (ev: PaperIngestEvent | null) => {
    if (!ev) return null;
    if (ev.type === "downloading") {
      if (ev.totalBytes && ev.totalBytes > 0) {
        const pct = Math.min(100, Math.round((ev.bytesReceived / ev.totalBytes) * 100));
        return t("research.search.downloadingProgress", { pct });
      }
      return t("research.search.downloadingBytes", {
        kb: Math.max(1, Math.round(ev.bytesReceived / 1024)),
      });
    }
    if (ev.type === "importing") {
      return t("research.search.importingStage", {
        stage: ev.stage,
        done: ev.done,
        total: ev.total,
      });
    }
    return null;
  };

  const progressText = renderProgressText(ingestEvent);

  return (
    <div
      data-testid="paper-import-modal-backdrop"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4"
      onClick={(e) => {
        if (e.target === e.currentTarget && !busy) {
          onClose();
        }
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        data-testid="paper-import-modal"
        className="flex max-h-[90vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-border bg-card shadow-xl"
      >
        <div className="flex items-center justify-between border-b border-border px-5 py-3.5">
          <h2 className="text-base font-semibold">{t("research.importModal.title")}</h2>
          <Button
            type="button"
            variant="ghost"
            size="icon"
            aria-label={t("common.close")}
            disabled={busy}
            onClick={onClose}
          >
            <X className="size-4" />
          </Button>
        </div>

        <div className="space-y-4 overflow-y-auto p-5 text-sm">
          {/* Target Project */}
          <div className="space-y-1">
            <Label>{t("research.importModal.targetProject")}</Label>
            <Select
              data-testid="paper-import-project-select"
              value={targetProjectId}
              onChange={(e) => setTargetProjectId(e.target.value)}
            >
              <option value="">{t("research.importModal.noProject")}</option>
              {(projectsQuery.data ?? []).map((proj) => (
                <option key={proj.id} value={proj.id}>
                  {proj.title}
                </option>
              ))}
            </Select>
          </div>

          {/* Tab Strip */}
          <div
            role="tablist"
            className="grid grid-cols-4 rounded-lg border border-border bg-muted/40 p-1 text-xs"
          >
            {(["identifier", "bib", "zotero", "localPdf"] as const).map((key) => (
              <button
                key={key}
                type="button"
                role="tab"
                aria-selected={tab === key}
                data-testid={`paper-import-tab-${key}`}
                onClick={() => {
                  setTab(key);
                  setErrorMsg(null);
                  setBatchResult(null);
                  setSinglePaperResult(null);
                }}
                className={cn(
                  "rounded-md px-2 py-1.5 font-medium transition-colors",
                  tab === key
                    ? "bg-background text-foreground shadow-xs"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                {t(`research.importModal.tabs.${key}`)}
              </button>
            ))}
          </div>

          {/* Identifier Tab */}
          {tab === "identifier" && (
            <div className="space-y-3" data-testid="paper-import-identifier-pane">
              <div className="space-y-1">
                <Label>{t("research.importModal.identifierLabel")}</Label>
                <Input
                  data-testid="paper-import-identifier-input"
                  value={identifier}
                  onChange={(e) => setIdentifier(e.target.value)}
                  placeholder={t("research.importModal.identifierPlaceholder")}
                />
              </div>
              <label className="flex items-center gap-2 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  checked={downloadPdf}
                  onChange={(e) => setDownloadPdf(e.target.checked)}
                  className="size-4 accent-primary"
                />
                <span>{t("research.importModal.downloadOaPdf")}</span>
              </label>
              <div className="flex justify-end">
                <Button
                  type="button"
                  data-testid="paper-import-identifier-submit"
                  disabled={!identifier.trim() || busy}
                  onClick={() => void handleIdentifierSubmit()}
                >
                  {busy ? <Loader2 className="size-4 animate-spin" /> : null}
                  {busy ? t("research.importModal.importing") : t("research.importModal.identifierSubmit")}
                </Button>
              </div>
            </div>
          )}

          {/* BibTeX / RIS Tab */}
          {tab === "bib" && (
            <div className="space-y-3" data-testid="paper-import-bib-pane">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <Label>{t("research.importModal.bibContentLabel")}</Label>
                <div className="flex items-center gap-2">
                  <input
                    ref={bibFileRef}
                    type="file"
                    accept=".bib,.ris,.txt"
                    className="hidden"
                    onChange={(e) => {
                      const file = e.target.files?.[0];
                      e.target.value = "";
                      if (!file) return;
                      void file
                        .text()
                        .then((txt) => setBibContent(txt))
                        .catch((err) => setErrorMsg(errorText(err)));
                    }}
                  />
                  <Button
                    type="button"
                    variant="outline"
                    size="sm"
                    data-testid="paper-import-bib-file-btn"
                    onClick={() => bibFileRef.current?.click()}
                  >
                    <FileUp className="size-3.5" />
                    {t("research.importModal.bibFileBtn")}
                  </Button>
                </div>
              </div>
              <Textarea
                rows={6}
                data-testid="paper-import-bib-textarea"
                value={bibContent}
                onChange={(e) => setBibContent(e.target.value)}
                placeholder={t("research.importModal.bibPlaceholder")}
                className="font-mono text-xs"
              />
              <div className="grid gap-3 sm:grid-cols-2">
                <div className="space-y-1">
                  <Label className="text-xs">{t("research.importModal.bibFormatHint")}</Label>
                  <Select
                    value={bibFormatHint}
                    onChange={(e) =>
                      setBibFormatHint(e.target.value as "auto" | "bibtex" | "ris")
                    }
                    className="h-8 text-xs"
                  >
                    <option value="auto">{t("research.importModal.bibFormats.auto")}</option>
                    <option value="bibtex">{t("research.importModal.bibFormats.bibtex")}</option>
                    <option value="ris">{t("research.importModal.bibFormats.ris")}</option>
                  </Select>
                </div>
                <div className="space-y-1">
                  <Label className="text-xs">{t("research.importModal.bibBaseDir")}</Label>
                  <div className="flex gap-1.5">
                    <Input
                      value={bibBaseDir}
                      onChange={(e) => setBibBaseDir(e.target.value)}
                      placeholder={t("research.importModal.bibBaseDirPlaceholder")}
                      className="h-8 text-xs"
                    />
                    <Button
                      type="button"
                      variant="outline"
                      size="sm"
                      onClick={() => void pickDirectory(setBibBaseDir)}
                      className="h-8 shrink-0 px-2"
                    >
                      <FolderOpen className="size-3.5" />
                    </Button>
                  </div>
                </div>
              </div>
              <label className="flex items-center gap-2 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  checked={bibImportPdfs}
                  onChange={(e) => setBibImportPdfs(e.target.checked)}
                  className="size-4 accent-primary"
                />
                <span>{t("research.importModal.bibImportPdfs")}</span>
              </label>
              <div className="flex justify-end">
                <Button
                  type="button"
                  data-testid="paper-import-bib-submit"
                  disabled={!bibContent.trim() || busy}
                  onClick={() => void handleBibSubmit()}
                >
                  {busy ? <Loader2 className="size-4 animate-spin" /> : null}
                  {busy ? t("research.importModal.importing") : t("research.importModal.bibSubmit")}
                </Button>
              </div>
            </div>
          )}

          {/* Zotero Tab */}
          {tab === "zotero" && (
            <div className="space-y-3" data-testid="paper-import-zotero-pane">
              <div className="flex items-start gap-2 rounded-lg border border-sky-500/30 bg-sky-500/10 p-2.5 text-xs text-sky-900 dark:text-sky-200">
                <Info className="mt-0.5 size-3.5 shrink-0" />
                <span>{t("research.importModal.zoteroNotice")}</span>
              </div>
              <div className="space-y-1">
                <Label>{t("research.importModal.zoteroDirLabel")}</Label>
                <div className="flex gap-2">
                  <Input
                    data-testid="paper-import-zotero-dir-input"
                    value={zoteroDir}
                    onChange={(e) => setZoteroDir(e.target.value)}
                    placeholder={t("research.importModal.zoteroDirPlaceholder")}
                  />
                  <Button
                    type="button"
                    variant="outline"
                    onClick={() => void pickDirectory(setZoteroDir)}
                  >
                    <FolderOpen className="size-4" />
                    {t("research.importModal.chooseDir")}
                  </Button>
                </div>
              </div>
              <div className="space-y-1">
                <Label>{t("research.importModal.zoteroCollection")}</Label>
                <Input
                  value={zoteroCollection}
                  onChange={(e) => setZoteroCollection(e.target.value)}
                  placeholder={t("research.importModal.zoteroCollectionPlaceholder")}
                />
              </div>
              <label className="flex items-center gap-2 text-xs text-muted-foreground">
                <input
                  type="checkbox"
                  checked={zoteroImportPdfs}
                  onChange={(e) => setZoteroImportPdfs(e.target.checked)}
                  className="size-4 accent-primary"
                />
                <span>{t("research.importModal.zoteroImportPdfs")}</span>
              </label>
              <div className="flex justify-end">
                <Button
                  type="button"
                  data-testid="paper-import-zotero-submit"
                  disabled={!zoteroDir.trim() || busy}
                  onClick={() => void handleZoteroSubmit()}
                >
                  {busy ? <Loader2 className="size-4 animate-spin" /> : null}
                  {busy
                    ? t("research.importModal.importing")
                    : t("research.importModal.zoteroSubmit")}
                </Button>
              </div>
            </div>
          )}

          {/* Local PDF Tab */}
          {tab === "localPdf" && (
            <div className="space-y-3" data-testid="paper-import-local-pdf-pane">
              <div className="space-y-1">
                <Label>{t("research.importModal.localPdfLabel")}</Label>
                <div className="flex gap-2">
                  <Input
                    data-testid="paper-import-local-pdf-input"
                    value={localPdfPath}
                    onChange={(e) => setLocalPdfPath(e.target.value)}
                    placeholder={t("research.importModal.localPdfPlaceholder")}
                  />
                  <Button type="button" variant="outline" onClick={() => void pickLocalPdf()}>
                    <FileUp className="size-4" />
                    {t("research.importModal.choosePdf")}
                  </Button>
                </div>
              </div>
              <div className="flex justify-end">
                <Button
                  type="button"
                  data-testid="paper-import-local-pdf-submit"
                  disabled={!localPdfPath.trim() || busy}
                  onClick={() => void handleLocalPdfSubmit()}
                >
                  {busy ? <Loader2 className="size-4 animate-spin" /> : null}
                  {busy
                    ? t("research.importModal.importing")
                    : t("research.importModal.localPdfSubmit")}
                </Button>
              </div>
            </div>
          )}

          {/* Progress */}
          {busy && progressText && (
            <div
              data-testid="paper-import-progress"
              className="flex items-center gap-2 rounded-lg border border-primary/30 bg-primary/5 px-3 py-2 text-xs text-primary"
            >
              <Loader2 className="size-3.5 animate-spin" />
              <span>{progressText}</span>
            </div>
          )}

          {/* Error */}
          {errorMsg && (
            <div
              role="alert"
              data-testid="paper-import-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive"
            >
              {errorMsg}
            </div>
          )}

          {/* Single Paper Result */}
          {singlePaperResult && (
            <div
              data-testid="paper-import-single-success"
              className="flex items-center justify-between gap-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-800 dark:text-emerald-200"
            >
              <div className="flex min-w-0 items-center gap-2">
                <CheckCircle2 className="size-4 shrink-0" />
                <span className="truncate font-medium">{singlePaperResult.title}</span>
              </div>
              {singlePaperResult.materialId && (
                <Badge className="bg-emerald-500/20 text-emerald-800 dark:text-emerald-200">
                  {t("research.library.hasPdfBadge")}
                </Badge>
              )}
            </div>
          )}

          {/* Batch Result */}
          {batchResult && (
            <div
              data-testid="paper-import-batch-success"
              className="space-y-2 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-3 text-xs text-emerald-800 dark:text-emerald-200"
            >
              <div className="flex items-center gap-1.5 font-semibold">
                <CheckCircle2 className="size-4 shrink-0" />
                <span>{t("research.importModal.summaryTitle")}</span>
              </div>
              <div>
                {t("research.importModal.summaryStats", {
                  imported: batchResult.importedCount,
                  deduplicated: batchResult.deduplicatedCount,
                  pdfs: batchResult.pdfImportedCount,
                  skipped: batchResult.skippedCount,
                })}
              </div>
              {batchResult.warnings.length > 0 && (
                <div className="space-y-1 rounded bg-background/60 p-2 text-[11px] text-amber-800 dark:text-amber-300">
                  <div className="font-medium">
                    {t("research.importModal.warningsTitle", {
                      count: batchResult.warnings.length,
                    })}
                  </div>
                  <ul className="max-h-24 list-disc overflow-y-auto pl-4">
                    {batchResult.warnings.map((w, idx) => (
                      <li key={idx}>{w}</li>
                    ))}
                  </ul>
                </div>
              )}
            </div>
          )}
        </div>
      </div>
    </div>
  );
}
