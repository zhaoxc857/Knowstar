import { useMemo, useState } from "react";
import { ChatGptUsage } from "@/components/ChatGptUsage";
import type { ProviderView } from "@/lib/ipc";
import {
  ArrowUp,
  BookOpen,
  BookOpenCheck,
  CalendarPlus,
  ChevronDown,
  Search,
  Cpu,
  FileText,
  FileUp,
  Globe,
  GraduationCap,
  ListTodo,
  Plus,
  Scissors,
  Sparkles,
} from "lucide-react";
import { useNavigate } from "react-router";
import { useTranslation } from "react-i18next";
import type { ClipMode } from "@/components/QuickClipModal";
import { OPEN_ONBOARDING_EVENT } from "@/features/onboarding/OnboardingModal";
import type {
  ArtifactSummary,
  Course,
  Material,
  StudyPlan,
} from "@/lib/ipc";
import { cn } from "@/lib/utils";

export interface OpenQuickClipOptions {
  mode?: ClipMode;
  url?: string;
  courseId?: string | null;
}

export interface HomeCommandHeroProps {
  courses: Course[];
  materials: Material[];
  plans: StudyPlan[];
  artifacts: ArtifactSummary[];
  completedTodayCount: number;
  totalTodayCount: number;
  activeMainModel: string | null;
  plan?: ProviderView;
  onOpenQuickClip: (options?: OpenQuickClipOptions) => void;
}

type SearchResultKind = "course" | "material" | "plan" | "artifact";

interface LocalSearchResultItem {
  kind: SearchResultKind;
  id: string;
  title: string;
  subtitle: string | null;
  to: string;
}

const URL_DETECTION_RE = /^https?:\/\/\S+/i;

export function HomeCommandHero({
  courses,
  materials,
  plans,
  artifacts,
  completedTodayCount,
  totalTodayCount,
  activeMainModel,
  plan,
  onOpenQuickClip,
}: HomeCommandHeroProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();

  const [query, setQuery] = useState("");
  const [selectedCourseId, setSelectedCourseId] = useState<string>("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [dropdownDismissed, setDropdownDismissed] = useState(false);

  const [showIdeas, setShowIdeas] = useState(false);
  const hour = new Date().getHours();
  const greetingText = hour < 12
    ? t("home.hero.greetingMorning")
    : hour < 18
      ? t("home.hero.greetingAfternoon")
      : t("home.hero.greetingEvening");

  const trimmedQuery = query.trim();
  const detectedUrl = useMemo(() => {
    const match = URL_DETECTION_RE.exec(trimmedQuery);
    return match ? match[0] : null;
  }, [trimmedQuery]);

  const courseTitleMap = useMemo(
    () => new Map(courses.map((c) => [c.id, c.title])),
    [courses],
  );

  const searchResults = useMemo<LocalSearchResultItem[]>(() => {
    if (!trimmedQuery || detectedUrl) {
      return [];
    }
    const needle = trimmedQuery.toLowerCase();
    const items: LocalSearchResultItem[] = [];

    for (const course of courses) {
      if (selectedCourseId && course.id !== selectedCourseId) continue;
      const hay = `${course.title} ${course.description ?? ""}`.toLowerCase();
      if (hay.includes(needle)) {
        items.push({
          kind: "course",
          id: course.id,
          title: course.title,
          subtitle: course.description,
          to: `/courses/${course.id}`,
        });
      }
    }

    for (const mat of materials) {
      if (selectedCourseId && mat.courseId !== selectedCourseId) continue;
      const hay = `${mat.title} ${mat.filePath}`.toLowerCase();
      if (hay.includes(needle)) {
        items.push({
          kind: "material",
          id: mat.id,
          title: mat.title,
          subtitle: courseTitleMap.get(mat.courseId) ?? mat.kind.toUpperCase(),
          to: `/reader/${mat.id}`,
        });
      }
    }

    for (const plan of plans) {
      if (selectedCourseId && plan.courseId !== selectedCourseId) continue;
      const hay = `${plan.title} ${plan.goal ?? ""}`.toLowerCase();
      if (hay.includes(needle)) {
        items.push({
          kind: "plan",
          id: plan.id,
          title: plan.title,
          subtitle: plan.goal,
          to: `/plans/${plan.id}`,
        });
      }
    }

    for (const art of artifacts) {
      if (selectedCourseId && art.courseId !== selectedCourseId) continue;
      if (art.title.toLowerCase().includes(needle)) {
        items.push({
          kind: "artifact",
          id: art.id,
          title: art.title,
          subtitle: art.courseId ? (courseTitleMap.get(art.courseId) ?? null) : null,
          to: `/artifacts/${art.id}`,
        });
      }
    }

    return items.slice(0, 8);
  }, [
    artifacts,
    courseTitleMap,
    courses,
    detectedUrl,
    materials,
    plans,
    selectedCourseId,
    trimmedQuery,
  ]);

  const safeActiveIndex =
    searchResults.length > 0
      ? Math.min(activeIndex, searchResults.length - 1)
      : 0;

  const showSearchDropdown =
    Boolean(trimmedQuery) && !detectedUrl && !dropdownDismissed;

  const handleModelSetupClick = () => {
    if (typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent(OPEN_ONBOARDING_EVENT));
    }
    navigate("/settings?tab=models");
  };

  const executeComposerSubmit = () => {
    if (detectedUrl) {
      const targetUrl = detectedUrl;
      setQuery("");
      setDropdownDismissed(false);
      onOpenQuickClip({
        mode: "url",
        url: targetUrl,
        courseId: selectedCourseId || null,
      });
      return;
    }

    if (trimmedQuery && searchResults.length > 0) {
      const target = searchResults[safeActiveIndex] ?? searchResults[0];
      setQuery("");
      setDropdownDismissed(false);
      navigate(target.to);
      return;
    }

    setQuery("");
    setDropdownDismissed(false);
    navigate("/review-studio");
  };

  const renderKindBadge = (kind: SearchResultKind) => {
    switch (kind) {
      case "course":
        return (
          <span className="inline-flex shrink-0 items-center gap-1 rounded-md bg-sky-500/15 px-1.5 py-0.5 text-[10px] font-medium text-sky-600 dark:text-sky-400">
            <BookOpen className="size-3" />
            {t("home.hero.resultKindCourse", { defaultValue: "课程" })}
          </span>
        );
      case "material":
        return (
          <span className="inline-flex shrink-0 items-center gap-1 rounded-md bg-indigo-500/15 px-1.5 py-0.5 text-[10px] font-medium text-indigo-600 dark:text-indigo-400">
            <FileText className="size-3" />
            {t("home.hero.resultKindMaterial", { defaultValue: "资料" })}
          </span>
        );
      case "plan":
        return (
          <span className="inline-flex shrink-0 items-center gap-1 rounded-md bg-emerald-500/15 px-1.5 py-0.5 text-[10px] font-medium text-emerald-600 dark:text-emerald-400">
            <ListTodo className="size-3" />
            {t("home.hero.resultKindPlan", { defaultValue: "计划" })}
          </span>
        );
      case "artifact":
        return (
          <span className="inline-flex shrink-0 items-center gap-1 rounded-md bg-purple-500/15 px-1.5 py-0.5 text-[10px] font-medium text-purple-600 dark:text-purple-400">
            <Sparkles className="size-3" />
            {t("home.hero.resultKindArtifact", { defaultValue: "文档" })}
          </span>
        );
    }
  };

  return (
    <section
      data-testid="home-command-hero"
      className="ks-glass-chrome @container/hero relative z-20 min-w-0 rounded-3xl border px-5 py-6"
    >
      {/* Decorative Clipped Radial Glow */}
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 overflow-hidden rounded-3xl"
      >
        <div className="absolute -top-24 left-1/3 h-52 w-96 -translate-x-1/2 rounded-full bg-primary/12 blur-3xl" />
        <div className="absolute -top-24 left-2/3 h-52 w-80 -translate-x-1/2 rounded-full bg-amber-400/10 blur-3xl" />
      </div>

      <div className="relative mx-auto flex w-full max-w-3xl flex-col items-center">
        {/* Time-of-day Greeting */}
        <h1
          data-testid="home-hero-greeting"
          className="ks-prompt-title text-center text-[clamp(1.375rem,4cqi,1.875rem)]"
        >
          {greetingText}
        </h1>

        {/* Compact Live Context Strip Above Composer */}
        <div className="mt-4 flex w-full max-w-2xl flex-wrap items-center justify-between gap-2 px-1 text-xs text-muted-foreground">
          <div className="flex flex-wrap items-center gap-2.5">
            <span
              data-testid="home-context-courses"
              className="inline-flex items-center gap-1 tabular-nums"
            >
              <span className="size-1.5 rounded-full bg-sky-500" />
              {t("home.hero.contextCourses", {
                count: courses.length,
                defaultValue: "{{count}} 门课程",
              })}
            </span>
            <span aria-hidden="true" className="text-border">
              ·
            </span>
            <span
              data-testid="home-context-today"
              className="inline-flex items-center gap-1 tabular-nums"
            >
              <span className="size-1.5 rounded-full bg-emerald-500" />
              {t("home.hero.contextToday", {
                done: completedTodayCount,
                total: totalTodayCount,
                defaultValue: "今日任务 {{done}}/{{total}}",
              })}
            </span>
          </div>

          <div className="min-w-0">
            {activeMainModel ? (
              <span data-testid="home-context-model-ready" className="flex max-w-full flex-col items-end gap-1">
                <span className="inline-flex max-w-full items-center gap-1 truncate font-medium text-foreground/85">
                  <Cpu className="size-3 shrink-0 text-purple-500" />
                  <span className="truncate">
                    {t("home.hero.contextModelReady", {
                      model: activeMainModel,
                      defaultValue: "主模型：{{model}}",
                    })}
                  </span>
                </span>
                {plan && <ChatGptUsage provider={plan} />}
              </span>
            ) : (
              <button
                type="button"
                data-testid="home-context-model-unset"
                onClick={handleModelSetupClick}
                className="inline-flex items-center gap-1 font-medium text-amber-800 transition-colors hover:underline dark:text-amber-400"
              >
                <Cpu className="size-3 shrink-0" />
                <span>
                  {t("home.hero.contextModelUnset", {
                    defaultValue: "设置 AI 模型",
                  })}
                </span>
              </button>
            )}
          </div>
        </div>

        {/* Floating Smoked-Glass Command Composer */}
        <form
          data-testid="home-command-composer"
          onSubmit={(e) => {
            e.preventDefault();
            executeComposerSubmit();
          }}
          className="ks-glass-surface relative z-10 mt-2 w-full max-w-2xl rounded-2xl border p-3 transition-colors focus-within:border-primary/50"
        >
          <div className="flex items-center gap-2 px-1">
            <Search aria-hidden="true" className="size-4 shrink-0 text-primary" />
            <input
              type="text"
              aria-label={t("home.hero.composerPlaceholder")}
              data-testid="home-command-input"
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setActiveIndex(0);
                setDropdownDismissed(false);
              }}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                if (e.key === "Escape") {
                  if (showSearchDropdown) {
                    e.preventDefault();
                    setDropdownDismissed(true);
                  } else if (query) {
                    e.preventDefault();
                    setQuery("");
                  }
                  return;
                }
                if (e.key === "ArrowDown" && searchResults.length > 0) {
                  e.preventDefault();
                  setDropdownDismissed(false);
                  setActiveIndex((prev) => (prev + 1) % searchResults.length);
                  return;
                }
                if (e.key === "ArrowUp" && searchResults.length > 0) {
                  e.preventDefault();
                  setDropdownDismissed(false);
                  setActiveIndex((prev) =>
                    prev <= 0 ? searchResults.length - 1 : prev - 1,
                  );
                  return;
                }
                if (e.key === "Enter") {
                  e.preventDefault();
                  executeComposerSubmit();
                }
              }}
              placeholder={t("home.hero.composerPlaceholder")}
              className="ks-command-input w-full min-w-0 bg-transparent py-1 text-[15px] text-foreground focus:outline-none"
            />
          </div>

          {detectedUrl && (
            <div
              data-testid="home-composer-url-badge"
              className="mt-2 inline-flex max-w-full items-center gap-1.5 rounded-lg border border-cyan-500/30 bg-cyan-500/12 px-2.5 py-1 text-xs font-medium text-cyan-700 dark:text-cyan-300"
            >
              <Globe className="size-3.5 shrink-0" />
              <span className="truncate">
                {t("home.hero.composerUrlDetected", {
                  defaultValue: "已识别网页链接 · 按回车一键剪藏",
                })}
              </span>
            </div>
          )}

          {/* Bottom Action Bar */}
          <div className="mt-2 flex flex-wrap items-center justify-between gap-2 border-t border-border/50 pt-2">
            <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
              <button
                type="button"
                data-testid="home-composer-clip-btn"
                aria-label={t("home.hero.pills.quickClip", {
                  defaultValue: "网页剪藏",
                })}
                onClick={() =>
                  onOpenQuickClip(
                    detectedUrl
                      ? {
                          mode: "url",
                          url: detectedUrl,
                          courseId: selectedCourseId || null,
                        }
                      : {
                          mode: "markdown",
                          courseId: selectedCourseId || null,
                        },
                  )
                }
                className="ks-glass-pill inline-flex size-7 shrink-0 items-center justify-center rounded-full border text-muted-foreground transition-colors hover:border-primary/40 hover:text-foreground"
              >
                <Plus className="size-3.5" />
              </button>

              <select
                data-testid="home-composer-course-select"
                value={selectedCourseId}
                onChange={(e) => {
                  setSelectedCourseId(e.target.value);
                  setActiveIndex(0);
                }}
                aria-label={t("home.hero.composerAllCourses", {
                  defaultValue: "全部课程",
                })}
                className="ks-glass-pill h-7 max-w-[220px] min-w-0 truncate rounded-full border px-2.5 text-xs text-foreground/90 focus:border-primary/50 focus:outline-none"
              >
                <option value="">
                  {t("home.hero.composerAllCourses", {
                    defaultValue: "全部课程",
                  })}
                </option>
                {courses.map((course) => (
                  <option key={course.id} value={course.id}>
                    {course.title}
                  </option>
                ))}
              </select>
            </div>

            <button
              type="submit"
              data-testid="home-composer-submit"
              aria-label={t("home.hero.composerSubmitLabel", {
                defaultValue: "执行或跳转",
              })}
              className="inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-primary text-primary-foreground shadow-xs transition-transform hover:opacity-90 active:scale-95"
            >
              <ArrowUp className="size-4" />
            </button>
          </div>

          {/* Live Local Search Results Dropdown */}
          {showSearchDropdown && (
            <div
              data-testid="home-composer-results"
              className="ks-glass-dense absolute left-0 right-0 top-full z-30 mt-2 max-h-72 overflow-y-auto rounded-2xl border p-1.5"
            >
              {searchResults.length === 0 ? (
                <button
                  type="button"
                  data-testid="home-composer-no-matches"
                  onClick={() => {
                    setQuery("");
                    navigate("/review-studio");
                  }}
                  className="flex w-full items-center justify-between rounded-xl px-3 py-2.5 text-left text-xs text-muted-foreground transition-colors hover:bg-accent/50 hover:text-foreground"
                >
                  <span>
                    {t("home.hero.composerNoMatches", {
                      defaultValue: "没有找到匹配项，按回车打开复习工作台",
                    })}
                  </span>
                  <ArrowUp className="size-3.5 rotate-45" />
                </button>
              ) : (
                <div className="space-y-0.5">
                  {searchResults.map((item, idx) => {
                    const hasQuickTabs = item.kind === "course" || item.kind === "plan";
                    return (
                      <div
                        key={`${item.kind}:${item.id}`}
                        onMouseEnter={() => setActiveIndex(idx)}
                        className={cn(
                          "flex w-full min-w-0 items-center justify-between gap-2 rounded-xl px-2 py-1.5 text-xs transition-colors",
                          idx === safeActiveIndex
                            ? "bg-accent/70 text-foreground"
                            : "text-foreground/90 hover:bg-accent/40",
                        )}
                      >
                        <button
                          type="button"
                          data-testid={`home-composer-result-${item.kind}-${item.id}`}
                          onClick={() => {
                            setQuery("");
                            setDropdownDismissed(false);
                            navigate(item.to);
                          }}
                          className="flex min-w-0 flex-1 items-center justify-between gap-2 rounded-lg px-1 py-0.5 text-left"
                        >
                          <div className="flex min-w-0 flex-1 items-center gap-2">
                            {renderKindBadge(item.kind)}
                            <span className="truncate font-medium">{item.title}</span>
                          </div>
                          {item.subtitle && (
                            <span className="max-w-[140px] shrink-0 truncate text-[11px] text-muted-foreground">
                              {item.subtitle}
                            </span>
                          )}
                        </button>

                        {hasQuickTabs && (
                          <div className="flex shrink-0 items-center gap-1">
                            {(
                              [
                                {
                                  tab: "practice",
                                  label: t("home.hero.quickTabs.practice", {
                                    defaultValue: "练习",
                                  }),
                                },
                                {
                                  tab: "review",
                                  label: t("home.hero.quickTabs.review", {
                                    defaultValue: "复习",
                                  }),
                                },
                                {
                                  tab: "mistakes",
                                  label: t("home.hero.quickTabs.mistakes", {
                                    defaultValue: "错题",
                                  }),
                                },
                              ] as const
                            ).map((chip) => (
                              <button
                                key={chip.tab}
                                type="button"
                                data-testid={`home-composer-chip-${item.kind}-${item.id}-${chip.tab}`}
                                onClick={() => {
                                  setQuery("");
                                  setDropdownDismissed(false);
                                  navigate(`${item.to}?tab=${chip.tab}`);
                                }}
                                className="ks-glass-pill rounded-full border px-2 py-0.5 text-[10px] font-medium text-foreground/85 transition-colors hover:border-primary/45 hover:text-primary"
                              >
                                {chip.label}
                              </button>
                            ))}
                          </div>
                        )}
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          )}
        </form>

        <div className="mt-4 grid w-full max-w-2xl grid-cols-3 gap-2 @min-[670px]/hero:flex @min-[670px]/hero:justify-center">
          {[
            { id: "importCourseware", icon: FileUp, run: () => navigate("/files") },
            { id: "reviewStudio", icon: BookOpenCheck, run: () => navigate("/review-studio") },
            { id: "quickClip", icon: Scissors, run: () => onOpenQuickClip({ mode: "markdown", courseId: selectedCourseId || null }) },
            { id: "newPlan", icon: CalendarPlus, run: () => navigate("/plans") },
            { id: "researchLibrary", icon: GraduationCap, run: () => navigate("/research") },
          ].map(({ id, icon: Icon, run }) => (
            <button
              key={id}
              type="button"
              data-testid={`home-pill-${id}`}
              onClick={run}
              className="ks-glass-pill inline-flex min-w-0 items-center justify-center gap-1.5 rounded-xl border px-2 py-2 text-[13px] font-medium text-foreground/90 transition-colors hover:text-primary @min-[710px]/hero:px-3"
            >
              <Icon aria-hidden="true" className="size-3.5 shrink-0 text-primary" />
              <span>{t(`home.hero.pills.${id}`)}</span>
            </button>
          ))}
          <button
            type="button"
            aria-expanded={showIdeas}
            aria-controls="home-ideas"
            onClick={() => setShowIdeas((open) => !open)}
            className="inline-flex items-center justify-center gap-1 rounded-xl px-2 py-2 text-[13px] text-muted-foreground hover:bg-accent hover:text-foreground"
          >
            {t("home.hero.tryLabel")}
            <ChevronDown aria-hidden="true" className={cn("size-3.5", showIdeas && "rotate-180")} />
          </button>
        </div>
        <div id="home-ideas" hidden={!showIdeas} className="mt-3 w-full max-w-2xl">
          <div className="grid grid-cols-2 gap-2">
            {[
              { id: "reviewGuide", run: () => navigate("/review-studio") },
              { id: "clipArticle", run: () => onOpenQuickClip({ mode: "url", courseId: selectedCourseId || null }) },
              { id: "examSprint", run: () => navigate("/plans") },
              { id: "paperScout", run: () => navigate("/research") },
            ].map(({ id, run }) => (
              <button
                key={id}
                type="button"
                data-testid={`home-starter-${id}`}
                onClick={run}
                className="ks-hint flex items-center gap-2 rounded-lg px-3 py-1.5 text-left text-[13px] hover:bg-accent hover:text-foreground"
              >
                <Sparkles aria-hidden="true" className="size-3.5 shrink-0 text-primary" />
                {t(`home.hero.starters.${id}`)}
              </button>
            ))}
          </div>
        </div>
      </div>
    </section>
  );
}
