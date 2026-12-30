import { StudyLabel } from "@/components/StudyLabel";
import { useLayoutEffect, useRef, useState } from "react";
import { pastedUrl, useLearningSearch, type LearningResultKind } from "@/features/search/useLearningSearch";
import { SearchSnippet } from "@/features/search/SearchSnippet";
import { isImeComposing } from "@/lib/learningShortcuts";
import { ChatGptUsage } from "@/components/ChatGptUsage";
import { Select } from "@/components/ui/form";
import type { ProviderView } from "@/lib/ipc";
import {
  ArrowUp,
  AlertTriangle,
  BookOpen,
  BookOpenCheck,
  CalendarPlus,
  ChevronDown,
  Search,
  Cpu,
  FileText,
  FileUp,
  Globe,
  ListTodo,
  NotebookPen,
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
  simple?: boolean;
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

const RESULT_KINDS = {
  course: [BookOpen, "home.hero.resultKindCourse"],
  material: [FileText, "home.hero.resultKindMaterial"],
  plan: [ListTodo, "home.hero.resultKindPlan"],
  artifact: [Sparkles, "home.hero.resultKindArtifact"],
  note: [NotebookPen, "home.hero.resultKindNote"],
  rag: [BookOpen, "home.hero.resultKindPassage"],
  mistake: [AlertTriangle, "home.hero.resultKindMistake"],
} as const;

export function HomeCommandHero({
  simple,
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
  const [activeId, setActiveId] = useState<string | null>(null);
  const [composing, setComposing] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const activeResult = useRef<HTMLDivElement>(null);
  const pointerSelection = useRef(false);
  const [dropdownDismissed, setDropdownDismissed] = useState(false);

  const [showIdeas, setShowIdeas] = useState(false);
  const hour = new Date().getHours();
  const greetingText = hour < 12
    ? t("home.hero.greetingMorning")
    : hour < 18
      ? t("home.hero.greetingAfternoon")
      : t("home.hero.greetingEvening");

  const trimmedQuery = query.trim();
  const detectedUrl = pastedUrl(trimmedQuery);
  const showSearchDropdown =
    Boolean(trimmedQuery) && !detectedUrl && !dropdownDismissed && !composing;
  const { results: searchResults, searching, failedSources } = useLearningSearch({
    query, enabled: showSearchDropdown, courseId: selectedCourseId,
    dashboard: { courses, materials, plans, artifacts },
  });
  const safeActiveIndex = Math.max(0,
    searchResults.findIndex(item => item.kind + ":" + item.id === activeId));

  useLayoutEffect(() => {
    if (showSearchDropdown && !pointerSelection.current) {
      activeResult.current?.scrollIntoView?.({ block: "nearest" });
    }
  }, [showSearchDropdown, safeActiveIndex, trimmedQuery, selectedCourseId]);

  const handleModelSetupClick = () => {
    if (typeof window !== "undefined") {
      window.dispatchEvent(new CustomEvent(OPEN_ONBOARDING_EVENT));
    }
    navigate("/settings?tab=models");
  };

  const executeComposerSubmit = () => {
    if (composing) return;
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

    if (trimmedQuery && (dropdownDismissed || (searchResults.length === 0 && (searching || failedSources.length)))) {
      setDropdownDismissed(false);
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

  const renderKindLabel = (kind: LearningResultKind) => {
    const [Icon, labelKey] = RESULT_KINDS[kind];
    return (
      <span className="inline-flex shrink-0 items-center gap-1.5 text-xs text-muted-foreground">
        <Icon aria-hidden="true" className="size-3.5" />
        {t(labelKey)}
      </span>
    );
  };

  return (
    <section
      data-testid="home-command-hero"
      className="@container/hero relative z-20 min-w-0 pt-2 pb-1"
    >
      <div className="relative mx-auto flex w-full max-w-3xl flex-col items-center">
        {/* Time-of-day Greeting */}
        {!simple && <>
        <h1
          data-testid="home-hero-greeting"
          className="ks-prompt-title text-center text-[clamp(1.375rem,4cqi,1.75rem)] tracking-normal"
        >
          {greetingText}
        </h1>

        <div className="mt-2 flex w-full max-w-2xl flex-wrap items-center justify-between gap-2 px-1 text-[13px] text-muted-foreground">
          <div className="flex flex-wrap items-center gap-2 tabular-nums">
            {courses.length > 0 && (
              <span data-testid="home-context-courses">
                {t("home.hero.contextCourses", { count: courses.length })}
              </span>
            )}
            {courses.length > 0 && totalTodayCount > 0 && <span aria-hidden="true">·</span>}
            {totalTodayCount > 0 && (
              <span data-testid="home-context-today">
                {t("home.hero.contextToday", {
                  done: completedTodayCount,
                  total: totalTodayCount,
                })}
              </span>
            )}
          </div>

          <div className="min-w-0">
            {activeMainModel ? (
              <span data-testid="home-context-model-ready" className="flex max-w-full flex-col items-end gap-1">
                <span className="inline-flex max-w-full items-center gap-1 truncate font-medium text-muted-foreground">
                  <Cpu className="size-3.5 shrink-0" />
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
                className="inline-flex items-center gap-1.5 text-muted-foreground transition-colors hover:text-primary-text hover:underline"
              >
                <Cpu className="size-3.5 shrink-0" />
                <span>
                  {t("home.hero.contextModelUnset", {
                    defaultValue: "设置 AI 模型",
                  })}
                </span>
              </button>
            )}
          </div>
        </div>

        </>}
        <form
          data-testid="home-command-composer"
          onSubmit={(e) => {
            e.preventDefault();
            executeComposerSubmit();
          }}
          className="ks-composer group/composer @container/search relative z-10 mt-2 w-full max-w-2xl rounded-[20px] border px-2.5 pb-2 pt-3"
        >
          <div className="flex items-center gap-2 px-1.5">
            <Search aria-hidden="true" className="size-4 shrink-0 text-muted-foreground" />
            <input
              type="text"
              aria-label={t("home.hero.composerPlaceholder")}
              data-testid="home-command-input"
              ref={input}
              value={query}
              onCompositionStart={() => setComposing(true)}
              onCompositionEnd={() => setComposing(false)}
              onChange={(e) => {
                pointerSelection.current = false;
                setQuery(e.target.value);
                setActiveId(null);
                setDropdownDismissed(false);
              }}
              onKeyDown={(e) => {
                if (composing || isImeComposing(e.nativeEvent)) return;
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
                if ((e.key === "ArrowDown" || e.key === "ArrowUp") && trimmedQuery && !detectedUrl) {
                  e.preventDefault();
                  pointerSelection.current = false;
                  const step = e.key === "ArrowDown" ? 1 : -1;
                  setDropdownDismissed(false);
                  if (!searchResults.length) return;
                  const next = searchResults[(safeActiveIndex + step + searchResults.length) % searchResults.length];
                  if (next) setActiveId(next.kind + ":" + next.id);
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
              className="mt-2 inline-flex max-w-full items-center gap-1.5 px-1 text-xs text-primary-text"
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
          <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
            <div className="flex min-w-0 flex-1 items-center gap-2">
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
                className="inline-flex size-8 shrink-0 items-center justify-center rounded-full text-muted-foreground transition-colors hover:bg-foreground/6 hover:text-foreground"
              >
                <Plus className="size-[19px]" />
              </button>

              <Select
                variant="inline"
                data-testid="home-composer-course-select"
                value={selectedCourseId}
                onChange={(e) => {
                  pointerSelection.current = false;
                  setSelectedCourseId(e.target.value);
                  setActiveId(null);
                  setDropdownDismissed(false);
                }}
                aria-label={t("home.hero.composerAllCourses", {
                  defaultValue: "全部课程",
                })}
                className="ks-home-course-select h-8 w-40 min-w-0 truncate rounded-lg bg-transparent px-3 text-[13px] text-muted-foreground hover:bg-foreground/5 focus-visible:outline-primary open:bg-foreground/6 open:text-foreground"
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
              </Select>
            </div>

            <button
              type="submit"
              data-testid="home-composer-submit"
              aria-label={t("home.hero.composerSubmitLabel", {
                defaultValue: "执行或跳转",
              })}
              className="inline-flex size-8 shrink-0 items-center justify-center rounded-full bg-foreground text-background transition-colors hover:bg-foreground/85"
            >
              <ArrowUp className="size-[19px]" strokeWidth={2.3} />
            </button>
          </div>

          {/* Live Local Search Results Dropdown */}
          {showSearchDropdown && (
            <div
              data-testid="home-composer-results"
              aria-busy={searching}
              className="ks-glass-dense absolute left-0 right-0 top-full z-30 mt-2 max-h-72 overflow-y-auto rounded-2xl border p-1.5 group-has-[select:open]/composer:hidden"
            >
              {searching && (
                <p role="status" className="px-3 py-2 text-xs text-muted-foreground">{t("spotlight.rag.searching")}</p>
              )}
              {failedSources.length > 0 && (
                <div role="status" className="flex items-center justify-between gap-2 px-3 py-2 text-xs">
                  <span>{t("spotlight.partialError")}</span>
                  <button type="button" className="shrink-0 text-primary-text hover:underline" onClick={() => {
                    input.current?.focus();
                    for (const source of failedSources) void source.refetch();
                  }}>
                    {t("common.retry")}
                  </button>
                </div>
              )}
              {searchResults.length === 0 && !searching && !failedSources.length ? (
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
                        ref={idx === safeActiveIndex ? activeResult : null}
                        onMouseMove={() => {
                          pointerSelection.current = true;
                          setActiveId(item.kind + ":" + item.id);
                        }}
                        className={cn(
                          "flex w-full min-w-0 flex-col gap-1 rounded-xl px-2 py-1.5 text-xs transition-colors @min-[420px]/search:flex-row @min-[420px]/search:items-center @min-[420px]/search:gap-2",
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
                            {renderKindLabel(item.kind)}
                            <span className="min-w-0">
                              <span className="block truncate font-medium">
                                {item.kind === "material" ? item.title : <StudyLabel text={item.title} />}
                              </span>
                              {item.snippet && (
                                <span className="mt-0.5 line-clamp-2 text-xs text-muted-foreground">
                                  <SearchSnippet text={item.snippet} query={trimmedQuery} />
                                </span>
                              )}
                            </span>
                          </div>
                          {item.subtitle && (
                            <span className={cn("max-w-[30%] shrink-0 truncate text-xs text-muted-foreground",
                              item.kind !== "rag" && "hidden @min-[480px]/search:block")}>
                              <StudyLabel text={item.subtitle} />
                            </span>
                          )}
                        </button>

                        {hasQuickTabs && (
                          <div className="flex shrink-0 flex-wrap items-center gap-1">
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
                                className="rounded-md px-2 py-1 text-xs text-muted-foreground transition-colors hover:bg-primary/8 hover:text-primary-text"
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

        <div className="mt-2 flex w-full max-w-2xl flex-wrap justify-center gap-x-1 gap-y-0.5">
          {[
            { id: "importCourseware", icon: FileUp, run: () => navigate("/files") },
            { id: "reviewStudio", icon: BookOpenCheck, run: () => navigate("/review-studio") },
            { id: "quickClip", icon: Scissors, run: () => onOpenQuickClip({ mode: "markdown", courseId: selectedCourseId || null }) },
            { id: "newPlan", icon: CalendarPlus, run: () => navigate("/plans") },
          ].filter(item => !simple || item.id === "importCourseware").map(({ id, icon: Icon, run }) => (
            <button
              key={id}
              type="button"
              data-testid={`home-pill-${id}`}
              onClick={run}
              className="inline-flex min-w-0 items-center justify-center gap-1.5 rounded-lg px-2 py-2 text-[13px] font-medium text-muted-foreground transition-colors hover:bg-primary/6 hover:text-primary-text @min-[710px]/hero:px-3"
            >
              <Icon aria-hidden="true" className="size-4 shrink-0" />
              <span>{t(`home.hero.pills.${id}`)}</span>
            </button>
          ))}
          {!simple && <button
            type="button"
            aria-expanded={showIdeas}
            aria-controls="home-ideas"
            onClick={() => setShowIdeas((open) => !open)}
            className="col-span-full inline-flex items-center justify-center gap-1 rounded-lg px-2 py-2 text-[13px] text-muted-foreground transition-colors hover:bg-primary/6 hover:text-primary-text"
          >
            {t("home.hero.tryLabel")}
            <ChevronDown aria-hidden="true" className={cn("size-3.5 motion-safe:transition-transform", showIdeas && "rotate-180")} />
          </button>}
        </div>
        <div id="home-ideas" hidden={simple || !showIdeas} className="mt-3 w-full max-w-2xl">
          <div className="grid grid-cols-1 gap-2 @min-[530px]/hero:grid-cols-3">
            {[
              { id: "reviewGuide", run: () => navigate("/review-studio") },
              { id: "clipArticle", run: () => onOpenQuickClip({ mode: "url", courseId: selectedCourseId || null }) },
              { id: "examSprint", run: () => navigate("/plans") },
            ].map(({ id, run }) => (
              <button
                key={id}
                type="button"
                data-testid={`home-starter-${id}`}
                onClick={run}
                className="ks-hint flex items-center gap-2 rounded-lg px-3 py-1.5 text-left text-[13px] hover:bg-accent hover:text-foreground"
              >
                <Sparkles aria-hidden="true" className="size-4 shrink-0" />
                {t(`home.hero.starters.${id}`)}
              </button>
            ))}
          </div>
        </div>
      </div>
    </section>
  );
}
