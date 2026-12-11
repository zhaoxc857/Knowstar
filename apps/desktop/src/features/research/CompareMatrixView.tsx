import { useMemo, useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { save } from "@tauri-apps/plugin-dialog";
import { ArrowDownUp, CheckCircle2, Download, FileSpreadsheet } from "lucide-react";
import { useTranslation } from "react-i18next";
import { DocRenderer } from "@/components/DocRenderer";
import { ExportModal } from "@/components/ExportModal";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type AcademicVenue,
  type ArtifactSummary,
  type ResolvedChunk,
} from "@/lib/ipc";
import { normalizeAcademicVenue, researchWorkbenchApi } from "@/lib/researchWorkbenchIpc";

interface ParsedMarkdownTable {
  headers: string[];
  rows: string[][];
  remainingMd: string;
}

export function splitMarkdownTableRow(line: string): string[] {
  let trimmed = line.trim();
  if (trimmed.startsWith("|")) {
    trimmed = trimmed.slice(1);
  }
  if (trimmed.endsWith("|")) {
    let slashCount = 0;
    for (let k = trimmed.length - 2; k >= 0 && trimmed[k] === "\\"; k -= 1) {
      slashCount += 1;
    }
    if (slashCount % 2 === 0) {
      trimmed = trimmed.slice(0, -1);
    }
  }

  const cells: string[] = [];
  let current = "";
  let bracketDepth = 0;

  for (let i = 0; i < trimmed.length; i += 1) {
    const ch = trimmed[i];
    if (ch === "\\" && i + 1 < trimmed.length) {
      const next = trimmed[i + 1];
      if (next === "|" || next === "\\") {
        current += next;
        i += 1;
        continue;
      }
    }
    if (ch === "[" && trimmed[i + 1] === "[") {
      bracketDepth += 1;
      current += "[[";
      i += 1;
      continue;
    }
    if (ch === "]" && trimmed[i + 1] === "]" && bracketDepth > 0) {
      bracketDepth -= 1;
      current += "]]";
      i += 1;
      continue;
    }
    if (ch === "|" && bracketDepth === 0) {
      cells.push(current.trim());
      current = "";
      continue;
    }
    current += ch;
  }
  cells.push(current.trim());
  return cells;
}

function parseFirstMarkdownTable(md: string): ParsedMarkdownTable | null {
  const lines = md.split(/\r?\n/);
  for (let i = 0; i < lines.length - 1; i += 1) {
    const headerLine = lines[i].trim();
    const sepLine = lines[i + 1].trim();
    if (!headerLine.includes("|")) continue;
    if (!/^\|?[\s:|-]+\|[\s:|-]*$/.test(sepLine)) continue;

    const headers = splitMarkdownTableRow(headerLine);
    if (headers.length < 2) continue;

    const rows: string[][] = [];
    let endIdx = i + 2;
    for (let j = i + 2; j < lines.length; j += 1) {
      const rowLine = lines[j].trim();
      if (!rowLine || !rowLine.includes("|")) break;
      const cells = splitMarkdownTableRow(rowLine);
      while (cells.length < headers.length) cells.push("");
      rows.push(cells.slice(0, headers.length));
      endIdx = j + 1;
    }
    if (rows.length > 0) {
      const remainingMd = [...lines.slice(0, i), ...lines.slice(endIdx)].join("\n").trim();
      return { headers, rows, remainingMd };
    }
  }
  return null;
}

function stripMarkdownForSort(raw: string): string {
  return raw
    .replace(/\[\[cite:[^\]]*\]\]/g, "")
    .replace(/\\cite\{[^}]*\}/g, "")
    .replace(/[$*_`~]/g, "")
    .trim();
}

export function extractComparableNumber(raw: string): number | null {
  const cleaned = stripMarkdownForSort(raw)
    .replace(/^[~≈±≥≤><+]+/, "")
    .trim();
  if (!cleaned || cleaned === "-" || cleaned === "—" || /^n\/?a$/i.test(cleaned)) {
    return null;
  }
  const normalized = cleaned.replace(/(\d),(?=\d{3}(?:\D|$))/g, "$1");
  const match = /^([+-]?\d+(?:\.\d+)?)\s*(?:([kKmMbBtT])(?![a-zA-Z])|(%))?/.exec(normalized);
  if (!match) return null;
  const base = Number.parseFloat(match[1]);
  if (!Number.isFinite(base)) return null;
  const mag = match[2]?.toUpperCase();
  if (mag === "K") return base * 1e3;
  if (mag === "M") return base * 1e6;
  if (mag === "B") return base * 1e9;
  if (mag === "T") return base * 1e12;
  return base;
}

export function compareMatrixCells(rawA: string, rawB: string): number {
  const cleanA = stripMarkdownForSort(rawA);
  const cleanB = stripMarkdownForSort(rawB);
  const emptyA = !cleanA || cleanA === "-" || cleanA === "—" || /^n\/?a$/i.test(cleanA);
  const emptyB = !cleanB || cleanB === "-" || cleanB === "—" || /^n\/?a$/i.test(cleanB);
  if (emptyA && emptyB) return 0;
  if (emptyA) return 1;
  if (emptyB) return -1;

  const numA = extractComparableNumber(rawA);
  const numB = extractComparableNumber(rawB);
  if (numA !== null && numB !== null && numA !== numB) {
    return numA - numB;
  }
  return cleanA.localeCompare(cleanB, undefined, { numeric: true, sensitivity: "base" });
}

export interface CompareMatrixViewProps {
  artifact: ArtifactSummary;
  contentMd: string;
  citations?: Record<string, ResolvedChunk>;
  projectId?: string | null;
  targetVenue?: AcademicVenue;
}

export function CompareMatrixView({
  artifact,
  contentMd,
  citations,
  projectId,
  targetVenue,
}: CompareMatrixViewProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();

  const [sortCol, setSortCol] = useState<number | null>(null);
  const [sortAsc, setSortAsc] = useState(true);
  const [exportOpen, setExportOpen] = useState(false);
  const [csvPath, setCsvPath] = useState<string | null>(null);
  const [csvError, setCsvError] = useState<string | null>(null);

  const charterQuery = useQuery({
    queryKey: ["researchCharter", projectId],
    queryFn: () => researchWorkbenchApi.charterGet(projectId!),
    enabled: Boolean(projectId && !targetVenue),
    retry: false,
  });

  const resolvedVenue: AcademicVenue =
    targetVenue ?? normalizeAcademicVenue(charterQuery.data?.targetVenue ?? "neurips");

  const parsedTable = useMemo(() => parseFirstMarkdownTable(contentMd), [contentMd]);

  const sortedRows = useMemo(() => {
    if (!parsedTable) return [];
    if (sortCol === null) return parsedTable.rows;
    return [...parsedTable.rows].sort((a, b) => {
      const cmp = compareMatrixCells(a[sortCol] ?? "", b[sortCol] ?? "");
      return sortAsc ? cmp : -cmp;
    });
  }, [parsedTable, sortAsc, sortCol]);

  const csvMutation = useMutation({
    mutationFn: async () => {
      const base =
        artifact.title
          .replace(/[<>:"/\\|?*]/g, "-")
          .trim()
          .slice(0, 60) || "compare-matrix";
      const outputPath = await save({
        defaultPath: `${base}.csv`,
        filters: [{ name: "CSV", extensions: ["csv"] }],
      });
      if (typeof outputPath !== "string" || !outputPath.trim()) return null;
      return api.researchCompareMatrixExportCsv(artifact.id, outputPath.trim());
    },
    onMutate: () => {
      setCsvError(null);
      setCsvPath(null);
    },
    onSuccess: (res) => {
      if (res) setCsvPath(res.outputPath);
    },
    onError: (err) => setCsvError(errorText(err)),
  });

  const handleSort = (idx: number) => {
    if (sortCol === idx) {
      setSortAsc((prev) => !prev);
    } else {
      setSortCol(idx);
      setSortAsc(true);
    }
  };

  return (
    <Card data-testid="compare-matrix-view">
      <CardHeader className="flex flex-row flex-wrap items-center justify-between gap-2 pb-3">
        <CardTitle className="text-base">{t("research.workspace.synthesis.compareTableTitle")}</CardTitle>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="compare-matrix-export-csv-btn"
            disabled={csvMutation.isPending}
            onClick={() => csvMutation.mutate()}
          >
            <FileSpreadsheet className="size-3.5" />
            {t("research.workspace.synthesis.exportCsv")}
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            data-testid="compare-matrix-export-doc-btn"
            onClick={() => setExportOpen(true)}
          >
            <Download className="size-3.5" />
            {t("research.workspace.synthesis.exportDoc")}
          </Button>
        </div>
      </CardHeader>

      <CardContent className="space-y-4">
        {csvError && (
          <div
            role="alert"
            className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
          >
            {csvError}
          </div>
        )}
        {csvPath && (
          <div
            role="status"
            data-testid="compare-matrix-csv-success"
            className="flex items-center gap-1.5 rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-2.5 text-xs text-emerald-700 dark:text-emerald-300"
          >
            <CheckCircle2 className="size-4 shrink-0" />
            <span>{t("research.workspace.synthesis.csvExported", { path: csvPath })}</span>
          </div>
        )}

        {parsedTable && (
          <div className="overflow-x-auto rounded-lg border border-border">
            <table className="w-full border-collapse text-left text-xs" data-testid="compare-matrix-table">
              <thead className="bg-muted/50">
                <tr>
                  {parsedTable.headers.map((header, idx) => (
                    <th key={idx} className="border-b border-border px-3 py-2 font-semibold">
                      <button
                        type="button"
                        onClick={() => handleSort(idx)}
                        className="inline-flex items-center gap-1 hover:text-primary"
                      >
                        <span>{header}</span>
                        <ArrowDownUp className="size-3 opacity-60" />
                      </button>
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {sortedRows.map((row, rIdx) => (
                  <tr key={rIdx} className="border-b border-border/60 last:border-b-0 hover:bg-muted/20">
                    {row.map((cell, cIdx) => (
                      <td key={cIdx} className="px-3 py-2 align-top">
                        <DocRenderer content={cell} citations={citations} inline />
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        )}

        {(!parsedTable || parsedTable.remainingMd.length > 0) && (
          <DocRenderer
            content={parsedTable ? parsedTable.remainingMd : contentMd}
            citations={citations}
            autoResolveCitations
          />
        )}
      </CardContent>

      <ExportModal
        isOpen={exportOpen}
        onClose={() => setExportOpen(false)}
        artifacts={[artifact]}
        projectId={projectId}
        defaultVenue={resolvedVenue}
        availableFormats={["markdown", "markdown_zip", "docx", "pdf", "html", "latex_zip"]}
      />
    </Card>
  );
}
