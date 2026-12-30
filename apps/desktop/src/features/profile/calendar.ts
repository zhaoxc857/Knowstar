// UTC here enumerates civil date labels, never the elapsed time in a local day.
export function calendarDays(year: number): string[] {
  const date = new Date(Date.UTC(year, 0, 1));
  const days: string[] = Array((date.getUTCDay() + 6) % 7).fill("");
  for (; date.getUTCFullYear() === year; date.setUTCDate(date.getUTCDate() + 1)) {
    days.push(date.toISOString().slice(0, 10));
  }
  while (days.length % 7) days.push("");
  return days;
}

export function reportDay(timeZone: string, ms = Date.now()) {
  return new Intl.DateTimeFormat("sv-SE", { timeZone }).format(ms);
}
