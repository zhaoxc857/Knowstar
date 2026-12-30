import type { QueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { ArtifactsPanel } from "@/components/ArtifactsPanel";
import { GenerationPanel } from "@/components/GenerationPanel";
import { KnowledgePointsPanel } from "@/components/KnowledgePointsPanel";
import { MistakesPanel } from "@/features/mistakes/MistakesPanel";
import { PracticePanel } from "@/features/practice/PracticePanel";
import { PreviewPanel } from "@/features/preview/PreviewPanel";
import { ReviewPanel } from "@/features/review/ReviewPanel";
import type { Material, QuestionSource } from "@/lib/ipc";
import { LEARNING_MATERIAL_SCOPE_QUERY_KEYS } from "@/lib/learningCacheSync";
import { cn } from "@/lib/utils";

export const SHARED_LEARNING_WORKSPACE_TABS = [
  "preview",
  "generate",
  "knowledgePoints",
  "artifacts",
  "practice",
  "mistakes",
  "review",
] as const;

export type SharedLearningWorkspaceTab = (typeof SHARED_LEARNING_WORKSPACE_TABS)[number];
export type LearningWorkspaceTabKey = "materials" | "files" | "schedule" | SharedLearningWorkspaceTab;
export type LearningWorkspaceScopeKind = "course" | "plan" | "material";

export interface OpenPracticeOptions {
  source?: QuestionSource | null;
  questionId?: string | null;
  kpId?: string | null;
}

export function buildPracticeTabSearchParams(
  opts?: OpenPracticeOptions,
  extra?: Record<string, string | null | undefined>,
): Record<string, string> {
  const next: Record<string, string> = { tab: "practice" };
  if (extra) {
    for (const [key, value] of Object.entries(extra)) {
      const trimmed = value?.trim();
      if (trimmed) {
        next[key] = trimmed;
      }
    }
  }
  const source = opts?.source?.trim();
  const questionId = opts?.questionId?.trim();
  const kpId = opts?.kpId?.trim();
  if (source) next.source = source;
  if (questionId) next.questionId = questionId;
  if (kpId) next.kpId = kpId;
  return next;
}

export async function invalidateMaterialScopeQueries(qc: QueryClient): Promise<void> {
  await Promise.all(
    LEARNING_MATERIAL_SCOPE_QUERY_KEYS.map((key) =>
      qc.invalidateQueries({ queryKey: [key] }),
    ),
  );
}

export interface LearningWorkspaceTabsProps<T extends LearningWorkspaceTabKey> {
  tabs: readonly T[];
  activeTab: T;
  onSelectTab: (tab: T) => void;
  containerTestId: string;
  tabTestIdPrefix: string;
}

export function LearningWorkspaceTabs<T extends LearningWorkspaceTabKey>({
  tabs,
  activeTab,
  onSelectTab,
  containerTestId,
  tabTestIdPrefix,
}: LearningWorkspaceTabsProps<T>) {
  const { t } = useTranslation();

  const secondary = tabs.filter((key, index) => index > 0 && key !== "practice" && key !== "review");
  const selectedExtra = secondary.includes(activeTab);
  const label = (key: LearningWorkspaceTabKey) => t(`workspace.tabs.${key}` as const);

  return (
    <div className="@container/tools min-w-0" data-testid={containerTestId}>
      <div className="ks-segments flex w-full flex-nowrap">
        {tabs.map((key) => (
          <button
            key={key}
            type="button"
            data-testid={`${tabTestIdPrefix}-${key}`}
            onClick={() => onSelectTab(key)}
            aria-pressed={activeTab === key}
            className={cn(
              "flex-1 px-1 [overflow-wrap:anywhere] @min-[800px]/tools:flex-auto @min-[800px]/tools:px-2",
              secondary.includes(key) && "hidden @min-[800px]/tools:block",
            )}
          >
            {label(key)}
          </button>
        ))}
        {secondary.length > 0 && (
          <select
            aria-label={t("layout.switchTool")}
            title={selectedExtra ? label(activeTab) : t("layout.switchTool")}
            data-testid={`${tabTestIdPrefix}-more`}
            value={selectedExtra ? activeTab : ""}
            onChange={(event) => onSelectTab(event.target.value as T)}
            data-active={selectedExtra}
            className="flex-[1.4] cursor-pointer truncate px-1 text-center @min-[800px]/tools:hidden"
          >
            <option value="" disabled className="bg-background text-muted-foreground">{t("layout.more")}</option>
            {secondary.map((key) => (
              <option key={key} value={key} className="bg-background text-foreground">{label(key)}</option>
            ))}
          </select>
        )}
      </div>
    </div>
  );
}

export interface LearningWorkspacePanelsProps {
  activeTab: string;
  scopeKind: LearningWorkspaceScopeKind;
  scopeId: string;
  courseId?: string | null;
  planId?: string | null;
  materialId?: string | null;
  materialIds?: string[];
  materials: Material[];
  searchParams: URLSearchParams;
  onOpenPractice: (opts?: OpenPracticeOptions) => void;
  panelKey?: string;
}

export function LearningWorkspacePanels({
  activeTab,
  scopeKind,
  scopeId,
  courseId,
  planId,
  materialId,
  materialIds,
  materials,
  searchParams,
  onOpenPractice,
  panelKey,
}: LearningWorkspacePanelsProps) {
  switch (activeTab) {
    case "preview":
      return (
        <PreviewPanel
          key={panelKey}
          scopeKind={scopeKind}
          scopeId={scopeId}
          planId={planId}
          materialId={materialId}
          courseId={courseId}
          materials={materials}
          onOpenPractice={(source) => onOpenPractice(source ? { source } : undefined)}
        />
      );
    case "generate":
      return (
        <GenerationPanel
          key={panelKey}
          scopeKind={scopeKind}
          scopeId={scopeId}
          materials={materials}
        />
      );
    case "knowledgePoints":
      if (scopeKind === "material") {
        return <KnowledgePointsPanel key={panelKey} materialId={materialId ?? undefined} />;
      }
      if (scopeKind === "plan") {
        return (
          <KnowledgePointsPanel
            key={panelKey}
            courseId={courseId ?? undefined}
            materialIds={materialIds}
          />
        );
      }
      return <KnowledgePointsPanel key={panelKey} courseId={courseId ?? undefined} />;
    case "artifacts":
      if (scopeKind === "material") {
        return <ArtifactsPanel key={panelKey} materialId={materialId ?? undefined} />;
      }
      if (scopeKind === "plan") {
        return <ArtifactsPanel key={panelKey} planId={planId ?? undefined} />;
      }
      return <ArtifactsPanel key={panelKey} courseId={courseId ?? undefined} />;
    case "practice":
      return (
        <PracticePanel
          key={panelKey}
          scopeKind={scopeKind}
          scopeId={scopeId}
          planId={planId}
          materialId={materialId}
          courseId={courseId}
          materialIds={materialIds}
          materials={materials}
          initialSource={(searchParams.get("source") as QuestionSource | null) ?? null}
          initialQuestionId={searchParams.get("questionId")}
          initialKpId={searchParams.get("kpId")}
        />
      );
    case "mistakes":
      return (
        <MistakesPanel
          key={panelKey}
          scopeKind={scopeKind}
          scopeId={scopeId}
          planId={planId}
          materialId={materialId}
          courseId={courseId}
          materials={materials}
          onOpenPractice={(opts) => onOpenPractice(opts)}
        />
      );
    case "review":
      return (
        <ReviewPanel
          key={panelKey}
          initialFlashcardId={searchParams.get("flashcardId")}
          scopeKind={scopeKind}
          scopeId={scopeId}
          planId={planId}
          materialId={materialId}
          courseId={courseId}
          materials={materials}
          onOpenPractice={(opts) => onOpenPractice(opts)}
        />
      );
    default:
      return null;
  }
}
