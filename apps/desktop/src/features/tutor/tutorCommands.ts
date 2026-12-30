import { Brain, CalendarCheck, ClipboardCheck, Lightbulb, ListChecks, Sparkles, Stethoscope } from "lucide-react";
import type { LearningAgentId } from "@/lib/agentIpc";

export const COACH_LAUNCHERS: ReadonlyArray<{
  id: LearningAgentId;
  command: string;
  titleKey: `playground.coaches.${"socraticTitle" | "feynmanTitle" | "diagnosticianTitle"}`;
  hintKey: `playground.coaches.${"socraticHint" | "feynmanHint" | "diagnosticianHint"}`;
  icon: typeof Sparkles;
}> = [
  {
    id: "socratic-coach",
    command: "socratic",
    titleKey: "playground.coaches.socraticTitle",
    hintKey: "playground.coaches.socraticHint",
    icon: Sparkles,
  },
  {
    id: "feynman-examiner",
    command: "teach",
    titleKey: "playground.coaches.feynmanTitle",
    hintKey: "playground.coaches.feynmanHint",
    icon: Brain,
  },
  {
    id: "misconception-diagnostician",
    command: "diagnose",
    titleKey: "playground.coaches.diagnosticianTitle",
    hintKey: "playground.coaches.diagnosticianHint",
    icon: Stethoscope,
  },
] as const;

// Keep the token in the draft so histories, queues and retries are self-contained.
export const STUDY_SKILLS = [
  { id: "quiz", icon: ListChecks },
  { id: "hint", icon: Lightbulb },
  { id: "check", icon: ClipboardCheck },
  { id: "plan", icon: CalendarCheck },
] as const;

export function studyPrefix(value: string) {
  const match = /^\s*\/(\w+)(?:\s|$)/.exec(value);
  if (!match) return null;
  const skill = STUDY_SKILLS.find(s => s.id === match[1].toLowerCase());
  return skill ? { skill, length: match[0].length } : null;
}
