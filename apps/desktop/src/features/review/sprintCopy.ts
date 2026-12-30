import { useTranslation } from "react-i18next";
import type { SprintTask } from "./sprintPlanner";

const zh = {
  title: "限时复习",
  empty: "当前没有待复习任务，前往课程查看闪卡",
  minutes: "分钟",
  custom: "自定",
  timeLabel: "可用时间（分钟）",
  invalid: "请输入 1 至 180 之间的整数分钟数。",
  short: "这段时间放不下一项完整任务，请增加几分钟。",
  start: "开始复习",
  preview: "查看顺序和理由",
  deferredList: "本轮未安排的任务",
  deferredReason: "剩余时间不足以做完整题。增加可用时间可重新安排，原有排期不变。",
  longer: "单项用时超过本轮总时长",
  noRoom: "本轮剩余时间不足",
  more: "显示更多",
  estimate: "预计",
  history: "按你的用时估算",
  fallback: "按默认用时估算",
  card: "闪卡",
  mistake: "错题",
  practice: "变式",
  deferred: (n: number, capped: boolean) => `另有 ${capped ? "至少 " : ""}${n} 项留待下次`,
  complete: "本轮已结束",
  completed: (done: number, total: number) => `完成 ${done} / ${total} 项`,
  skipped: (n: number) => `跳过 ${n} 项`,
  saved: "已保存提交记录，跳过或未做的闪卡排期不变。",
  remaining: "剩余",
  overtime: "已到时，可继续",
  stop: "结束本轮",
  back: "返回复习",
  skip: "跳过",
  next: "继续",
  compare: "对照答案与笔记",
  reflect: "检查思路",
  scratch: "先试着重做，写下关键步骤（仅本题可见）",
  reflection: "这道题还没有参考答案。回想上次出错的步骤，检查这次是否避开了同样的问题。",
  mark: "标为已复盘",
  unavailable: "这道变式题已不适合本轮，请跳过。",
  retry: "重试",
  loadError: "暂时无法读取复习任务。",
  visualRetry: "重新查看跳过的卡片",
  ankiNote: "Anki 仅导出文字卡，图卡保留在本地。",
  rules: "只安排能在预计时间内做完的整项任务。评分后才更新闪卡排期。",
  duration: (s: number) => [s >= 60 && `${Math.floor(s / 60)} 分`, s % 60 && `${s % 60} 秒`].filter(Boolean).join(" "),
  reason(task: SprintTask, errorType: string) {
    const related = task.related ? `同一知识点有 ${task.related} 道待复盘错题` : "";
    if (task.kind === "card") {
      if (task.card.state === "new") return related || "新卡片，首次回忆";
      return [
        task.card.lapses && `曾遗忘 ${task.card.lapses} 次`,
        task.days && `逾期 ${task.days} 天`,
        related,
      ].filter(Boolean).join(" · ") || `已复习 ${task.card.reps} 次，到期再回忆`;
    }
    if (task.kind === "practice") {
      return [errorType, "原题已复盘，做对变式即可验证掌握情况"].filter(Boolean).join(" · ");
    }
    return [
      errorType,
      task.related > 1 ? related : task.days ? `${task.days} 天前收录，仍待复盘` : "尚未复盘",
    ].filter(Boolean).join(" · ");
  },
};

const en: typeof zh = {
  title: "Review sprint",
  empty: "No tasks due. View this course’s flashcards",
  minutes: "min",
  custom: "Custom",
  timeLabel: "Available time in minutes",
  invalid: "Choose a whole number of minutes from 1 to 180.",
  short: "No whole task fits. Try adding a few minutes.",
  start: "Start sprint",
  preview: "See order and reasons",
  deferredList: "Tasks left for later",
  deferredReason: "These tasks need more time than was left. Increase the duration to recalculate without changing any schedules.",
  longer: "Longer than the entire sprint",
  noRoom: "Not enough time left in this sprint",
  more: "Show more",
  estimate: "Est.",
  history: "Based on your pace",
  fallback: "Default estimate",
  card: "Cards",
  mistake: "Mistakes",
  practice: "Variants",
  deferred: (n, capped) => `${capped ? "At least " : ""}${n} left for later`,
  complete: "Sprint ended",
  completed: (done, total) => `${done} of ${total} completed`,
  skipped: (n) => `${n} skipped`,
  saved: "Submitted work is saved. Skipped and unfinished cards keep their schedules.",
  remaining: "Left",
  overtime: "Time’s up. Keep going if you like.",
  stop: "End sprint",
  back: "Back to review",
  skip: "Skip",
  next: "Continue",
  compare: "Check answer and notes",
  reflect: "Check your reasoning",
  scratch: "Try again here. These notes disappear after this question.",
  reflection: "There’s no reference answer yet. Recall the step you missed last time and check your reasoning.",
  mark: "Mark as reviewed",
  unavailable: "This variant is no longer eligible. Skip to the next task.",
  retry: "Retry",
  loadError: "Couldn’t load review tasks.",
  visualRetry: "Retry skipped cards",
  ankiNote: "Anki exports text cards only. Image cards stay on this device.",
  rules: "Only whole tasks that fit the estimate are included. A card’s schedule changes when you rate it.",
  duration: (s) => [s >= 60 && `${Math.floor(s / 60)}m`, s % 60 && `${s % 60}s`].filter(Boolean).join(" "),
  reason(task, errorType) {
    const related = task.related ? `${task.related} open mistake${task.related > 1 ? "s" : ""} on this topic` : "";
    if (task.kind === "card") {
      if (task.card.state === "new") return related || "First recall of a new card";
      return [
        task.card.lapses && `${task.card.lapses} previous lapse${task.card.lapses > 1 ? "s" : ""}`,
        task.days && `${task.days} day${task.days > 1 ? "s" : ""} overdue`,
        related,
      ].filter(Boolean).join(" · ") || `Due again after ${task.card.reps} review${task.card.reps === 1 ? "" : "s"}`;
    }
    if (task.kind === "practice") {
      return [errorType, "You reviewed this mistake. Solve a variant to verify it."].filter(Boolean).join(" · ");
    }
    return [
      errorType,
      task.related > 1 ? related : task.days ? `Still open after ${task.days} day${task.days > 1 ? "s" : ""}` : "Awaiting review",
    ].filter(Boolean).join(" · ");
  },
};

export function useSprintCopy() {
  const { i18n } = useTranslation();
  return i18n.language.startsWith("zh") ? zh : en;
}
