import { useMemo, useState } from "react";
import {
  ArrowUp,
  BookOpen,
  BookOpenCheck,
  CalendarPlus,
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
  onOpenQuickClip,
}: HomeCommandHeroProps) {
  const { t } = useTranslation();
  const navigate = useNavigate();

  const [query, setQuery] = useState("");
  const [selectedCourseId, setSelectedCourseId] = useState<string>("");
  const [activeIndex, setActiveIndex] = useState(0);
  const [dropdownDismissed, setDropdownDismissed] = useState(false);

  const hour = new Date().getHours();
  const greetingText =
    hour < 12
      ? t("home.hero.greetingMorning", {
          defaultValue: "上午好，今天想攻克哪部分知识？",
        })
      : hour < 18
        ? t("home.hero.greetingAfternoon", {
            defaultValue: "下午好，有什么学习或科研任务要交给我？",
          })
        : t("home.hero.greetingEvening", {
            defaultValue: "晚上好，准备好开启高效专注学习了吗？",
          });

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
      className="ks-glass-chrome relative z-20 min-w-0 rounded-3xl border px-5 py-6 sm:px-8 sm:py-7"
    >
      {/* Decorative Clipped Radial Glow */}
      <div
        aria-hidden="true"
        className="pointer-events-none absolute inset-0 overflow-hidden rounded-3xl"
      >
        <div className="absolute -top-20 left-1/2 h-44 w-96 -translate-x-1/2 rounded-full bg-primary/12 blur-3xl" />
      </div>

      <div className="relative mx-auto flex w-full max-w-3xl flex-col items-center">
        {/* Time-of-day Greeting */}
        <h1
          data-testid="home-hero-greeting"
          className="text-center text-xl font-semibold tracking-tight text-foreground sm:text-2xl"
        >
          {greetingText}
        </h1>

        {/* 5 Quick-Intent Smoked-Glass Button Pills (NEVER <Link>!) */}
        <div className="mt-4 flex flex-wrap items-center justify-center gap-2">
          <button
            type="button"
            data-testid="home-pill-importCourseware"
            onClick={() => navigate("/files")}
            className="ks-glass-pill inline-flex items-center gap-1.5 rounded-full border px-3.5 py-1.5 text-xs font-medium text-foreground/90 transition-colors hover:border-primary/45 hover:text-primary"
          >
            <FileUp className="size-3.5 text-sky-500" />
            <span>
              {t("home.hero.pills.importCourseware", { defaultValue: "导入课件" })}
            </span>
          </button>

          <button
            type="button"
            data-testid="home-pill-reviewStudio"
            onClick={() => navigate("/review-studio")}
            className="ks-glass-pill inline-flex items-center gap-1.5 rounded-full border px-3.5 py-1.5 text-xs font-medium text-foreground/90 transition-colors hover:border-primary/45 hover:text-primary"
          >
            <BookOpenCheck className="size-3.5 text-purple-500" />
            <span>
              {t("home.hero.pills.reviewStudio", { defaultValue: "复习工作台" })}
            </span>
          </button>

          <button
            type="button"
            data-testid="home-pill-quickClip"
            onClick={() =>
              onOpenQuickClip({
                mode: "markdown",
                courseId: selectedCourseId || null,
              })
            }
            className="ks-glass-pill inline-flex items-center gap-1.5 rounded-full border px-3.5 py-1.5 text-xs font-medium text-foreground/90 transition-colors hover:border-primary/45 hover:text-primary"
          >
            <Scissors className="size-3.5 text-cyan-500" />
            <span>
              {t("home.hero.pills.quickClip", { defaultValue: "网页剪藏" })}
            </span>
          </button>

          <button
            type="button"
            data-testid="home-pill-newPlan"
            onClick={() => navigate("/plans")}
            className="ks-glass-pill inline-flex items-center gap-1.5 rounded-full border px-3.5 py-1.5 text-xs font-medium text-foreground/90 transition-colors hover:border-primary/45 hover:text-primary"
          >
            <CalendarPlus className="size-3.5 text-emerald-500" />
            <span>
              {t("home.hero.pills.newPlan", { defaultValue: "新建计划" })}
            </span>
          </button>

          <button
            type="button"
            data-testid="home-pill-researchLibrary"
            onClick={() => navigate("/research")}
            className="ks-glass-pill inline-flex items-center gap-1.5 rounded-full border px-3.5 py-1.5 text-xs font-medium text-foreground/90 transition-colors hover:border-primary/45 hover:text-primary"
          >
            <GraduationCap className="size-3.5 text-amber-500" />
            <span>
              {t("home.hero.pills.researchLibrary", { defaultValue: "文献与 Zotero" })}
            </span>
          </button>
        </div>

        {/* Starter Prompt Row ("试试：") */}
        <div className="mt-3 flex flex-wrap items-center justify-center gap-x-3 gap-y-1.5 text-xs text-muted-foreground">
          <span className="font-medium text-foreground/70">
            {t("home.hero.tryLabel", { defaultValue: "试试：" })}
          </span>
          <button
            type="button"
            data-testid="home-starter-reviewGuide"
            onClick={() => navigate("/review-studio")}
            className="transition-colors hover:text-foreground hover:underline"
          >
            {t("home.hero.starters.reviewGuide", {
              defaultValue: "一键汇总多份课件复习导学",
            })}
          </button>
          <span aria-hidden="true" className="text-border">
            ·
          </span>
          <button
            type="button"
            data-testid="home-starter-clipArticle"
            onClick={() =>
              onOpenQuickClip({
                mode: "url",
                courseId: selectedCourseId || null,
              })
            }
            className="transition-colors hover:text-foreground hover:underline"
          >
            {t("home.hero.starters.clipArticle", {
              defaultValue: "剪藏技术博客或讲义网页",
            })}
          </button>
          <span aria-hidden="true" className="text-border">
            ·
          </span>
          <button
            type="button"
            data-testid="home-starter-examSprint"
            onClick={() => navigate("/plans")}
            className="transition-colors hover:text-foreground hover:underline"
          >
            {t("home.hero.starters.examSprint", {
              defaultValue: "制定 7 天考前冲刺计划",
            })}
          </button>
          <span aria-hidden="true" className="text-border">
            ·
          </span>
          <button
            type="button"
            data-testid="home-starter-paperScout"
            onClick={() => navigate("/research")}
            className="transition-colors hover:text-foreground hover:underline"
          >
            {t("home.hero.starters.paperScout", {
              defaultValue: "检索 arXiv 前沿论文",
            })}
          </button>
        </div>

        {/* Compact Live Context Strip Above Composer */}
        <div className="mt-5 flex w-full max-w-2xl flex-wrap items-center justify-between gap-2 px-1 text-[11px] text-muted-foreground">
          <div className="flex flex-wrap items-center gap-2.5">
            <span
              data-testid="home-context-courses"
              className="inline-flex items-center gap-1 tabular-nums"
            >
              <span className="size-1.5 rounded-full bg-sky-500" />
              {t("home.hero.contextCourses", {
                count: courses.length,
                defaultValue: "{{count}} 门活跃课程",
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
              <span
                data-testid="home-context-model-ready"
                className="inline-flex max-w-full items-center gap-1 truncate font-medium text-foreground/85"
              >
                <Cpu className="size-3 shrink-0 text-purple-500" />
                <span className="truncate">
                  {t("home.hero.contextModelReady", {
                    model: activeMainModel,
                    defaultValue: "主模型：{{model}}",
                  })}
                </span>
              </span>
            ) : (
              <button
                type="button"
                data-testid="home-context-model-unset"
                onClick={handleModelSetupClick}
                className="inline-flex items-center gap-1 font-medium text-amber-600 transition-colors hover:underline dark:text-amber-400"
              >
                <Cpu className="size-3 shrink-0" />
                <span>
                  {t("home.hero.contextModelUnset", {
                    defaultValue: "未配置大模型 · 点击配置",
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
          className="ks-glass-dense relative mt-2 w-full max-w-2xl rounded-2xl border p-3 transition-colors focus-within:border-primary/50"
        >
          <div className="flex items-center gap-2 px-1">
            <input
              type="text"
              data-testid="home-command-input"
              value={query}
              onChange={(e) => {
                setQuery(e.target.value);
                setActiveIndex(0);
                setDropdownDismissed(false);
              }}
              onKeyDown={(e) => {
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
              placeholder={t("home.hero.composerPlaceholder", {
                defaultValue:
                  "搜索课程、资料与文档，粘贴 https:// 链接一键剪藏，或输入学习指令…",
              })}
              className="w-full min-w-0 bg-transparent py-1 text-sm text-foreground placeholder:text-muted-foreground focus:outline-none"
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
          <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2 border-t border-border/50 pt-2">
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
                  defaultValue: "全部星域 / 自动归档",
                })}
                className="ks-glass-pill h-7 max-w-[220px] min-w-0 truncate rounded-full border px-2.5 text-xs text-foreground/90 focus:border-primary/50 focus:outline-none"
              >
                <option value="">
                  {t("home.hero.composerAllCourses", {
                    defaultValue: "全部星域 / 自动归档",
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
                      defaultValue: "无本地匹配项 · 按回车前往复习工作台",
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
      </div>
    </section>
  );
}
