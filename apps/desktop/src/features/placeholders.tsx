import { Puzzle } from "lucide-react";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader } from "@/components/common";

export function SkillsPage() {
  const { t } = useTranslation();
  return (
    <>
      <PageHeader title={t("skills.title")} />
      <EmptyState
        icon={Puzzle}
        title={t("skills.empty")}
        description={t("skills.emptyDesc")}
      />
    </>
  );
}
