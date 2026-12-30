import { useMemo, useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  AlertCircle,
  Compass,
  ExternalLink,
  GraduationCap,
  ShieldCheck,
  Sparkles,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Link } from "react-router";
import { SkillAddonSelector } from "@/components/SkillAddonSelector";
import { applyTaskEventToCache } from "@/components/TaskDrawer";
import { Button, buttonVariants } from "@/components/ui/button";
import {
  Badge,
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input, Label } from "@/components/ui/form";
import { transferExcerpt } from "@/features/practice/transferExcerpt";
import { SpecializedAgentModal } from "@/features/tutor/SpecializedAgentModal";
import { useErrorText } from "@/lib/errors";
import {
  api,
  type ArtifactSummary,
  type Material,
  type TaskView,
} from "@/lib/ipc";
import { invalidateHomeDashboard } from "@/lib/learningCacheSync";
import { cn } from "@/lib/utils";
import { useTaskDrawerStore } from "@/stores/taskDrawerStore";

export const TRANSFER_CHALLENGE_SKILL_ID = "ks.practice.transfer-challenge";
const DETAIL_TIERS = ["brief", "standard", "deep"] as const;
export type TransferChallengeDetailTier = (typeof DETAIL_TIERS)[number];

export interface TransferChallengeCardProps {
  scopeKind: "course" | "plan" | "material";
  scopeId: string;
  courseId?: string | null;
  materialId?: string | null;
  planId?: string | null;
  materials: Material[];
}

function upsertTaskList(list: TaskView[] | undefined, next: TaskView): TaskView[] {
  const prev = list ?? [];
  const idx = prev.findIndex((item) => item.id === next.id);
  if (idx === -1) return [next, ...prev];
  const copy = [...prev];
  copy[idx] = next;
  return copy;
}

export function TransferChallengeCard({
  scopeKind,
  scopeId,
  courseId,
  materialId,
  planId,
  materials,
}: TransferChallengeCardProps) {
  const { t, i18n } = useTranslation();
  const errorText = useErrorText();
  const qc = useQueryClient();
  const openDrawer = useTaskDrawerStore((s) => s.openDrawer);

  const [detail, setDetail] = useState<TransferChallengeDetailTier>("standard");
  const [customPrompt, setCustomPrompt] = useState("");
  const [addonSkillIds, setAddonSkillIds] = useState<string[]>([]);
  const [startError, setStartError] = useState<string | null>(null);
  const [loadingDefenseId, setLoadingDefenseId] = useState<string | null>(null);
  const [defenseTarget, setDefenseTarget] = useState<{
    artifact: ArtifactSummary;
    transferContext: string | null;
  } | null>(null);

  const readyMaterials = useMemo(
    () => materials.filter((m) => m.parseStatus === "ready"),
    [materials],
  );

  const effectiveMaterialId = materialId ?? (scopeKind === "material" ? scopeId : null);
  const effectivePlanId = planId ?? (scopeKind === "plan" ? scopeId : null);
  const effectiveCourseId =
    effectivePlanId || effectiveMaterialId
      ? null
      : (courseId ?? (scopeKind === "course" ? scopeId : null));

  const challengesQuery = useQuery({
    queryKey: [
      "artifacts",
      {
        scope: "transfer-challenge",
        courseId: effectiveCourseId,
        materialId: effectiveMaterialId,
        planId: effectivePlanId,
      },
    ],
    queryFn: async () => {
      const list =
        (await api.artifactsList?.({
          courseId: effectiveCourseId,
          materialId: effectiveMaterialId,
          planId: effectivePlanId,
          stage: "practice",
        })) ?? [];
      return Array.isArray(list)
        ? list.filter((a) => a.skillId === TRANSFER_CHALLENGE_SKILL_ID)
        : [];
    },
    enabled: Boolean(effectiveCourseId || effectiveMaterialId || effectivePlanId),
    retry: false,
  });

  const challenges = useMemo(() => challengesQuery.data ?? [], [challengesQuery.data]);

  const resolvedOutLang = i18n.language.startsWith("zh")
    ? "zh-CN"
    : i18n.language.startsWith("en")
      ? "en-US"
      : i18n.language;

  const startMutation = useMutation({
    mutationFn: async () => {
      const effectiveAddonIds = addonSkillIds.filter(
        (id) => id !== TRANSFER_CHALLENGE_SKILL_ID,
      );
      return api.taskStartSkill(
        {
          skillId: TRANSFER_CHALLENGE_SKILL_ID,
          scopeKind,
          scopeId,
          detail,
          outLang: resolvedOutLang,
          customPrompt: customPrompt.trim() || null,
          ...(effectiveAddonIds.length > 0 ? { addonSkillIds: effectiveAddonIds } : {}),
        },
        (ev) => applyTaskEventToCache(qc, ev),
      );
    },
    onMutate: () => setStartError(null),
    onSuccess: async (task) => {
      if (task) {
        qc.setQueryData<TaskView[]>(["tasks"], (old) => upsertTaskList(old, task));
      }
      await Promise.all([
        qc.invalidateQueries({ queryKey: ["tasks"] }),
        invalidateHomeDashboard(qc),
      ]);
      if (task?.id) {
        openDrawer(task.id);
      }
    },
    onError: (err) => setStartError(errorText(err)),
  });

  const handleOpenDefense = async (art: ArtifactSummary) => {
    setLoadingDefenseId(art.id);
    let contextSnippet: string | null = art.title;
    try {
      const full = await api.artifactGet?.(art.id);
      if (full?.contentMd?.trim()) {
        contextSnippet = transferExcerpt(full.contentMd);
      }
    } catch {
      // Fallback to artifact title when full markdown cannot be fetched
    } finally {
      setLoadingDefenseId(null);
    }
    setDefenseTarget({
      artifact: art,
      transferContext: contextSnippet,
    });
  };

  const dateFmt = useMemo(
    () =>
      new Intl.DateTimeFormat(i18n.language, {
        dateStyle: "medium",
        timeStyle: "short",
      }),
    [i18n.language],
  );

  return (
    <>
      <Card data-testid="practice-transfer-challenge-card">
        <CardHeader className="pb-3">
          <div className="flex flex-wrap items-start justify-between gap-2">
            <div className="space-y-1">
              <CardTitle className="flex items-center gap-2 text-base">
                <Compass className="size-4 text-primary" />
                {t("practice.transferChallenge.title")}
              </CardTitle>
              <CardDescription>{t("practice.transferChallenge.desc")}</CardDescription>
            </div>
            <Badge className="max-w-full whitespace-normal border-indigo-500/35 bg-indigo-500/10 text-xs text-indigo-700 dark:text-indigo-300">
              <ShieldCheck className="mr-1 size-3" />
              {t("practice.transferChallenge.weakContextHint")}
            </Badge>
          </div>
        </CardHeader>

        <CardContent className="space-y-4">
          {readyMaterials.length === 0 && (
            <div
              data-testid="transfer-challenge-no-ready-materials"
              className="flex items-center gap-2 rounded-lg border border-amber-500/40 bg-amber-500/10 p-2.5 text-xs text-amber-900 dark:text-amber-200"
            >
              <AlertCircle className="size-4 shrink-0" />
              <span>{t("practice.transferChallenge.noReadyMaterialsHint")}</span>
            </div>
          )}

          <div className="grid gap-3 @min-[720px]/practice:grid-cols-[auto_minmax(0,1fr)] @min-[720px]/practice:items-end">
            <div className="space-y-1.5">
              <Label>{t("practice.transferChallenge.detailLabel")}</Label>
              <div className="flex flex-wrap gap-2">
                {DETAIL_TIERS.map((tier) => (
                  <button
                    key={tier}
                    type="button"
                    aria-pressed={detail === tier}
                    data-testid={`transfer-challenge-detail-${tier}`}
                    onClick={() => setDetail(tier)}
                    className={cn(
                      "rounded-md border px-3 py-1.5 text-xs font-medium transition-colors",
                      detail === tier
                        ? "border-primary bg-primary text-primary-foreground"
                        : "ks-glass-surface hover:bg-accent/55",
                    )}
                  >
                    {t(`generate.detailTiers.${tier}`)}
                  </button>
                ))}
              </div>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="transfer-challenge-prompt">
                {t("practice.transferChallenge.promptLabel")}
              </Label>
              <Input
                id="transfer-challenge-prompt"
                data-testid="transfer-challenge-prompt-input"
                value={customPrompt}
                disabled={startMutation.isPending}
                onChange={(e) => setCustomPrompt(e.target.value)}
                placeholder={t("practice.transferChallenge.promptPlaceholder")}
              />
            </div>
          </div>

          <SkillAddonSelector
            stage="practice"
            scopeKind={scopeKind}
            excludeSkillId={TRANSFER_CHALLENGE_SKILL_ID}
            selectedIds={addonSkillIds}
            onChange={setAddonSkillIds}
            compact
          />

          {startError && (
            <div
              role="alert"
              data-testid="transfer-challenge-error"
              className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive"
            >
              {startError}
            </div>
          )}

          <div className="flex flex-wrap items-center justify-between gap-3">
            <Button
              type="button"
              data-testid="practice-transfer-challenge-btn"
              disabled={readyMaterials.length === 0 || startMutation.isPending}
              onClick={() => startMutation.mutate()}
            >
              <Sparkles className="size-4" />
              {startMutation.isPending
                ? t("practice.transferChallenge.starting")
                : t("practice.transferChallenge.startAction")}
            </Button>
          </div>

          <div className="space-y-2.5 border-t border-border/60 pt-3">
            <div className="text-xs font-medium text-foreground">
              {t("practice.transferChallenge.recentTitle", {
                count: challenges.length,
              })}
            </div>

            {challenges.length === 0 ? (
              <div
                data-testid="transfer-challenge-empty"
                className="rounded-lg border border-dashed border-border/80 bg-muted/20 px-3 py-2.5 text-xs text-muted-foreground"
              >
                {t("practice.transferChallenge.emptyRecent")}
              </div>
            ) : (
              <div className="space-y-2" data-testid="transfer-challenge-list">
                {challenges.map((art) => (
                  <div
                    key={art.id}
                    data-testid={`transfer-challenge-item-${art.id}`}
                    className="ks-glass-surface flex flex-wrap items-center justify-between gap-3 rounded-xl border px-3.5 py-2.5"
                  >
                    <div className="min-w-0 flex-1 space-y-1">
                      <div className="truncate text-sm font-medium text-foreground">
                        {art.title}
                      </div>
                      <div className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
                        {art.detailTier && (
                          <Badge className="border-primary/35 bg-primary/10 text-[11px] text-primary">
                            {t(`generate.detailTiers.${art.detailTier}`, {
                              defaultValue: art.detailTier,
                            })}
                          </Badge>
                        )}
                        <span>{dateFmt.format(new Date(art.createdAt))}</span>
                      </div>
                    </div>

                    <div className="flex flex-wrap items-center gap-2">
                      <Link
                        to={`/artifacts/${art.id}`}
                        data-testid={`transfer-challenge-open-${art.id}`}
                        className={buttonVariants({ variant: "outline", size: "sm" })}
                      >
                        <ExternalLink className="size-3.5" />
                        {t("practice.transferChallenge.openAction")}
                      </Link>
                      <Button
                        type="button"
                        size="sm"
                        variant="secondary"
                        data-testid={`transfer-challenge-defend-${art.id}`}
                        disabled={loadingDefenseId === art.id}
                        onClick={() => void handleOpenDefense(art)}
                      >
                        <GraduationCap className="size-3.5" />
                        {t("practice.transferChallenge.defendAction")}
                      </Button>
                    </div>
                  </div>
                ))}
              </div>
            )}
          </div>
        </CardContent>
      </Card>

      {defenseTarget && (
        <SpecializedAgentModal
          isOpen
          onClose={() => setDefenseTarget(null)}
          agentId="feynman-examiner"
          title={defenseTarget.artifact.title}
          scopeKind={scopeKind}
          scopeId={scopeId}
          defenseMode
          transferContext={defenseTarget.transferContext}
        />
      )}
    </>
  );
}
