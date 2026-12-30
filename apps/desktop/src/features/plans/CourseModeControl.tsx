import { useEffect, useRef, useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link } from "react-router";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/form";
import { api, isAppError, type Course, type Material } from "@/lib/ipc";
import { useErrorText } from "@/lib/errors";
import { materialImportQueue } from "@/lib/materialImportQueue";
import { invalidateAfterPlanMutation } from "@/lib/learningCacheSync";
import { formatLocalDateYmd } from "@/lib/learningNavigation";
import type {
  Conflict,
  CourseGoal,
  CourseMode,
  Cursor,
  PlanState,
  ReviewCourseModeReq,
  SourceSummary,
} from "@/lib/reviewIpc";

interface ModeScope {
  courseId?: string | null;
  planId?: string | null;
  materials: Material[];
  disabled?: boolean;
  onOpenBudget?: () => void;
}

function useCopy() {
  const { i18n } = useTranslation();
  return (zh: string, en: string) => (i18n.language.startsWith("zh") ? zh : en);
}

export function CourseModeControl({
  courseId,
  planId,
  materials,
  disabled,
  onOpenBudget,
}: ModeScope) {
  const say = useCopy();
  const qc = useQueryClient();
  const { restoring, generation } = useStore(materialImportQueue(qc).workspace);
  const [open, setOpen] = useState(false);
  const [choice, setChoice] = useState("");
  const ids =
    (planId && materials.length) || !courseId
      ? [...new Set(materials.map((m) => m.courseId))]
      : [courseId];
  const current = ids.includes(choice) ? choice : ids[0];
  if (!current || restoring) return null;
  const courses = qc.getQueryData<Course[]>(["courses", { includeImplicit: false }]) ?? [];
  const label = (id: string) =>
    courses.find((c) => c.id === id)?.title ??
    materials.find((m) => m.courseId === id)?.title ??
    say("本课程", "This course");
  return (
    <div className="space-y-2 text-sm">
      <Button
        type="button"
        size="sm"
        variant="outline"
        data-testid="mode-open"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {say("课程学习方式", "Course study mode")}
      </Button>
      {open && (
        <div className="space-y-3 rounded-lg border p-3 text-xs">
          {ids.length > 1 && (
            <label className="block max-w-xs">
              {say("课程", "Course")}
              <Select
                data-testid="mode-course"
                value={current}
                onChange={(e) => setChoice(e.target.value)}
              >
                {ids.map((id) => (
                  <option key={id} value={id}>
                    {label(id)}
                  </option>
                ))}
              </Select>
            </label>
          )}
          <ModeReader
            key={JSON.stringify([current, planId, generation])}
            generation={generation}
            courseId={current}
            planId={planId}
            materials={materials.filter((m) => m.courseId === current)}
            disabled={disabled}
            onOpenBudget={onOpenBudget}
          />
        </div>
      )}
    </div>
  );
}

type Subject = ModeScope & { courseId: string; generation: number };

function ModeReader(scope: Subject) {
  const { t } = useTranslation();
  const say = useCopy();
  const errorText = useErrorText();
  const request = { courseIds: [scope.courseId], planIds: [] };
  const query = useQuery({
    queryKey: ["reviewPlanState", request, scope.generation],
    queryFn: () => api.reviewPlanState(request),
    retry: false,
  });
  return (
    <>
      {query.isFetching && <p role="status">{t("common.loading")}</p>}
      {query.isError && (
        <p role="alert">
          {errorText(query.error)}{" "}
          <Button type="button" size="sm" variant="outline" onClick={() => void query.refetch()}>
            {say("重试", "Retry")}
          </Button>
        </p>
      )}
      {query.data && (
        <ModeForm
          {...scope}
          snapshot={query.data}
          disabled={scope.disabled || query.isFetching || query.isError}
        />
      )}
    </>
  );
}

function editable(state: PlanState, courseId: string) {
  const mode = state.modes.find((m) => m.courseId === courseId);
  const goal = state.draft.courses.find((g) => g.courseId === courseId);
  return {
    version: state.version,
    mode: mode?.mode ?? ("" as const),
    cursor: mode?.cursor ?? null,
    goal: goal?.goal ?? ("coverage" as const),
    examDay: goal?.examDay ?? "",
  };
}

function validCursor(source: SourceSummary | undefined, cursor: Cursor | null) {
  if (
    !cursor ||
    !source ||
    cursor.revision !== source.revision ||
    cursor.materialId !== source.materialId
  )
    return false;
  if (cursor.page !== null) {
    const page = source.pages[cursor.page - 1];
    return page?.state === "ready" || page?.state === "partial";
  }
  const chapter = source.chapters.find((c) => c.id === cursor.chapterId);
  return (
    !!chapter &&
    source.pages
      .slice(chapter.startPage - 1, chapter.endPage)
      .some((page) => page.state === "ready" || page.state === "partial")
  );
}

function sameCursor(a: Cursor | null, b: Cursor | null) {
  return (
    !!a &&
    !!b &&
    a.materialId === b.materialId &&
    a.revision === b.revision &&
    a.page === b.page &&
    a.chapterId === b.chapterId
  );
}

function expired(day: string, minute: number | null | undefined, now: Date) {
  const today = formatLocalDateYmd(now);
  return (
    day < today ||
    (day === today && minute != null && minute <= now.getHours() * 60 + now.getMinutes())
  );
}

function ModeForm({
  courseId,
  planId,
  materials,
  generation,
  snapshot,
  disabled,
  onOpenBudget,
}: Subject & { snapshot: PlanState }) {
  const qc = useQueryClient();
  const workspace = materialImportQueue(qc).workspace;
  const say = useCopy();
  const errorText = useErrorText();
  const [draft, setDraft] = useState(() => editable(snapshot, courseId));
  const [file, setFile] = useState(draft.cursor?.materialId ?? "");
  const [by, setBy] = useState(draft.cursor?.page ? "page" : "chapter");
  const [conflicts, setConflicts] = useState<Conflict[]>([]);
  const [error, setError] = useState("");
  const [saved, setSaved] = useState("");
  const [rejected, setRejected] = useState(false);
  const [pending, setPending] = useState(false);
  const sending = useRef(false);
  const [now, setNow] = useState(() => new Date());
  useEffect(() => {
    const timer = window.setInterval(() => setNow(new Date()), 60000);
    return () => window.clearInterval(timer);
  }, []);
  const stale = rejected || draft.version !== snapshot.version;
  const current = snapshot.modes.find((m) => m.courseId === courseId);
  const stored = snapshot.draft.courses.find((g) => g.courseId === courseId);
  const owner = stored?.planId ?? planId ?? null;
  const href = owner ? "/plans/" + encodeURIComponent(owner) + "?tab=schedule" : "/plans";
  const classroom = draft.mode === "classroom";
  const target = draft.mode === "goal";
  const end = target ? draft.examDay : stored?.examDay;
  const today = formatLocalDateYmd(now);
  const past = !!end && expired(end, stored?.examMinute, now);
  const days = snapshot.draft.days
    .filter((d) => d.day >= today)
    .map((d) => ({ ...d, allocations: d.allocations.filter((a) => a.courseId === courseId) }))
    .filter((d) => d.allocations.length > 0);
  const assigned = new Map(
    snapshot.dayAllocations?.map((d) => [
      d.day,
      d.allocations.find((a) => a.courseId === courseId)?.minutes,
    ]),
  );
  const available = days.filter(
    (d) =>
      (!end || d.day <= end) &&
      d.totalMinutes > 0 &&
      (assigned.get(d.day) ??
        d.allocations[0].lockedMinutes ??
        d.allocations[0].requestedMinutes ??
        0) > 0,
  );
  const hasTime = available.length > 0;
  const examTime =
    stored?.examMinute == null
      ? ""
      : [Math.floor(stored.examMinute / 60), stored.examMinute % 60]
          .map((n) => String(n).padStart(2, "0"))
          .join(":");
  const needsBudget = (classroom || target) && (!owner || !hasTime);
  const chooseSource = classroom && !past && !needsBudget;
  // Course previews can contain more materials than the plan owning the budget.
  const checkPlan = !!owner && (owner !== planId || !materials.length);
  const plans = useQuery({
    queryKey: ["plans"],
    queryFn: api.planList,
    enabled: chooseSource && checkPlan,
    retry: false,
  });
  const scope = plans.data?.find((p) => p.id === owner);
  const wholeCourse = !materials.length && scope?.courseId === courseId && !scope.materialIds.length;
  const courseFiles = useQuery({
    queryKey: ["materials", { courseId }],
    queryFn: () => api.materialList({ courseId }),
    enabled: chooseSource && wholeCourse && !plans.isFetching && !plans.isError,
    retry: false,
  });
  const files = (wholeCourse ? (courseFiles.data ?? []) : materials).filter(
    (m) =>
      m.courseId === courseId &&
      m.parseStatus === "ready" &&
      (!checkPlan ||
        (scope &&
          (scope.materialIds.length
            ? scope.materialIds.includes(m.id)
            : scope.courseId === courseId))),
  );
  const checkingScope = (checkPlan && plans.isFetching) || (wholeCourse && courseFiles.isFetching);
  const scopeError =
    checkPlan && plans.isError ? plans : wholeCourse && courseFiles.isError ? courseFiles : null;
  const materialId = files.find((m) => m.id === file)?.id ?? files[0]?.id ?? "";
  const sources = useQuery({
    queryKey: ["reviewSourceList", generation, [materialId]],
    queryFn: () => api.reviewSourceList({ materialIds: [materialId] }),
    enabled: chooseSource && !!materialId && !checkingScope && !scopeError,
    retry: false,
  });
  const source = sources.data?.find((s) => s.materialId === materialId && s.revision);
  const cursor = draft.cursor;
  const verified = validCursor(source, cursor);
  const activeCursor =
    cursor && cursor.revision === source?.revision && cursor.materialId === materialId
      ? cursor
      : null;
  const ready =
    !disabled &&
    !pending &&
    !stale &&
    !!draft.mode &&
    (draft.mode === "free" ||
      (!needsBudget &&
        !past &&
        (target
          ? !!end
          : verified && !sources.isFetching && !sources.isError && !scopeError && !checkingScope)));
  const names = {
    classroom: say("跟随课堂", "Follow class"),
    free: say("自由探索", "Free exploration"),
    goal: say("目标学习", "Goal-based study"),
  };
  const reasons = {
    locked: say("可用额度不足或已锁定", "Insufficient or locked time"),
    manual: say("手动安排冲突", "Manual schedule conflict"),
    completed: say("已完成活动超额", "Completed work exceeds budget"),
    overlap: say("时段重叠", "Overlapping times"),
    staleCursor: say(
      "课堂进度已失效，请重新选择章节或物理页。",
      "Class position changed. Select a chapter or physical page again.",
    ),
  };

  function update(patch: Partial<typeof draft>) {
    setDraft({ ...draft, ...patch });
    setError("");
    setConflicts([]);
    setSaved("");
  }
  function choose(chapterId: string | null, page: number | null) {
    update({
      cursor:
        source && (chapterId || page !== null)
          ? { materialId, revision: source.revision, chapterId, page }
          : null,
    });
  }

  async function submit() {
    if (!ready || !draft.mode || sending.current) return;
    const time = new Date();
    if (
      draft.mode !== "free" &&
      (today !== formatLocalDateYmd(time) || (end && expired(end, stored?.examMinute, time)))
    ) {
      setNow(time);
      return;
    }
    const req: ReviewCourseModeReq = {
      courseId,
      planId: owner,
      version: draft.version,
      mode: draft.mode,
      cursor: classroom ? cursor : null,
      goal:
        target && owner
          ? {
              ...stored,
              courseId,
              planId: owner,
              goal: draft.goal,
              examDay: draft.examDay,
              focusKpIds: stored?.focusKpIds ?? [],
            }
          : null,
      days: target ? days : [],
    };
    sending.current = true;
    setPending(true);
    setError("");
    setSaved("");
    setConflicts([]);
    const live = () =>
      workspace.getState().generation === generation && !workspace.getState().restoring;
    try {
      const next = await api.reviewCourseMode(req);
      if (!live()) return;
      if (next.conflicts.length) {
        setConflicts(next.conflicts);
        if (next.conflicts.some((c) => c.reason === "staleCursor")) {
          setDraft({ ...draft, cursor: null });
          await qc.invalidateQueries({ queryKey: ["reviewSourceList"] });
        }
        return;
      }
      const actual = next.modes.find((m) => m.courseId === courseId);
      const accepted = next.draft.courses.find((g) => g.courseId === courseId);
      if (
        next.version === draft.version ||
        next.draft.version !== next.version ||
        actual?.mode !== req.mode ||
        (classroom && !sameCursor(actual.cursor, req.cursor)) ||
        (target &&
          (!accepted ||
            accepted.planId !== owner ||
            accepted.goal !== draft.goal ||
            accepted.examDay !== draft.examDay))
      ) {
        setError(
          say(
            "无法确认切换结果，请刷新后核对。",
            "Could not confirm the change. Refresh and check the current mode.",
          ),
        );
      } else {
        setDraft(editable(next, courseId));
        setSaved(next.version);
      }
      await invalidateAfterPlanMutation(qc);
    } catch (e) {
      if (!live()) return;
      if (isAppError(e) && e.code === "review_request_conflict") setRejected(true);
      else setError(errorText(e));
      await invalidateAfterPlanMutation(qc);
    } finally {
      sending.current = false;
      setPending(false);
    }
  }

  const paused = current?.mode === "free";
  return (
    <>
      <p data-testid="mode-current">
        {say("当前方式", "Current mode")} ·{" "}
        {current ? names[current.mode] : say("尚未设置", "Not set")}
      </p>
      {stale && (
        <p data-testid="mode-stale" role="alert">
          {say(
            "课程或计划已变化，请重新核对最新设置。",
            "The course or plan changed. Review the latest settings.",
          )}
          <Button
            type="button"
            data-testid="mode-reset"
            size="sm"
            variant="outline"
            disabled={disabled || pending}
            onClick={() => {
              const fresh = editable(snapshot, courseId);
              setRejected(false);
              setFile(fresh.cursor?.materialId ?? "");
              setBy(fresh.cursor?.page ? "page" : "chapter");
              update(fresh);
            }}
          >
            {say("载入最新设置", "Load latest settings")}
          </Button>
        </p>
      )}
      <fieldset disabled={pending || disabled || stale} className="min-w-0 space-y-2">
        <div className="flex flex-wrap items-end gap-2">
          <label>
            {say("切换为", "Switch to")}
            <Select
              data-testid="mode-select"
              value={draft.mode}
              onChange={(e) => update({ mode: e.target.value as CourseMode["mode"] })}
            >
              <option disabled value="">
                {say("选择学习方式", "Choose a mode")}
              </option>
              {Object.entries(names).map(([value, name]) => (
                <option key={value} value={value}>
                  {name}
                </option>
              ))}
            </Select>
          </label>
          {target && (
            <>
              <label>
                {say("学习目标", "Goal")}
                <Select
                  data-testid="mode-goal"
                  value={draft.goal}
                  onChange={(e) => update({ goal: e.target.value as CourseGoal["goal"] })}
                >
                  <option value="coverage">{say("全面覆盖", "Coverage")}</option>
                  <option value="pass">{say("及格", "Pass")}</option>
                  <option value="highScore">{say("高分", "High score")}</option>
                </Select>
              </label>
              <label>
                {say("考试日期", "Exam date")}
                <Input
                  type="date"
                  min={today}
                  data-testid="mode-exam"
                  value={draft.examDay}
                  onChange={(e) => update({ examDay: e.target.value })}
                />
              </label>
            </>
          )}
        </div>
        {draft.mode === "free" && (
          <p className="text-muted-foreground">
            {say(
              "仅暂停本课的自动安排和待办提醒。目标、进度和任务仍保留，可以继续手动学习。",
              "Pause automatic scheduling and reminders for this course only. Goals, progress and tasks stay available for manual study.",
            )}
          </p>
        )}
        {paused && (
          <p className="text-muted-foreground">
            {say(
              "设置预算后仍保持暂停。选好跟随课堂或目标学习并确认后，才恢复本课安排。",
              "Setting a budget keeps this course paused. Confirm Follow class or Goal-based study to resume scheduling.",
            )}
          </p>
        )}
        {(classroom || target) && past && (
          <p data-testid="mode-expired" role="alert">
            {say(
              "考试日期或时刻已过，请在目标学习中重新设置考试日期。",
              "The exam date or time has passed. Set a new date in Goal-based study.",
            )}
          </p>
        )}
        {(needsBudget || (paused && !hasTime)) && (
          <p>
            {say(
              "本课暂无有效的学习时间。请先在计划中设置并发布本课的每日预算。",
              "No study time is available for this course. Set and publish its daily budget in a plan first.",
            )}{" "}
            <Link
              className="text-primary underline"
              data-testid="mode-budget"
              to={href}
              onClick={(e) => {
                if (onOpenBudget && owner === planId && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
                  e.preventDefault();
                  onOpenBudget();
                }
              }}
            >
              {say("查看计划", "View plan")}
            </Link>
          </p>
        )}
        {chooseSource && (
          <div className="flex flex-wrap items-end gap-2">
            {files.length > 0 && (
              <label>
                {say("课堂资料", "Class material")}
                <Select
                  value={materialId}
                  data-testid="mode-material"
                  onChange={(e) => {
                    setFile(e.target.value);
                    update({ cursor: null });
                  }}
                >
                  {files.map((m) => (
                    <option key={m.id} value={m.id}>
                      {m.title}
                    </option>
                  ))}
                </Select>
              </label>
            )}
            {sources.isFetching || checkingScope ? (
              <p role="status">{say("正在核对资料…", "Checking materials…")}</p>
            ) : sources.isError || scopeError ? (
              <p role="alert">
                {errorText(scopeError?.error ?? sources.error)}{" "}
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={() => void (scopeError ?? sources).refetch()}
                >
                  {say("重试", "Retry")}
                </Button>
              </p>
            ) : !source ? (
              <p>{say("请先准备好本课资料。", "Prepare this course’s materials first.")}</p>
            ) : (
              <>
                <label>
                  {say("课堂进度", "Class position")}
                  <Select
                    data-testid="mode-by"
                    value={by}
                    onChange={(e) => {
                      setBy(e.target.value);
                      update({ cursor: null });
                    }}
                  >
                    <option value="chapter">{say("按章节", "By chapter")}</option>
                    <option value="page">{say("按物理页", "By physical page")}</option>
                  </Select>
                </label>
                {by === "chapter" ? (
                  <label>
                    {say("当前章节", "Chapter")}
                    <Select
                      data-testid="mode-chapter"
                      value={activeCursor?.chapterId ?? ""}
                      onChange={(e) => choose(e.target.value, null)}
                    >
                      <option value="">
                        {source.chapters.length
                          ? say("选择章节", "Choose chapter")
                          : say("暂无章节，请改用物理页", "No chapters. Use a physical page.")}
                      </option>
                      {source.chapters.map((c) => (
                        <option key={c.id} value={c.id}>
                          {c.title} ({c.startPage}–{c.endPage})
                        </option>
                      ))}
                    </Select>
                  </label>
                ) : (
                  <label>
                    {say("物理页", "Physical page")} (1–{source.pageCount})
                    <Input
                      type="number"
                      min={1}
                      max={source.pageCount}
                      step={1}
                      data-testid="mode-page"
                      value={activeCursor?.page ?? ""}
                      onChange={(e) => choose(null, e.target.value ? e.target.valueAsNumber : null)}
                    />
                  </label>
                )}
                {cursor && !verified && <p role="alert">{reasons.staleCursor}</p>}
              </>
            )}
          </div>
        )}
        {(classroom || target) && hasTime && (
          <p data-testid="mode-limit" className="text-muted-foreground">
            {end && (
              <span>
                {say("考试", "Exam")} {end} {examTime} ·{" "}
              </span>
            )}
            {available.length} {say("个学习日", "study days")}
            {assigned.get(available[0].day) != null && (
              <span>
                {" "}
                · {available[0].day} {assigned.get(available[0].day)} {say("分钟", "min")}
              </span>
            )}
            <br />
            {say(
              "只在本课已确认的时间内重新安排未完成的活动，其他课程不变。",
              "Only unfinished activities within this course’s confirmed budget will be rescheduled. Other courses stay unchanged.",
            )}
          </p>
        )}
        <Button
          type="button"
          size="sm"
          data-testid="mode-apply"
          disabled={!ready}
          onClick={() => void submit()}
        >
          {pending ? say("正在切换…", "Switching…") : say("确认切换", "Confirm change")}
        </Button>
      </fieldset>
      {!!conflicts.length && (
        <div role="alert" data-testid="mode-conflicts">
          <p>{say("未切换，原有安排保持不变。", "No change was made to the mode or schedule.")}</p>
          {conflicts.map((c, i) => (
            <p key={i}>
              {c.day} · {reasons[c.reason]}{" "}
              {c.shortfallMinutes > 0 &&
                say(
                  "还差 " + c.shortfallMinutes + " 分钟",
                  "Short by " + c.shortfallMinutes + " min",
                )}
            </p>
          ))}
        </div>
      )}
      {error && (
        <p role="alert" data-testid="mode-error">
          {error}
        </p>
      )}
      {saved === snapshot.version && !disabled && !stale && !pending && current && (
        <p role="status" data-testid="mode-saved">
          {say("已切换为", "Switched to")} {names[current.mode]}
        </p>
      )}
    </>
  );
}
