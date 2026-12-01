import { BookOpen, CalendarCheck, Puzzle } from "lucide-react";
import { useTranslation } from "react-i18next";
import { EmptyState, PageHeader } from "@/components/common";

function Placeholder({ ns, icon }: { ns: "courses" | "plans" | "skills"; icon: typeof BookOpen }) {
  const { t } = useTranslation();
  return (
    <>
      <PageHeader title={t(`${ns}.title`)} />
      <EmptyState icon={icon} title={t(`${ns}.empty`)} description={t(`${ns}.emptyDesc`)} />
    </>
  );
}

export const CoursesPage = () => <Placeholder ns="courses" icon={BookOpen} />;
export const PlansPage = () => <Placeholder ns="plans" icon={CalendarCheck} />;
export const SkillsPage = () => <Placeholder ns="skills" icon={Puzzle} />;
