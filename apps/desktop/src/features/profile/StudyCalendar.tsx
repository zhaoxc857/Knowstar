import { memo, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import type { StudyDay } from "@/lib/profileIpc";
import { calendarDays } from "./calendar";
import { dayInfo } from "./format";
import "./calendar.css";

type Props = {
  year: number; today: string; selected: string; days: StudyDay[];
  activities: boolean; open: (day: string) => void;
};

const deltas: Record<string, number> = { ArrowUp: -1, ArrowDown: 1, ArrowLeft: -7, ArrowRight: 7 };

export const StudyCalendar = memo(function StudyCalendar({ year, today, selected, days, activities, open }: Props) {
  const { t, i18n } = useTranslation();
  const [cursor, setCursor] = useState(selected);
  const calendar = useMemo(() => calendarDays(year), [year]);
  const index = useMemo(() => new Map(days.map(d => [d.day, d])), [days]);
  const [tip, setTip] = useState<{ text: string; rect: DOMRect }>();
  const scroll = useRef<HTMLDivElement>(null);
  const locale = i18n.language;
  const month = new Intl.DateTimeFormat(locale, { month: "short", timeZone: "UTC" });
  const weekday = new Intl.DateTimeFormat(locale, { weekday: "short", timeZone: "UTC" });

  useEffect(() => {
    const track = scroll.current;
    const cell = track?.querySelector<HTMLElement>('[aria-pressed="true"]');
    if (track && cell) {
      track.scrollLeft = cell.getBoundingClientRect().left - track.getBoundingClientRect().left
        + track.scrollLeft - track.clientWidth / 2;
    }
    setCursor(selected);
    setTip(undefined);
  }, [selected, year]);

  const legends = activities ? ["0", "1–2", "3–5", "6–9", "10+"] : ["0", "≤15", "≤60", "≤120", ">120"];
  return <>
    <div ref={scroll} className="max-w-full overflow-x-auto overscroll-x-contain p-1 text-xs text-muted-foreground"
      role="group" aria-label={t("profile.keyHint")} onScroll={() => { if (!scroll.current?.contains(document.activeElement)) setTip(undefined); }}>
      <div className="ks-study-calendar" style={{ gridTemplateColumns: "2rem repeat(" + calendar.length / 7 + ", minmax(0, 1fr))" }}>
        {[1, 3, 5].map(i =>
          <span key={i} style={{ gridRow: i + 2, gridColumn: 1 }}>{weekday.format(new Date(calendar[7 + i]))}</span>)}
        {calendar.map((day, i) => day.endsWith("-01") &&
          <span key={day} style={{ gridColumn: Math.floor(i / 7) + 2, gridRow: 1 }}>
            {month.format(new Date(day))}
          </span>)}
        {calendar.map((day, i) => {
          if (!day) return null;
          const info = index.get(day);
          const future = day > today || info?.coverage === "future";
          const coverage = future ? "future" : info?.coverage ?? "unrecorded";
          const label = day + " · " + (future ? t("profile.future") : dayInfo(t, info));
          const show = (cell: HTMLElement) => setTip({ text: label, rect: cell.getBoundingClientRect() });
          return <button type="button" key={i} aria-label={label} aria-pressed={day === selected}
            style={{ gridColumn: Math.floor(i / 7) + 2, gridRow: i % 7 + 2 }}
            className="ks-study-square" data-level={activities ? info?.activityLevel : info?.timeLevel}
            data-coverage={coverage} data-manual={info?.hasManual || undefined} data-day={day}
            tabIndex={day === cursor ? 0 : -1} disabled={future}
            onMouseEnter={e => show(e.currentTarget)} onMouseLeave={() => setTip(undefined)}
            onFocus={e => { setCursor(day); show(e.currentTarget); }}
            onBlur={() => setTip(undefined)}
            onClick={() => { setTip(undefined); open(day); }}
            onKeyDown={event => {
              if (event.key === "Escape") setTip(undefined);
              if (!Object.hasOwn(deltas, event.key)) return;
              event.preventDefault();
              const target = calendar[i + deltas[event.key]];
              if (target && target <= today) {
                scroll.current?.querySelector<HTMLElement>('[data-day="' + target + '"]')?.focus();
              }
            }} />;
        })}
      </div>
    </div>
    {tip && createPortal(<div role="tooltip"
      className="pointer-events-none fixed z-40 w-max max-w-[min(90vw,24rem)] rounded-lg bg-foreground px-3 py-2 text-xs text-background shadow-lg"
      style={{
        left: Math.max(8, Math.min(innerWidth - 400, tip.rect.left - 110)),
        top: tip.rect.top < 72 ? tip.rect.bottom + 8 : tip.rect.top - 8,
        transform: tip.rect.top < 72 ? "" : "translateY(-100%)",
      }}>{tip.text}</div>, document.body)}
    <div className="flex flex-wrap justify-between gap-x-6 gap-y-2 text-xs text-muted-foreground">
      <div className="flex flex-wrap gap-3">
        {(["manualMarker", "partial", "unrecorded"] as const).map(token => <span key={token} className="flex items-center gap-1.5">
          <i className="ks-study-square size-3" data-coverage={token} data-manual={token === "manualMarker" || undefined} />
          {t("profile." + token)}
        </span>)}
      </div>
      <div className="flex flex-wrap gap-2">
        {t(activities ? "profile.activityLegend" : "profile.heatLegend")}
        {legends.map((label, i) => <span className="flex items-center gap-1" key={label}>
          <i className="ks-study-square size-3" data-level={i} />{label}
        </span>)}
      </div>
    </div>
  </>;
});
