import { useQuery } from "@tanstack/react-query";
import {
  BookOpenCheck,
  Brain,
  CheckCircle2,
  ClipboardList,
  ExternalLink,
  FileUp,
  GraduationCap,
  Repeat,
  Sparkles,
  XCircle,
} from "lucide-react";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { useSettings } from "@/app/useSettings";
import { MaterialImportPanel } from "@/components/MaterialImportPanel";
import { buttonVariants } from "@/components/ui/button";
import { Badge, Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { api } from "@/lib/ipc";

const STAGES = [
  { key: "preview", icon: BookOpenCheck, color: "text-sky-500" },
  { key: "learn", icon: GraduationCap, color: "text-indigo-500" },
  { key: "practice", icon: ClipboardList, color: "text-emerald-500" },
  { key: "mistakes", icon: XCircle, color: "text-rose-500" },
  { key: "review", icon: Repeat, color: "text-amber-500" },
] as const;

export function HomePage() {
  const { t } = useTranslation();
  const { settings } = useSettings();
  const main = settings?.roles.main;

  const standaloneQuery = useQuery({
    queryKey: ["materials", { onlyImplicit: true }],
    queryFn: () => api.materialList({ onlyImplicit: true }),
  });

  const recentFiles = (standaloneQuery.data ?? []).slice(0, 4);

  return (
    <div className="flex flex-col gap-8">
      <section className="rounded-2xl bg-gradient-to-br from-indigo-500 to-violet-500 p-8 text-white">
        <div className="flex items-center gap-2 text-sm opacity-90">
          <Sparkles className="size-4" /> KnowStar
        </div>
        <h1 className="mt-2 text-3xl font-semibold">{t("home.welcome")}</h1>
        <p className="mt-2 max-w-2xl opacity-90">{t("home.subtitle")}</p>
      </section>

      <div className="grid gap-4 md:grid-cols-2">
        <Card>
          <CardHeader>
            <CardTitle className="flex items-center gap-2">
              <Brain className="size-5 text-primary" /> {t("home.setupTitle")}
            </CardTitle>
            <CardDescription>{t("home.setupDesc")}</CardDescription>
          </CardHeader>
          <CardContent className="flex items-center justify-between gap-3">
            {main ? (
              <>
                <span className="flex items-center gap-2 text-sm text-emerald-600 dark:text-emerald-400">
                  <CheckCircle2 className="size-4" /> {t("home.setupDone", { model: main.model })}
                </span>
                <Link to="/playground" className={buttonVariants({ variant: "outline", size: "sm" })}>
                  {t("home.tryPlayground")}
                </Link>
              </>
            ) : (
              <Link to="/settings?tab=models" className={buttonVariants({ size: "sm" })}>
                {t("home.setupAction")}
              </Link>
            )}
          </CardContent>
        </Card>

        <Card data-testid="home-quick-import-card">
          <CardHeader>
            <div className="flex items-center justify-between gap-2">
              <CardTitle className="flex items-center gap-2">
                <FileUp className="size-5 text-primary" /> {t("home.importTitle")}
              </CardTitle>
              <Link to="/files" className={buttonVariants({ variant: "ghost", size: "sm" })}>
                {t("home.viewAllFiles")}
              </Link>
            </div>
            <CardDescription>{t("home.importDesc")}</CardDescription>
          </CardHeader>
          <CardContent className="space-y-3">
            <MaterialImportPanel courseId={null} compact />

            <div className="space-y-1.5">
              <div className="text-xs font-medium text-muted-foreground">{t("home.recentFiles")}</div>
              {recentFiles.length === 0 ? (
                <p className="text-xs text-muted-foreground">{t("home.noRecentFiles")}</p>
              ) : (
                <div className="space-y-1">
                  {recentFiles.map((file) => (
                    <Link
                      key={file.id}
                      to={`/reader/${file.id}`}
                      className="flex items-center justify-between gap-2 rounded-md border border-border px-2.5 py-1.5 text-xs transition-colors hover:bg-accent/50"
                    >
                      <span className="truncate font-medium">{file.title}</span>
                      <span className="flex shrink-0 items-center gap-1.5">
                        <Badge className="uppercase text-[10px]">{file.kind}</Badge>
                        <ExternalLink className="size-3 text-muted-foreground" />
                      </span>
                    </Link>
                  ))}
                </div>
              )}
            </div>
          </CardContent>
        </Card>
      </div>

      <section>
        <h2 className="mb-3 text-lg font-semibold">{t("home.flowTitle")}</h2>
        <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5">
          {STAGES.map(({ key, icon: Icon, color }, i) => (
            <Card key={key} className="p-4">
              <div className="flex items-center justify-between">
                <Icon className={`size-5 ${color}`} />
                <span className="text-xs text-muted-foreground">0{i + 1}</span>
              </div>
              <div className="mt-3 font-medium">{t(`home.stages.${key}.title`)}</div>
              <p className="mt-1 text-xs leading-5 text-muted-foreground">{t(`home.stages.${key}.desc`)}</p>
            </Card>
          ))}
        </div>
      </section>
    </div>
  );
}
