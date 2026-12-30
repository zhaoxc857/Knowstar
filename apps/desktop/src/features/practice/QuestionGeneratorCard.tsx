import { useEffect, useMemo, useState } from "react";
import { DocExcerpt } from "@/components/DocExcerpt";
import { useQueryClient } from "@tanstack/react-query";
import { open } from "@tauri-apps/plugin-dialog";
import { ChevronDown, ChevronUp, FileUp, FolderOpen, RotateCcw, SlidersHorizontal, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Button } from "@/components/ui/button";
import { Input, Label, Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type KnowledgePointView,
  type Material,
  type QuestionDifficulty,
  type QuestionKind,
  type QuestionView,
  type SubjectProfileId,
} from "@/lib/ipc";
import {
  invalidateAfterExamImport,
  invalidateHomeDashboard,
} from "@/lib/learningCacheSync";
import { cn } from "@/lib/utils";
import { duplicateMaterialNumbers, materialLabel } from "@/lib/materialLabels";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";
import { PracticeInsightCard } from "./PracticeInsightCard";

const DIFFICULTIES: QuestionDifficulty[] = ["basic", "intermediate", "challenge"];
const GENERATABLE_KINDS: QuestionKind[] = [
  "single_choice",
  "multi_choice",
  "fill_blank",
  "short_answer",
  "calculation",
  "proof",
];
const SUBJECT_PROFILES: SubjectProfileId[] = [
  "auto",
  "stem_math",
  "stem_engineering",
  "humanities",
  "social_science",
  "medicine_bio",
];
const FOCUS_DIMENSIONS = [
  "concept_recall",
  "conceptual_comparison",
  "derivation_calculation",
  "rigorous_proof",
  "case_essay_analysis",
  "applied_problem_solving",
] as const;

type FocusDimension = (typeof FOCUS_DIMENSIONS)[number];

interface PresetWeights {
  types: Record<QuestionKind, number>;
  focus: Record<FocusDimension, number>;
}

const PRESET_MATRICES: Record<Exclude<SubjectProfileId, "auto">, PresetWeights> = {
  stem_math: {
    types: {
      mcq: 0,
      tf: 0,
      single_choice: 20,
      multi_choice: 5,
      fill_blank: 15,
      short_answer: 10,
      calculation: 30,
      proof: 20,
    },
    focus: {
      concept_recall: 8,
      conceptual_comparison: 17,
      derivation_calculation: 35,
      rigorous_proof: 25,
      case_essay_analysis: 0,
      applied_problem_solving: 15,
    },
  },
  stem_engineering: {
    types: {
      mcq: 0,
      tf: 0,
      single_choice: 25,
      multi_choice: 15,
      fill_blank: 10,
      short_answer: 20,
      calculation: 25,
      proof: 5,
    },
    focus: {
      concept_recall: 12,
      conceptual_comparison: 23,
      derivation_calculation: 25,
      rigorous_proof: 5,
      case_essay_analysis: 5,
      applied_problem_solving: 30,
    },
  },
  humanities: {
    types: {
      mcq: 0,
      tf: 0,
      single_choice: 25,
      multi_choice: 20,
      fill_blank: 15,
      short_answer: 40,
      calculation: 0,
      proof: 0,
    },
    focus: {
      concept_recall: 25,
      conceptual_comparison: 30,
      derivation_calculation: 0,
      rigorous_proof: 0,
      case_essay_analysis: 35,
      applied_problem_solving: 10,
    },
  },
  social_science: {
    types: {
      mcq: 0,
      tf: 0,
      single_choice: 25,
      multi_choice: 20,
      fill_blank: 10,
      short_answer: 30,
      calculation: 15,
      proof: 0,
    },
    focus: {
      concept_recall: 15,
      conceptual_comparison: 25,
      derivation_calculation: 20,
      rigorous_proof: 0,
      case_essay_analysis: 30,
      applied_problem_solving: 10,
    },
  },
  medicine_bio: {
    types: {
      mcq: 0,
      tf: 0,
      single_choice: 35,
      multi_choice: 25,
      fill_blank: 15,
      short_answer: 25,
      calculation: 0,
      proof: 0,
    },
    focus: {
      concept_recall: 30,
      conceptual_comparison: 35,
      derivation_calculation: 5,
      rigorous_proof: 0,
      case_essay_analysis: 20,
      applied_problem_solving: 10,
    },
  },
};

export interface QuestionGeneratorCardProps {
  activeTool: "generate" | "exam" | "transfer" | "quiz" | null;
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  courseId?: string | null;
  planId?: string | null;
  materials: Material[];
  knowledgePoints: KnowledgePointView[];
  questions: QuestionView[];
  kpFilter: string;
  onStartQuiz: (ids: string[]) => void;
  onShowGenerator: () => void;
}

type PracticeSettings = { difficulty: QuestionDifficulty; count: number; selectedKpIds: string[] };

export function QuestionGeneratorCard({
  activeTool,
  scopeKind,
  scopeId,
  courseId,
  planId,
  materials,
  knowledgePoints,
  questions,
  kpFilter,
  onStartQuiz,
  onShowGenerator,
}: QuestionGeneratorCardProps) {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const readyMaterials = materials.filter((m) => m.parseStatus === "ready");
  const numbers = duplicateMaterialNumbers(materials);

  // The recommendation is a separate editable draft. Refreshing the graph or
  // trying a bank quiz must never overwrite the learner's manual settings.
  const [manual, setManual] = useState<PracticeSettings>({
    difficulty: "basic", count: 5, selectedKpIds: [],
  });
  const [draft, setDraft] = useState<PracticeSettings | null>(null);
  const { difficulty, count, selectedKpIds } = draft ?? manual;
  const draftTopics = draft ? knowledgePoints.filter((kp) => selectedKpIds.includes(kp.id)) : [];
  const staleDraft = draft !== null && (
    draftTopics.length !== selectedKpIds.length ||
    draftTopics.some((kp) => kp.materialId && !readyMaterials.some((m) => m.id === kp.materialId))
  );
  const updateSettings = (change: Partial<PracticeSettings>) => {
    if (draft) setDraft({ ...draft, ...change });
    else setManual({ ...manual, ...change });
  };
  const [subjectProfile, setSubjectProfile] = useState<SubjectProfileId>("auto");
  const [showMatrixEditor, setShowMatrixEditor] = useState(false);
  const [customTypeWeights, setCustomTypeWeights] = useState<Record<string, number>>(() => ({
    ...PRESET_MATRICES.stem_engineering.types,
  }));
  const [customFocusWeights, setCustomFocusWeights] = useState<Record<string, number>>(() => ({
    ...PRESET_MATRICES.stem_engineering.focus,
  }));
  const [matrixCustomized, setMatrixCustomized] = useState(false);
  const [selectedKinds, setSelectedKinds] = useState<QuestionKind[]>([
    "single_choice",
    "short_answer",
    "calculation",
  ]);
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);
  const [outLang, setOutLang] = useState<string>("@ui");
  const [generating, setGenerating] = useState(false);
  const [genError, setGenError] = useState<string | null>(null);

  const [importMode, setImportMode] = useState<"file" | "material">(scopeKind === "material" ? "material" : "file");
  const [filePath, setFilePath] = useState("");
  const [selectedMaterialId, setSelectedMaterialId] = useState<string>(readyMaterials[0]?.id ?? "");
  const [importing, setImporting] = useState(false);
  const [importError, setImportError] = useState<string | null>(null);
  const [importSuccess, setImportSuccess] = useState<string | null>(null);

  useEffect(() => {
    if (readyMaterials.length > 0 && !readyMaterials.some((m) => m.id === selectedMaterialId)) {
      setSelectedMaterialId(readyMaterials[0].id);
    }
  }, [readyMaterials, selectedMaterialId]);

  const handleSelectSubjectProfile = (profile: SubjectProfileId) => {
    setSubjectProfile(profile);
    setMatrixCustomized(false);
    if (profile !== "auto") {
      const preset = PRESET_MATRICES[profile];
      setCustomTypeWeights({ ...preset.types });
      setCustomFocusWeights({ ...preset.focus });
      const recommendedKinds = GENERATABLE_KINDS.filter((k) => (preset.types[k] ?? 0) > 0);
      if (recommendedKinds.length > 0) {
        setSelectedKinds(recommendedKinds);
      }
    }
  };

  const normalizedTypePct = useMemo(() => {
    const activeSum = GENERATABLE_KINDS.reduce((acc, k) => acc + Math.max(0, customTypeWeights[k] ?? 0), 0);
    const out: Record<string, number> = {};
    for (const k of GENERATABLE_KINDS) {
      out[k] = activeSum > 0 ? Math.round(((customTypeWeights[k] ?? 0) / activeSum) * 100) : 0;
    }
    return out;
  }, [customTypeWeights]);

  const normalizedFocusPct = useMemo(() => {
    const sum = FOCUS_DIMENSIONS.reduce((acc, d) => acc + Math.max(0, customFocusWeights[d] ?? 0), 0);
    const out: Record<string, number> = {};
    for (const d of FOCUS_DIMENSIONS) {
      out[d] = sum > 0 ? Math.round(((customFocusWeights[d] ?? 0) / sum) * 100) : 0;
    }
    return out;
  }, [customFocusWeights]);

  const toggleKind = (kind: QuestionKind) => {
    setSelectedKinds((prev) =>
      prev.includes(kind) ? prev.filter((k) => k !== kind) : [...prev, kind],
    );
  };

  const toggleKp = (kpId: string) => {
    updateSettings({
      selectedKpIds: selectedKpIds.includes(kpId)
        ? selectedKpIds.filter((id) => id !== kpId)
        : [...selectedKpIds, kpId],
    });
  };

  const handleGenerate = async () => {
    setGenError(null);
    setGenerating(true);
    try {
      const clampedCount = Math.max(1, Math.min(20, Number(count) || 5));
      const task = await api.practiceGenerate(
        {
          scopeKind,
          scopeId,
          difficulty,
          count: clampedCount,
          questionTypes: selectedKinds.length > 0 ? selectedKinds : null,
          kpIds: selectedKpIds.length > 0 ? selectedKpIds : null,
          subjectProfile,
          weightMatrix: matrixCustomized
            ? {
                questionTypeWeights: customTypeWeights,
                focusDimensionWeights: customFocusWeights,
              }
            : null,
          outLang,
          ...(addonSkillIds.length > 0 ? { addonSkillIds } : {}),
        },
        (ev) => applyTaskEventToCache(qc, ev),
      );
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["tasks"] }),
        invalidateHomeDashboard(qc),
      ]);
      openDrawer(task.id);
    } catch (err) {
      setGenError(errorText(err));
    } finally {
      setGenerating(false);
    }
  };

  const handleBrowseExam = async () => {
    setImportError(null);
    try {
      const selected = await open({
        multiple: false,
        filters: [
          {
            name: t("import.fileFilterName"),
            extensions: ["pdf", "docx", "md", "txt", "pptx"],
          },
        ],
      });
      const picked = Array.isArray(selected) ? selected[0] : selected;
      if (typeof picked === "string" && picked.trim()) {
        setFilePath(picked.trim());
      }
    } catch (err) {
      setImportError(errorText(err));
    }
  };

  const handleImportExam = async () => {
    setImportError(null);
    setImportSuccess(null);
    setImporting(true);
    try {
      const res = await api.practiceImportExam({
        filePath: importMode === "file" ? filePath.trim() : null,
        materialId: importMode === "material" ? selectedMaterialId : null,
        courseId: courseId ?? null,
        planId: planId ?? null,
        outLang,
      });
      setImportSuccess(t("practice.examImport.success", { count: res.importedCount }));
      await invalidateAfterExamImport(qc);
    } catch (err) {
      setImportError(errorText(err));
    } finally {
      setImporting(false);
    }
  };

  if (activeTool === "quiz") return null;

  return (
    <>
      {activeTool === null && (
        <PracticeInsightCard
          scopeKind={scopeKind}
          scopeId={scopeId}
          courseId={courseId}
          knowledgePoints={knowledgePoints}
          kpFilter={kpFilter}
          questions={questions}
          readyMaterials={readyMaterials}
          onStartQuiz={onStartQuiz}
          onApply={(kpId, suggestion) => {
            setDraft({ ...manual, ...suggestion, selectedKpIds: [kpId] });
            setGenError(null);
            onShowGenerator();
          }}
        />
      )}
      <Card id="practice-tool-panel-generate" hidden={activeTool !== "generate"} data-testid="practice-generator-card">
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-2 text-base">
            <Sparkles className="size-4 text-primary" />
            {t("practice.generate.title")}
          </CardTitle>
          <CardDescription>{t("practice.generate.desc")}</CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          {draft && (
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border bg-muted/25 p-2 text-sm">
              <span className="min-w-0 [overflow-wrap:anywhere]">
                <DocExcerpt text={staleDraft
                  ? t("practice.insight.unavailable")
                  : t("practice.insight.draft", {
                      topics: draftTopics.map((kp) => kp.title).join(", ") || t("practice.insight.allTopics"),
                    })} />
              </span>
              <Button type="button" variant="outline" size="sm" onClick={() => setDraft(null)}>
                <RotateCcw />
                {t("practice.insight.restore")}
              </Button>
            </div>
          )}
          <div className="space-y-1.5">
            <Label>{t("practice.generate.difficultyLabel")}</Label>
            <div className="flex flex-wrap gap-2">
              {DIFFICULTIES.map((tier) => (
                <button
                  key={tier}
                  type="button"
                  data-testid={`practice-difficulty-${tier}`}
                  aria-pressed={difficulty === tier}
                  onClick={() => updateSettings({ difficulty: tier })}
                  className={cn(
                    "rounded-md border px-3 py-1.5 text-xs font-medium transition-colors",
                    difficulty === tier
                      ? "border-primary bg-primary text-primary-foreground"
                      : "ks-glass-surface hover:bg-accent/55",
                  )}
                >
                  {t(`practice.generate.difficulties.${tier}`)}
                </button>
              ))}
            </div>
          </div>

          <div className="grid gap-3 @min-[480px]/practice:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="practice-count-input">{t("practice.generate.countLabel")}</Label>
              <Input
                id="practice-count-input"
                type="number"
                min={1}
                max={20}
                value={count}
                onChange={(e) => updateSettings({ count: Number(e.target.value) })}
              />
            </div>
            <div className="space-y-1.5">
              <Label htmlFor="practice-out-lang">{t("generate.outLangLabel")}</Label>
              <Select
                id="practice-out-lang"
                value={outLang}
                onChange={(e) => setOutLang(e.target.value)}
              >
                <option value="@ui">{t("generate.outLangFollowUi")}</option>
                <option value="zh-CN">中文 (zh-CN)</option>
                <option value="en-US">English (en-US)</option>
              </Select>
            </div>
          </div>

          <div className="space-y-1.5">
            <Label>{t("practice.generate.kindsLabel")}</Label>
            <div className="flex flex-wrap gap-2">
              {GENERATABLE_KINDS.map((kind) => (
                <label
                  key={kind}
                  className="flex cursor-pointer items-center gap-1.5 rounded-md border border-border px-2.5 py-1 text-xs"
                >
                  <input
                    type="checkbox"
                    checked={selectedKinds.includes(kind)}
                    onChange={() => toggleKind(kind)}
                  />
                  <span>{t(`practice.kinds.${kind}`)}</span>
                </label>
              ))}
            </div>
          </div>

          <details className="group/advanced rounded-xl border bg-muted/15">
            <summary className="flex cursor-pointer list-none items-center gap-2 rounded-xl px-3 py-2.5 text-sm font-medium hover:bg-muted/40">
              <SlidersHorizontal className="size-4 text-primary" />
              {t("practice.tools.advanced")}
              <ChevronDown className="ml-auto size-4 shrink-0 group-open/advanced:rotate-180" />
            </summary>
            <div className="space-y-4 p-3 pt-1">
              <div className="space-y-2 rounded-lg border border-border/80 bg-muted/20 p-3">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <Label htmlFor="practice-subject-profile" className="flex items-center gap-1.5">
                    <SlidersHorizontal className="size-3.5 text-primary" />
                    {t("practice.generate.subjectLabel")}
                  </Label>
                  <button
                    type="button"
                    data-testid="practice-matrix-toggle"
                    onClick={() => setShowMatrixEditor((v) => !v)}
                    className="inline-flex items-center gap-1 text-xs font-medium text-primary hover:underline"
                  >
                    {showMatrixEditor
                      ? t("practice.generate.matrixToggleHide")
                      : t("practice.generate.matrixToggleShow")}
                    {showMatrixEditor ? (
                      <ChevronUp className="size-3.5" />
                    ) : (
                      <ChevronDown className="size-3.5" />
                    )}
                  </button>
                </div>

                <Select
                  id="practice-subject-profile"
                  data-testid="practice-subject-profile-select"
                  value={subjectProfile}
                  onChange={(e) => handleSelectSubjectProfile(e.target.value as SubjectProfileId)}
                >
                  {SUBJECT_PROFILES.map((sp) => (
                    <option key={sp} value={sp}>
                      {t(`practice.generate.subjects.${sp}`)}
                    </option>
                  ))}
                </Select>

                <p className="text-xs leading-relaxed text-muted-foreground">
                  {t("practice.generate.subjectHint")}
                </p>

                {showMatrixEditor && (
                  <div
                    data-testid="practice-weight-matrix-editor"
                    className="space-y-3 border-t border-border/60 pt-2.5 text-xs"
                  >
                    <div className="space-y-1.5">
                      <div className="flex items-center justify-between">
                        <span className="font-medium text-foreground">
                          {t("practice.generate.matrixTypeWeights")}
                        </span>
                        <button
                          type="button"
                          onClick={() => {
                            const base =
                              subjectProfile === "auto"
                                ? PRESET_MATRICES.stem_engineering
                                : PRESET_MATRICES[subjectProfile];
                            setCustomTypeWeights({ ...base.types });
                            setCustomFocusWeights({ ...base.focus });
                            setMatrixCustomized(false);
                          }}
                          className="inline-flex items-center gap-1 text-[11px] text-muted-foreground hover:text-foreground"
                        >
                          <RotateCcw className="size-3" />
                          {t("practice.generate.matrixReset")}
                        </button>
                      </div>
                      <div className="grid gap-2 @min-[480px]/practice:grid-cols-2">
                        {GENERATABLE_KINDS.map((kind) => (
                          <label key={kind} className="space-y-0.5">
                            <div className="flex items-center justify-between text-[11px]">
                              <span>{t(`practice.kinds.${kind}`)}</span>
                              <span className="font-mono text-muted-foreground">
                                {normalizedTypePct[kind]}%
                              </span>
                            </div>
                            <input
                              type="range"
                              min={0}
                              max={60}
                              step={5}
                              value={customTypeWeights[kind] ?? 0}
                              onChange={(e) => {
                                setMatrixCustomized(true);
                                setCustomTypeWeights((prev) => ({
                                  ...prev,
                                  [kind]: Number(e.target.value),
                                }));
                              }}
                              className="h-1.5 w-full accent-primary"
                            />
                          </label>
                        ))}
                      </div>
                    </div>

                    <div className="space-y-1.5">
                      <span className="font-medium text-foreground">
                        {t("practice.generate.matrixFocusWeights")}
                      </span>
                      <div className="grid gap-2 @min-[480px]/practice:grid-cols-2">
                        {FOCUS_DIMENSIONS.map((dim) => (
                          <label key={dim} className="space-y-0.5">
                            <div className="flex items-center justify-between text-[11px]">
                              <span>{t(`practice.generate.dimensions.${dim}`)}</span>
                              <span className="font-mono text-muted-foreground">
                                {normalizedFocusPct[dim]}%
                              </span>
                            </div>
                            <input
                              type="range"
                              min={0}
                              max={60}
                              step={5}
                              value={customFocusWeights[dim] ?? 0}
                              onChange={(e) => {
                                setMatrixCustomized(true);
                                setCustomFocusWeights((prev) => ({
                                  ...prev,
                                  [dim]: Number(e.target.value),
                                }));
                              }}
                              className="h-1.5 w-full accent-primary"
                            />
                          </label>
                        ))}
                      </div>
                    </div>
                  </div>
                )}
              </div>

              {knowledgePoints.length > 0 && (
                <div className="space-y-1.5">
                  <Label>{t("practice.generate.kpScopeLabel")}</Label>
                  <div className="max-h-28 space-y-1 overflow-y-auto rounded-md border border-border p-2">
                    {knowledgePoints.map((kp) => (
                      <label key={kp.id} className="flex cursor-pointer items-center gap-2 text-xs">
                        <input
                          type="checkbox"
                          checked={selectedKpIds.includes(kp.id)}
                          onChange={() => toggleKp(kp.id)}
                        />
                        <span className="min-w-0 leading-relaxed [overflow-wrap:anywhere]"><DocExcerpt text={kp.title} /></span>
                      </label>
                    ))}
                  </div>
                </div>
              )}

              <SkillAddonSelector
                stage="practice"
                scopeKind={scopeKind}
                selectedIds={addonSkillIds}
                onChange={setAddonSkillIds}
                compact
              />
            </div>
          </details>

          {genError && (
            <div
              role="alert"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
            >
              {genError}
            </div>
          )}

          <Button
            type="button"
            data-testid="practice-generate-btn"
            disabled={readyMaterials.length === 0 || generating || staleDraft}
            onClick={() => void handleGenerate()}
          >
            <Sparkles className="size-4" />
            {generating ? t("practice.generate.starting") : t("practice.generate.startAction")}
          </Button>
        </CardContent>
      </Card>

      <Card id="practice-tool-panel-exam" hidden={activeTool !== "exam"} data-testid="practice-exam-import-card">
        <CardHeader className="pb-3">
          <CardTitle className="flex items-center gap-2 text-base">
            <FileUp className="size-4 text-primary" />
            {t("practice.examImport.title")}
          </CardTitle>
          <CardDescription>
            {scopeKind === "material" ? t("courses.examScopeHint") : t("practice.examImport.desc")}
          </CardDescription>
        </CardHeader>
        <CardContent className="space-y-4">
          <div className="flex flex-wrap gap-2" hidden={scopeKind === "material"}>
            <Button
              type="button"
              size="sm"
              variant={importMode === "file" ? "default" : "outline"}
              onClick={() => setImportMode("file")}
            >
              {t("practice.examImport.modeFile")}
            </Button>
            <Button
              type="button"
              size="sm"
              variant={importMode === "material" ? "default" : "outline"}
              onClick={() => setImportMode("material")}
            >
              {t("practice.examImport.modeMaterial")}
            </Button>
          </div>

          {importMode === "file" ? (
            <div className="flex flex-wrap gap-2">
              <Input
                className="min-w-0 flex-[1_1_15rem]"
                value={filePath}
                onChange={(e) => setFilePath(e.target.value)}
                placeholder={t("practice.examImport.filePlaceholder")}
                aria-label={t("practice.examImport.modeFile")}
              />
              <Button type="button" variant="outline" onClick={() => void handleBrowseExam()}>
                <FolderOpen className="size-4" />
                {t("practice.examImport.browse")}
              </Button>
            </div>
          ) : (
            <div className="space-y-1.5">
              <Label htmlFor="exam-import-material-select">
                {t("practice.examImport.selectMaterial")}
              </Label>
              <Select
                id="exam-import-material-select"
                value={selectedMaterialId}
                disabled={scopeKind === "material"}
                onChange={(e) => setSelectedMaterialId(e.target.value)}
              >
                {readyMaterials.map((m) => (
                  <option key={m.id} value={m.id}>
                    {materialLabel(m, numbers, t("common.pages", { count: m.pageCount }))}
                  </option>
                ))}
              </Select>
            </div>
          )}

          {importError && (
            <div
              role="alert"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
            >
              {importError}
            </div>
          )}

          {importSuccess && (
            <div className="rounded-lg border border-emerald-500/40 bg-emerald-500/10 p-2.5 text-xs text-emerald-700 dark:text-emerald-300">
              {importSuccess}
            </div>
          )}

          <Button
            type="button"
            variant="secondary"
            data-testid="practice-import-exam-btn"
            disabled={
              importing ||
              (importMode === "file" ? !filePath.trim() : !selectedMaterialId)
            }
            onClick={() => void handleImportExam()}
          >
            <FileUp className="size-4" />
            {importing ? t("practice.examImport.importing") : t("practice.examImport.startAction")}
          </Button>
        </CardContent>
      </Card>
    </>
  );
}
