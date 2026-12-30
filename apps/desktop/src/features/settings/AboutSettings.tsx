import { useQuery, useMutation } from "@tanstack/react-query";
import { CheckCircle2, Cpu, XCircle } from "lucide-react";
import { useTranslation } from "react-i18next";
import { AppUpdateCard } from "@/components/AppUpdateSection";
import { BrandLogo } from "@/components/BrandLogo";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader } from "@/components/ui/card";
import { useErrorText } from "@/lib/errors";
import { api } from "@/lib/ipc";

export function AboutSettings() {
  const { t } = useTranslation();
  const errorText = useErrorText();
  const info = useQuery({ queryKey: ["app-info"], queryFn: api.appInfo });
  const ping = useMutation({ mutationFn: api.sidecarPing });

  return (
    <Card>
      <CardHeader className="border-b border-border pb-4">
        <BrandLogo size="lg" showWordmark subtitle={t("app.tagline")} />
      </CardHeader>
      <CardContent className="grid gap-4 pt-5 text-sm @min-[640px]/workspace:grid-cols-[200px_minmax(0,1fr)] @min-[640px]/workspace:items-center">
        <span className="text-muted-foreground">{t("settings.about.version")}</span>
        <span>{info.data?.version ?? "—"}</span>

        <span className="text-muted-foreground">{t("settings.updaterTitle")}</span>
        <div>
          <AppUpdateCard testIdPrefix="about" variant="inline" />
        </div>

        <span className="text-muted-foreground">{t("settings.about.dataDir")}</span>
        <code className="break-all rounded bg-muted px-2 py-1 text-xs">{info.data?.dataDir ?? "—"}</code>

        <span className="text-muted-foreground">{t("settings.about.sidecar")}</span>
        <div className="flex flex-wrap items-center gap-3">
          <Button size="sm" variant="outline" onClick={() => ping.mutate()} disabled={ping.isPending}>
            <Cpu /> {ping.isPending ? t("common.loading") : t("settings.about.sidecarCheck")}
          </Button>
          {ping.data && (
            <span className="flex items-center gap-1 text-emerald-600 dark:text-emerald-400">
              <CheckCircle2 className="size-4" />
              {t("settings.about.sidecarOk", { version: ping.data.version, python: ping.data.python })}
            </span>
          )}
          {ping.error && (
            <span className="flex items-center gap-1 text-destructive">
              <XCircle className="size-4" /> {errorText(ping.error)}
            </span>
          )}
        </div>

        <span className="text-muted-foreground">{t("settings.about.license")}</span>
        <span>{t("settings.about.copyright")}</span>
      </CardContent>
    </Card>
  );
}
