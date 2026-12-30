import { hashKey, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useStore } from "zustand";
import { Button } from "@/components/ui/button";
import { Input, Select } from "@/components/ui/form";
import { useErrorText } from "@/lib/errors";
import {
  api,
  isAppError,
  type Course,
  type KnowledgePointView,
  type Material,
  type PlanDailyTaskView,
  type StudyPlan,
} from "@/lib/ipc";
import { invalidateAfterPlanMutation } from "@/lib/learningCacheSync";
import { formatLocalDateYmd } from "@/lib/learningNavigation";
import { materialImportQueue } from "@/lib/materialImportQueue";
import {
  decodePlanDraft,
  type Allocation,
  type CourseGoal,
  type DayInput,
  type Move,
  type PlanDraft,
  type PlanState,
  type Scheduled,
} from "@/lib/reviewIpc";

export interface PlanScope {
  plan: StudyPlan;
  courses: Course[];
  materials: Material[];
}

function useCopy() {
  const { i18n } = useTranslation();
  return (zh: string, en: string) => (i18n.language.startsWith("zh") ? zh : en);
}

function clock(minute?: number | null) {
  if (minute == null) return "";
  return [Math.floor(minute / 60), minute % 60].map((v) => String(v).padStart(2, "0")).join(":");
}

function readTime(value: string) {
  if (!value) return null;
  const [h, m] = value.split(":").map(Number);
  return h * 60 + m;
}

function toggle(ids: string[], id: string) {
  return ids.includes(id) ? ids.filter((i) => i !== id) : [...ids, id];
}

function initialAllocation(courseId: string): Allocation {
  return { courseId, lockedMinutes: null, requestedMinutes: null };
}

function draftKey(d: PlanDraft) {
  return hashKey([
    {
      ...d,
      confirmedLegacyTaskIds: d.confirmedLegacyTaskIds ?? [],
      courses: d.courses.map((g) => ({ ...g, examMinute: g.examMinute ?? null })),
    },
  ]);
}

function valid(draft: PlanDraft, plan: StudyPlan, ids: string[], today: string) {
  if (!draft.courses.length || !draft.days.length) return false;
  if (
    draft.courses.some(
      (g) => !ids.includes(g.courseId) || g.planId !== plan.id || g.examDay < today,
    )
  )
    return false;
  if (
    draft.days.some((d) => d.day < today) ||
    draft.moves.some((m) => !draft.days.some((d) => d.day === m.day))
  )
    return false;
  try {
    decodePlanDraft(draft);
    return true;
  } catch {
    return false;
  }
}

function FocusPoints({
  goal,
  materials,
  update,
}: {
  goal: CourseGoal;
  materials: Material[];
  update: (ids: string[]) => void;
}) {
  const say = useCopy();
  const [open, setOpen] = useState(false);
  const courseId = goal.courseId;
  const points = useQuery({
    queryKey: ["knowledgePoints", { courseId, materialId: null }],
    queryFn: () => api.knowledgePointsList({ courseId }),
    enabled: open,
  });
  const available = new Map(
    (points.data ?? [])
      .filter(
        (p) =>
          p.courseId === courseId &&
          (!materials.length || materials.some((m) => m.id === p.materialId)),
      )
      .map((p) => [p.id, p.title]),
  );
  for (const id of goal.focusKpIds)
    if (!available.has(id)) available.set(id, say("已选知识点", "Selected topic"));
  return (
    <details onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary className="cursor-pointer">
        {say("重点知识点", "Focus topics")} ({goal.focusKpIds.length})
      </summary>
      {points.isError && <p role="alert">{say("知识点加载失败", "Unable to load topics")}</p>}
      {points.isSuccess && !available.size && <p>{say("暂无知识点", "No topics yet")}</p>}
      <div className="max-h-32 overflow-y-auto">
        {Array.from(available, ([id, title]) => (
          <label className="block" key={id}>
            <input
              type="checkbox"
              checked={goal.focusKpIds.includes(id)}
              onChange={() => update(toggle(goal.focusKpIds, id))}
            />{" "}
            {title}
          </label>
        ))}
      </div>
    </details>
  );
}

export function AllocationEditor({
  expanded,
  onExpand,
  disabled,
  ...scope
}: PlanScope & {
  expanded?: boolean;
  onExpand?: (open: boolean) => void;
  disabled?: boolean;
}) {
  const say = useCopy();
  const { t } = useTranslation();
  const qc = useQueryClient();
  const { generation, restoring } = useStore(materialImportQueue(qc).workspace);
  const errorText = useErrorText();
  const [localOpen, setLocalOpen] = useState(false);
  const open = expanded ?? localOpen;
  const [publishing, setPublishing] = useState(false);
  const request = { planIds: [scope.plan.id], courseIds: [] };
  const state = useQuery({
    queryKey: ["reviewPlanState", request],
    queryFn: () => api.reviewPlanState(request),
    enabled: open && !restoring,
    retry: false,
  });
  return (
    <section className="space-y-3 rounded-xl border p-3 text-sm">
      <Button
        variant="outline"
        size="sm"
        type="button"
        data-testid="budget-open"
        disabled={restoring || publishing || disabled}
        aria-expanded={open}
        onClick={() => (onExpand ?? setLocalOpen)(!open)}
      >
        {say("每日时间与考试目标", "Daily budget and exam goals")}
      </Button>
      {open && !restoring && (
        <>
          {state.isFetching && <p role="status">{t("common.loading")}</p>}
          {state.isError && (
            <p role="alert">
              {errorText(state.error)}{" "}
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => void state.refetch()}
              >
                {say("重试", "Retry")}
              </Button>
            </p>
          )}
          {state.data && (
            <BudgetForm
              key={generation}
              {...scope}
              snapshot={state.data}
              publishing={publishing}
              setPublishing={setPublishing}
              busy={state.isFetching || state.isError || !!disabled}
            />
          )}
        </>
      )}
    </section>
  );
}

// Resolve references from the current workspace without fetching each activity's details.
function usePlanLabels({ plan, courses, materials }: PlanScope) {
  const say = useCopy();
  const { t } = useTranslation();
  const qc = useQueryClient();
  const plans = new Map(
    (qc.getQueryData<StudyPlan[]>(["plans"]) ?? []).map((p) => [p.id, p.title]),
  );
  plans.set(plan.id, plan.title);
  const courseName = (id: string) =>
    courses.find((c) => c.id === id)?.title ??
    materials.find((m) => m.courseId === id)?.title ??
    say("其他课程", "Another course");
  const points = new Map<string, string>();
  const ref = (courseId: string, id: string) => JSON.stringify([courseId, id]);
  for (const [, list] of qc.getQueriesData<KnowledgePointView[]>({
    queryKey: ["knowledgePoints"],
  })) {
    if (!Array.isArray(list)) continue;
    for (const p of list) {
      if (
        plan.materialIds.length
          ? materials.some((m) => m.courseId === p.courseId && m.id === p.materialId)
          : p.courseId === plan.courseId
      )
        points.set(ref(p.courseId, p.id), p.title);
    }
  }
  const rows = qc.getQueryData<PlanDailyTaskView[]>(["planSchedule", { planId: plan.id }]) ?? [];
  const activityNames = new Map<string, string>();
  for (const task of rows) {
    if (task.planId !== plan.id) continue;
    if (task.occurrenceKey) activityNames.set(task.occurrenceKey, task.title);
    activityNames.set(task.id, task.title);
    if (task.courseId && task.kpId && task.kpTitle)
      points.set(ref(task.courseId, task.kpId), task.kpTitle);
  }
  const topic = (courseId: string, kpId: string | null) =>
    kpId ? (points.get(ref(courseId, kpId)) ?? say("知识点", "Topic")) : "";
  const sources = (ids: string[]) => {
    const names = ids.map((id) => plans.get(id)).filter(Boolean);
    if (names.length < ids.length)
      names.push(
        say(`共 ${ids.length} 份计划`, `${ids.length} ${ids.length === 1 ? "plan" : "plans"}`),
      );
    return names.join(" · ");
  };
  const activity = (task: Scheduled) =>
    [
      courseName(task.courseId),
      activityNames.get(task.occurrenceKey) ??
        (task.taskId && activityNames.get(task.taskId)) ??
        t(`home.stages.${task.stage}.title`),
      topic(task.courseId, task.kpId),
    ]
      .filter(Boolean)
      .join(" · ");
  const conflict = (key: string, tasks: Scheduled[]) => {
    const task = tasks.find((t) => t.occurrenceKey === key);
    return task ? activity(task) : (activityNames.get(key) ?? say("相关活动", "Related activity"));
  };
  return { name: courseName, topic, sources, activity, conflict };
}

// A course-wide snapshot can include work charged to another plan. Keep it in
// the breakdown, but never copy those moves into this plan's editable draft.
function editableDraft(state: PlanState, planId: string): PlanDraft {
  const allowed = new Set(
    state.tasks
      .filter((task) => task.planIds.includes(planId) && !task.completed && !task.legacy)
      .map((task) => task.occurrenceKey),
  );
  return {
    ...state.draft,
    moves: state.draft.moves.filter((move) => allowed.has(move.occurrenceKey)),
    confirmedLegacyTaskIds: [],
  };
}

function BudgetForm({
  plan,
  courses,
  materials,
  snapshot,
  busy,
  publishing,
  setPublishing,
}: PlanScope & {
  snapshot: PlanState;
  busy: boolean;
  publishing: boolean;
  setPublishing: (v: boolean) => void;
}) {
  const say = useCopy();
  const { t } = useTranslation();
  const errorText = useErrorText();
  const [draft, setDraft] = useState(() => editableDraft(snapshot, plan.id));
  const [preview, setPreview] = useState<PlanState>();
  const [suggestions, setSuggestions] = useState<Scheduled[]>([]);
  const [working, setWorking] = useState(false);
  const [published, setPublished] = useState<string>();
  const qc = useQueryClient();
  const workspace = materialImportQueue(qc).workspace;
  const sending = useRef(false);
  const [error, setError] = useState("");
  const sequence = useRef(0);
  const dragged = useRef<Scheduled | null>(null);
  // Temporarily excluded courses keep their unsaved inputs locally, outside the request.
  const paused = useRef(new Map<string, PlanDraft>());
  useEffect(
    () => () => {
      sequence.current++;
    },
    [],
  );
  const today = formatLocalDateYmd();
  const ids = plan.materialIds.length
    ? [...new Set(materials.map((m) => m.courseId))]
    : plan.courseId
      ? [plan.courseId]
      : [];
  const labels = usePlanLabels({ plan, courses, materials });
  const { name } = labels;
  const stale = draft.version !== snapshot.version;
  const invalid = !valid(draft, plan, ids, today);
  const active = (id: string) => draft.courses.some((g) => g.courseId === id);
  const confirmed = draft.confirmedLegacyTaskIds ?? [];
  const result = !stale && !busy && !invalid ? preview : undefined;
  const belongs = (task: Scheduled) => task.planIds.includes(plan.id);
  const saved = snapshot.tasks.filter(belongs);
  const tasks = [
    ...saved,
    ...suggestions.filter(
      (s) => belongs(s) && !saved.some((a) => a.occurrenceKey === s.occurrenceKey),
    ),
  ];

  function edit(change: Partial<PlanDraft>) {
    sequence.current++;
    setPublished(undefined);
    setError("");
    setWorking(false);
    setPreview(undefined);
    const next = { ...draft, ...change };
    if (change.days && next.confirmedLegacyTaskIds?.length) {
      const included = tasks.filter(
        (task) =>
          task.legacy &&
          task.taskId &&
          !task.completed &&
          task.planIds.includes(plan.id) &&
          next.days.some((day) => day.day === task.day),
      );
      next.confirmedLegacyTaskIds = next.confirmedLegacyTaskIds.filter((id) =>
        included.some((task) => task.taskId === id),
      );
      next.moves = next.moves.filter(
        (move) =>
          !tasks.some(
            (task) =>
              task.legacy && task.occurrenceKey === move.occurrenceKey && !included.includes(task),
          ),
      );
    }
    setDraft(next);
  }

  async function calculate() {
    const request = ++sequence.current;
    setPublished(undefined);
    setError("");
    setWorking(true);
    setPreview(undefined);
    try {
      const next = await api.reviewPlanPreview(draft);
      if (request !== sequence.current) return;
      if (next.version !== draft.version || draftKey(next.draft) !== draftKey(draft)) {
        setError(
          say(
            "预览与当前草稿不符，请重新获取。",
            "Preview no longer matches this draft. Reload the plan.",
          ),
        );
        return;
      }
      setPreview(next);
      if (!next.conflicts.length) setSuggestions(next.tasks);
    } catch (e) {
      if (request === sequence.current) {
        setError(errorText(e));
        if (isAppError(e) && e.code === "review_request_conflict") {
          await qc.invalidateQueries({ queryKey: ["reviewPlanState"] });
        }
      }
    } finally {
      if (request === sequence.current) setWorking(false);
    }
  }

  async function applyPreview(current: PlanState) {
    if (
      sending.current ||
      current.conflicts.length ||
      current.version !== draft.version ||
      !valid(draft, plan, ids, formatLocalDateYmd())
    )
      return;
    sending.current = true;
    setPublishing(true);
    const request = ++sequence.current;
    const generation = workspace.getState().generation;
    setError("");
    try {
      const next = await api.reviewPlanApply({ draft, digest: current.digest });
      if (workspace.getState().generation !== generation) return;
      if (next.conflicts.length) {
        if (request === sequence.current) setPreview(next);
        return;
      }
      if (next.version === draft.version || next.draft.version !== next.version) {
        if (request === sequence.current) {
          setPreview(undefined);
          setError(
            say(
              "无法确认发布结果，请刷新后核对。",
              "Publication could not be confirmed. Refresh and check your schedule.",
            ),
          );
        }
      } else if (request === sequence.current) {
        paused.current.clear();
        setSuggestions([]);
        setPreview(undefined);
        setDraft(editableDraft(next, plan.id));
        setPublished(next.version);
      }
      await invalidateAfterPlanMutation(qc);
    } catch (e) {
      if (workspace.getState().generation !== generation) return;
      if (request === sequence.current) {
        setPreview(undefined);
        setError(errorText(e));
      }
      // A lost acknowledgement may still have committed the transaction.
      await invalidateAfterPlanMutation(qc);
    } finally {
      sending.current = false;
      setPublishing(false);
    }
  }

  function toggleCourse(id: string) {
    if (!active(id)) {
      const previous = paused.current.get(id);
      const goal = previous?.courses.find((c) => c.courseId === id) ?? {
        courseId: id,
        planId: plan.id,
        examDay: plan.deadline ? new Date(plan.deadline).toISOString().slice(0, 10) : "",
        focusKpIds: [],
        goal: "coverage" as const,
      };
      edit({
        courses: [...draft.courses, goal],
        days: draft.days.map((d) => ({
          ...d,
          allocations: [
            ...d.allocations,
            previous?.days
              .find((day) => day.day === d.day)
              ?.allocations.find((a) => a.courseId === id) ?? initialAllocation(id),
          ],
        })),
        moves: [
          ...draft.moves,
          ...(previous?.moves.filter(
            (m) =>
              draft.days.some((day) => day.day === m.day) &&
              tasks.some(
                (task) =>
                  task.courseId === id &&
                  task.occurrenceKey === m.occurrenceKey &&
                  !task.legacy &&
                  !task.completed,
              ),
          ) ?? []),
        ],
      });
    } else {
      paused.current.set(id, draft);
      const others = tasks.filter((task) => task.courseId !== id);
      edit({
        courses: draft.courses.filter((g) => g.courseId !== id),
        days: draft.days.map((d) => ({
          ...d,
          allocations: d.allocations.filter((a) => a.courseId !== id),
        })),
        moves: draft.moves.filter((m) =>
          others.some((task) => task.occurrenceKey === m.occurrenceKey),
        ),
        confirmedLegacyTaskIds: confirmed.filter((key) =>
          others.some((task) => task.taskId === key),
        ),
      });
    }
  }

  function changeDay(index: number, patch: Partial<DayInput>) {
    edit({ days: draft.days.map((day, i) => (index === i ? { ...day, ...patch } : day)) });
  }

  function move(task: Scheduled, patch: Partial<Omit<Move, "occurrenceKey">>) {
    const key = task.occurrenceKey;
    const existing = draft.moves.find((m) => m.occurrenceKey === key);
    const { day, startMinute, minutes } = task;
    const next = { occurrenceKey: key, day, startMinute, minutes, ...existing, ...patch };
    edit({ moves: [...draft.moves.filter((m) => m.occurrenceKey !== key), next] });
  }

  function movable(task: Scheduled) {
    return (
      belongs(task) &&
      !task.completed &&
      active(task.courseId) &&
      (!task.legacy || (!!task.taskId && confirmed.includes(task.taskId)))
    );
  }
  return (
    <div className="space-y-3 text-xs">
      {stale && (
        <p role="alert">
          {say("计划已变化，原预览失效。", "The plan changed. Your preview has expired.")}
        </p>
      )}
      <Button
        type="button"
        size="sm"
        variant="ghost"
        data-testid="budget-reset"
        disabled={busy || publishing}
        onClick={() => {
          paused.current.clear();
          edit(editableDraft(snapshot, plan.id));
          setSuggestions([]);
        }}
      >
        {say("还原已保存的设置", "Restore saved settings")}
      </Button>
      <fieldset disabled={busy || stale || publishing} className="min-w-0 space-y-3">
        <legend className="text-sm font-medium">
          {say("选择参与分配的课程", "Participating courses")}
        </legend>
        <p className="text-muted-foreground">
          {say(
            "其他课程的额度保持冻结。考试日只填考前可用分钟。",
            "Other course budgets stay frozen. On exam days enter only minutes available before the exam.",
          )}
        </p>
        {!ids.length && (
          <p>
            {say("请先为计划关联资料或课程。", "Link materials or a course to this plan first.")}
          </p>
        )}
        {ids.map((id) => {
          const g = draft.courses.find((c) => c.courseId === id);
          const update = (patch: Partial<CourseGoal>) =>
            edit({
              courses: draft.courses.map((c) => (c.courseId === id ? { ...c, ...patch } : c)),
            });
          return (
            <div className="flex flex-wrap items-center gap-3" key={id}>
              <label className="break-words font-medium">
                <input
                  type="checkbox"
                  data-testid={"budget-course-" + id}
                  checked={!!g}
                  onChange={() => toggleCourse(id)}
                />{" "}
                {name(id)}
              </label>
              {g && (
                <>
                  <label>
                    {say("目标", "Goal")}
                    <Select
                      value={g.goal}
                      data-testid={"budget-goal-" + id}
                      onChange={(e) => update({ goal: e.target.value as CourseGoal["goal"] })}
                    >
                      <option value="pass">{say("及格", "Pass")}</option>
                      <option value="highScore">{say("高分", "High score")}</option>
                      <option value="coverage">{say("全面覆盖", "Coverage")}</option>
                    </Select>
                  </label>
                  <label>
                    {say("考试日期", "Exam date")}
                    <Input
                      type="date"
                      min={today}
                      value={g.examDay}
                      data-testid={"budget-exam-" + id}
                      onChange={(e) => update({ examDay: e.target.value })}
                    />
                  </label>
                  <label>
                    {say("开考时间（可选）", "Exam time (optional)")}
                    <Input
                      type="time"
                      min="00:01"
                      value={g.examMinute === 1440 ? "" : clock(g.examMinute)}
                      data-testid={"budget-hour-" + id}
                      onChange={(e) => update({ examMinute: readTime(e.target.value) })}
                    />
                  </label>
                  <FocusPoints
                    goal={g}
                    materials={materials}
                    update={(focusKpIds) => update({ focusKpIds })}
                  />
                </>
              )}
            </div>
          );
        })}

        <p className="text-muted-foreground">
          {say(
            "分钟留空由系统分配。锁定值包含已做与手动安排。可拖动活动到学习日，或在活动上改日期。更改学习日期或跳过当天，只会把原日期排除在本次计算之外。原日期已发布的预算和任务仍会保留。",
            "Leave minutes blank for automatic allocation. Locks include completed and manual work. Drag activities to a study day or change their date below. Changing or skipping a study date excludes the original day from this calculation only. Its published budget and tasks stay in place.",
          )}
        </p>
        {draft.days.map((d, i) => (
          <div
            key={i}
            className="space-y-2 rounded-lg border p-3"
            onDragOver={(e) => {
              if (dragged.current) e.preventDefault();
            }}
            onDrop={(e) => {
              e.preventDefault();
              const item = dragged.current;
              dragged.current = null;
              if (item && movable(item) && d.day && !busy && !stale && !sending.current)
                move(item, { day: d.day });
            }}
          >
            <div className="flex flex-wrap items-end gap-2">
              <label>
                {say("学习日期", "Study date")}
                <Input
                  type="date"
                  min={today}
                  data-testid={"budget-day-" + i}
                  value={d.day}
                  onChange={(e) => changeDay(i, { day: e.target.value })}
                />
              </label>
              <label>
                {say("总分钟", "Total minutes")}
                <Input
                  className="w-28"
                  type="number"
                  min={0}
                  max={1440}
                  data-testid={"budget-total-" + i}
                  value={Number.isFinite(d.totalMinutes) ? d.totalMinutes : ""}
                  onChange={(e) => changeDay(i, { totalMinutes: e.target.valueAsNumber })}
                />
              </label>
              <Button
                size="sm"
                type="button"
                variant="ghost"
                onClick={() => edit({ days: draft.days.filter((day) => d !== day) })}
              >
                {say("本次不调整当天", "Skip this day for now")}
              </Button>
            </div>
            <div className="flex flex-wrap gap-4">
              {draft.courses.map(({ courseId: id }) => {
                const a = d.allocations.find((a) => a.courseId === id) ?? initialAllocation(id);
                const locked = a.lockedMinutes !== null;
                const minutes = a.lockedMinutes ?? a.requestedMinutes;
                function allocate(n: number | null, lock = locked) {
                  const item = {
                    courseId: id,
                    lockedMinutes: lock ? (n ?? NaN) : null,
                    requestedMinutes: lock ? null : n,
                  };
                  changeDay(i, {
                    allocations: d.allocations.includes(a)
                      ? d.allocations.map((v) => (v === a ? item : v))
                      : [...d.allocations, item],
                  });
                }
                return (
                  <div key={id} className="flex items-end gap-2">
                    <label>
                      {name(id)} · {say("分钟", "min")}
                      <Input
                        className="w-28"
                        type="number"
                        min={0}
                        max={1440}
                        data-testid={`budget-minute-${i}-${id}`}
                        placeholder={locked ? say("必填", "Required") : say("自动", "Auto")}
                        value={Number.isFinite(minutes) ? minutes! : ""}
                        onChange={(e) =>
                          allocate(e.target.value === "" ? null : e.target.valueAsNumber)
                        }
                      />
                    </label>
                    <label>
                      <input
                        type="checkbox"
                        checked={locked}
                        data-testid={`budget-lock-${i}-${id}`}
                        onChange={(e) =>
                          allocate(Number.isFinite(minutes) ? minutes : null, e.target.checked)
                        }
                      />{" "}
                      {say("锁定", "Lock")}
                    </label>
                  </div>
                );
              })}
            </div>
          </div>
        ))}
        <Button
          type="button"
          variant="outline"
          size="sm"
          data-testid="budget-add-day"
          onClick={() => {
            const date = new Date();
            while (draft.days.some((d) => d.day === formatLocalDateYmd(date)))
              date.setDate(date.getDate() + 1);
            edit({
              days: [
                ...draft.days,
                {
                  day: formatLocalDateYmd(date),
                  totalMinutes: NaN,
                  allocations: draft.courses.map((g) => initialAllocation(g.courseId)),
                },
              ],
            });
          }}
        >
          {say("添加学习日", "Add study day")}
        </Button>

        {!!tasks.length && (
          <h4 className="text-sm font-medium">{say("调整活动", "Adjust activities")}</h4>
        )}
        {tasks.map((task, i) => {
          const key = task.occurrenceKey;
          const moved = draft.moves.find((m) => m.occurrenceKey === key);
          const current = moved ?? task;
          const legacyId =
            task.legacy && !task.completed && task.planIds.includes(plan.id) ? task.taskId : null;
          const canMove = movable(task);
          const otherMoves = draft.moves.filter((m) => m.occurrenceKey !== key);
          return (
            <div
              key={key}
              data-testid={"budget-task-" + i}
              className="space-y-1 rounded-lg border p-2"
              draggable={canMove && !busy && !stale}
              onDragStart={(e) => {
                if (canMove) {
                  dragged.current = task;
                  e.dataTransfer.setData("text/plain", key);
                }
              }}
              onDragEnd={() => {
                dragged.current = null;
              }}
            >
              <p className="break-words">
                {labels.activity(task)} · {task.day} {clock(task.startMinute)} · {task.minutes}{" "}
                {say("分钟", "min")} · {labels.sources(task.planIds)}
                {task.manual && say(" · 手动", " · Manual")}
                {task.completed && say(" · 已做", " · Done")} {task.completedDay}
                {task.completedDayEstimated && say("（完成日估算）", " (estimated date)")}
              </p>
              {legacyId && (
                <label>
                  <input
                    type="checkbox"
                    checked={confirmed.includes(legacyId)}
                    disabled={
                      !active(task.courseId) || !draft.days.some((day) => day.day === task.day)
                    }
                    data-testid={"budget-legacy-" + legacyId}
                    onChange={(e) =>
                      edit({
                        confirmedLegacyTaskIds: toggle(confirmed, legacyId),
                        moves: e.target.checked ? draft.moves : otherMoves,
                      })
                    }
                  />{" "}
                  {say(
                    "按预估时长纳入此旧任务",
                    "Include this existing task at its estimated duration",
                  )}
                </label>
              )}
              {!task.completed && (
                <fieldset className="flex min-w-0 flex-wrap items-end gap-2" disabled={!canMove}>
                  <label>
                    {say("移到", "Move to")}
                    <Select
                      data-testid={"budget-move-" + i}
                      value={current.day}
                      onChange={(e) => move(task, { day: e.target.value })}
                    >
                      {!draft.days.some((d) => d.day === current.day) && (
                        <option value={current.day} disabled>
                          {current.day}
                        </option>
                      )}
                      {draft.days.map((d, j) => (
                        <option key={j} value={d.day}>
                          {d.day}
                        </option>
                      ))}
                    </Select>
                  </label>
                  <label>
                    {say("开始时间", "Start")}
                    <Input
                      type="time"
                      data-testid={"budget-time-" + i}
                      value={clock(current.startMinute)}
                      onChange={(e) => move(task, { startMinute: readTime(e.target.value) })}
                    />
                  </label>
                  <label>
                    {say("时长（分钟）", "Duration (min)")}
                    <Input
                      className="w-28"
                      type="number"
                      data-testid={"budget-duration-" + i}
                      min={1}
                      max={1440}
                      value={Number.isFinite(current.minutes) ? current.minutes : ""}
                      onChange={(e) => move(task, { minutes: e.target.valueAsNumber })}
                    />
                  </label>
                  {moved && (
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      onClick={() => edit({ moves: otherMoves })}
                    >
                      {say("取消调整", "Undo change")}
                    </Button>
                  )}
                </fieldset>
              )}
            </div>
          );
        })}
        {invalid && (
          <p className="text-muted-foreground">
            {say(
              "请设置课程、考试和学习日，检查日期、分钟及活动时间。日期不能重复或早于今天，活动不能跨日。",
              "Set courses, exams and study days. Check dates, minutes and times. Avoid duplicate or past dates and overnight activities.",
            )}
          </p>
        )}
        <Button
          type="button"
          size="sm"
          data-testid="budget-preview"
          disabled={invalid || working}
          onClick={() => void calculate()}
        >
          {working ? t("common.loading") : say("预览分配", "Preview allocation")}
        </Button>
      </fieldset>
      {!!error && <p role="alert">{error}</p>}
      {published === snapshot.version && !busy && (
        <p role="status" data-testid="budget-published">
          {say("日程已发布。", "Schedule published.")}
        </p>
      )}
      {result && (
        <div data-testid="budget-result" className="space-y-2">
          <Breakdown state={result} labels={labels} preview />
          {!result.conflicts.length && (
            <Button
              type="button"
              size="sm"
              data-testid="budget-publish"
              disabled={publishing}
              onClick={() => void applyPreview(result)}
            >
              {publishing ? t("common.loading") : say("确认发布这份日程", "Publish this schedule")}
            </Button>
          )}
        </div>
      )}
      <details>
        <summary className="cursor-pointer">
          {say("当前已保存的分配", "Current saved allocation")}
        </summary>
        <Breakdown state={snapshot} labels={labels} />
      </details>
    </div>
  );
}
function Breakdown({
  state,
  labels,
  preview = false,
}: {
  state: PlanState;
  labels: ReturnType<typeof usePlanLabels>;
  preview?: boolean;
}) {
  const say = useCopy();
  const { name, activity, sources, topic, conflict } = labels;
  const reasons = {
    capacity: say("时间不足", "Not enough time"),
    prerequisite: say("先修未完成", "Prerequisites missing"),
    deadline: say("超出截止日", "After deadline"),
    outsideScope: say("超出范围", "Outside scope"),
    locked: say("锁定冲突", "Lock conflict"),
    completed: say("已做超额", "Completed work exceeds budget"),
    manual: say("手动安排超额", "Manual work exceeds budget"),
    overlap: say("时段重叠", "Time overlap"),
    staleCursor: say("进度已变化", "Progress changed"),
  };
  const goals = {
    pass: say("及格", "Pass"),
    highScore: say("高分", "High score"),
    coverage: say("全面覆盖", "Coverage"),
  };
  const min = say("分钟", "min");
  return (
    <div className="space-y-2 break-words rounded-lg bg-muted/40 p-3">
      <p>
        {state.draft.courses
          .map((g) => [name(g.courseId), goals[g.goal], g.examDay, clock(g.examMinute)].join(" "))
          .join(" · ")}
      </p>
      {!!state.conflicts.length && (
        <div
          role="alert"
          data-testid={preview ? "budget-conflicts" : undefined}
          className="text-destructive"
        >
          {state.conflicts.map((c, i) => (
            <p key={i}>
              {c.day} {c.courseId && name(c.courseId)} · {reasons[c.reason]} ·{" "}
              {say("缺少", "Short by")} {c.shortfallMinutes} {min}{" "}
              {c.occurrenceKeys.map((key) => conflict(key, state.tasks)).join(", ")}
            </p>
          ))}
        </div>
      )}
      {state.dayAllocations?.map((d, i) => (
        <div key={d.day}>
          <p className="font-medium">
            {d.day} · {d.totalMinutes} {min} · {say("未分配", "Unallocated")} {d.unallocatedMinutes}{" "}
            {min}
          </p>
          {d.allocations.map((a) => (
            <p key={a.courseId}>
              {name(a.courseId)} {a.frozen && say("（冻结）", "(Frozen)")} {a.minutes} {min} ·{" "}
              {say("已排", "Scheduled")} {a.scheduledMinutes}{" "}
              {say("（含已做及手动", "(including completed and manual")} {a.committedMinutes}
              {say("）", ")")}
              {" · "}
              {say("空余", "Unused")}{" "}
              <span data-testid={preview ? `budget-remaining-${i}-${a.courseId}` : undefined}>
                {Math.max(0, a.minutes - a.scheduledMinutes)}
              </span>{" "}
              {min}
            </p>
          ))}
        </div>
      ))}
      {!!state.omitted.length && (
        <div data-testid={preview ? "budget-omitted" : undefined}>
          <p className="font-medium">
            {say("暂缓", "Deferred")} · {state.omitted.reduce((sum, o) => sum + o.minutes, 0)} {min}
          </p>
          {state.omitted.map((o, i) => (
            <p key={i}>
              {name(o.courseId)} {topic(o.courseId, o.kpId)} · {reasons[o.reason]} · {o.minutes}{" "}
              {min}
            </p>
          ))}
        </div>
      )}
      {state.tasks.map((task) => (
        <p key={task.occurrenceKey}>
          {task.day} {clock(task.startMinute)} · {activity(task)} · {task.minutes} {min} ·{" "}
          {sources(task.planIds)}
        </p>
      ))}
    </div>
  );
}
