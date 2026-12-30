import type { StudyFilter, StudySummary } from "./profileIpc";

// Only whitelisted aggregate numbers and local course labels are painted.
// No screenshots, remote assets, profile identifiers or record contents.
export function studyReportImage(summary: StudySummary, filter: StudyFilter, language: string) {
  const zh = language.toLowerCase().startsWith("zh");
  const t = (cn: string, en: string) => zh ? cn : en;
  const minutes = (ms: number) => ms > 0 && ms < 60000 ? "<1" : String(Math.floor(ms / 60000));
  const rows = summary.courses.filter(c => filter.courseId === null || filter.courseId === (c.courseId ?? ""));
  const label = (title?: string) => title || t("未分类", "Unclassified");
  const scope = filter.courseId === null ? t("全部课程", "All courses")
    : filter.courseId === "" ? label() : rows[0]?.title || t("所选课程", "Selected course");
  const courses = rows.filter(c => c.effectiveMs || c.activityCount).slice(0,5);
  const canvas = document.createElement("canvas");
  canvas.width = 1800;
  canvas.height = 1300;
  const g = canvas.getContext("2d");
  if (!g) throw new Error("Image export unavailable");
  const ink = "#102343", muted = "#455d76", blue = "#315fca";
  const box = (x: number, y: number, w: number, h: number, fill: string, radius = 0) => {
    g.beginPath();
    g.roundRect(x,y,w,h,radius);
    g.fillStyle = fill;
    g.fill();
  };
  const line = (text: string,x: number,y: number,size=18,color=ink,weight=500,width=780) => {
    g.font = weight + " " + size + 'px "Segoe UI", "Microsoft YaHei", sans-serif';
    const letters = Array.from(text.slice(0,256));
    while (letters.length && g.measureText(letters.join("") + "…").width > width) letters.pop();
    g.fillStyle = color;
    g.fillText(letters.join("") + (letters.length < Array.from(text).length ? "…" : ""), x,y);
  };
  g.scale(2,2);
  box(0,0,900,650,"#f5f8fe");
  line("KnowStar   /   " + t("学习回顾", "Study report"),46,50,19,blue,650);
  line(scope,46,98,33,ink,700,790);
  line(filter.from + "  —  " + filter.to + "     ·     " + summary.timezone,46,131,17,muted);
  const metrics = [
    [t("去重分钟","Minutes"),minutes(summary.effectiveMs)],
    [t("学习天数","Study days"),String(summary.learningDays)],
    [t("学习活动","Activities"),String(summary.activityCount)],
    [t("练习与复习","Practice + reviews"),String(summary.attempts + summary.reviews)],
  ];
  metrics.forEach(([name,value],i) => {
    const x = 46 + i * 205;
    box(x,161,192,108,"#ffffff",16);
    line(name,x+17,193,16,muted,500,161);
    line(value,x+17,243,35,ink,700,161);
  });
  line(t("课程投入 · 按时长列出前五项","Course time · top five"),46,321,20,ink,650);
  if (!courses.length) line(t("此期间没有记录到学习活动。","No study activity recorded in this period."),46,375,17,muted);
  courses.forEach((c,i) => {
    const y = 362 + i*44;
    line(label(c.title),46,y,16,ink,500,246);
    box(310,y-13,380,12,"#e1e8f6",6);
    if (c.effectiveMs) box(310,y-13,380*c.effectiveMs/Math.max(1,courses[0].effectiveMs),12,blue,6);
    line(minutes(c.effectiveMs)+t(" 分钟"," min"),712,y,17,muted,600,145);
  });
  const partial = summary.days.some(d => d.coverage === "unrecorded" || d.coverage === "partial");
  line(partial ? t("部分日期采集不完整。仅统计已记录的时段与活动。","Partial coverage. Only recorded time and activities are included.")
    : t("仅统计已记录的时段与活动。","Based on recorded time and activities."),46,606,16,muted);
  return canvas.toDataURL("image/png").split(",")[1];
}
