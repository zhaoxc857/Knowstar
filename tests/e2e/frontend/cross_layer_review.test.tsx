import fs from "node:fs";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router";
import { expect, it, vi } from "vitest";

import { DocRenderer } from "@/components/DocRenderer";
import { HomePage } from "@/features/home/HomePage";
import { GradeSelection } from "@/features/practice/GradeSelection";
import { StageEvidence } from "@/features/practice/PracticeInsightCard";
import { RetestControls } from "@/features/practice/RetestControls";
import { PrepareSelection } from "@/components/review/PrepareSelection";
import { ReviewCoverage } from "@/components/review/ReviewSourceBlock";
import { reviewMetadata } from "@/components/review/reviewMeta";
import { api, type ArtifactDetail } from "@/lib/ipc";
import { decodeReviewQuote, decodeSourceList } from "@/lib/reviewIpc";
import { mockInvoke, resetMockState } from "./setup";

const bridge = JSON.parse(fs.readFileSync(process.env.KS_E2E_BRIDGE_JSON!, "utf8"));

if (["T4-M3-22", "T4-M3-23"].includes(bridge.scenario)) {
  it(`${bridge.scenario} preserves course scope and local dates through the review API`, verifySemester);
} else if (["T4-M3-19", "T4-M3-20", "T4-M3-21"].includes(bridge.scenario)) {
  it(`${bridge.scenario} validates the calendar commands and their persisted results`, verifyCalendar);
} else if (bridge.scenario === "T4-M3-13") {
  it("T4-M3-13 shows only the 13 selected files until the two retries are explicitly added", () => {
    resetMockState();
    const details: ArtifactDetail[] = bridge.artifacts;
    const contexts = details.map((detail, i) => {
      const audit = bridge.extra.rounds[i];
      const quote = decodeReviewQuote(audit.quote);
      const meta = reviewMetadata(detail.summary.id, detail);
      if (!meta) throw new Error("Missing batch review metadata");
      expect(meta.digest).toBe(quote.digest);
      expect(meta.parts).toEqual(audit.draft.parts);
      expect(quote.lines.find((line) => line.kind === "analysis")?.reusedUnits).toBe(i === 0 ? 0 : 102);
      return { artifactId: detail.summary.id, meta, navigatePage: vi.fn() };
    });
    const [first, updated] = contexts;
    const view = render(<ReviewCoverage review={first} />);
    const check = (total: number) => {
      expect(screen.getAllByTestId(/^review-coverage-/)).toHaveLength(total);
      const section = screen.getByTestId("review-coverage");
      expect(section).toHaveTextContent(total === 13 ? "102/102" : "104/104");
      expect(section).toHaveTextContent("beta · 1, 3–14");
      for (const name of ["unit14", "unit15"]) {
        expect(section.textContent?.includes(name)).toBe(total === 15);
      }
    };
    check(13);
    view.rerender(<ReviewCoverage review={updated} />);
    check(15);
    view.rerender(<ReviewCoverage review={first} />);
    check(13);
    expect(mockInvoke).not.toHaveBeenCalled();
  });
} else if (bridge.scenario === "T4-M3-14") {
  it("T4-M3-14 confirms only checked targets, retries the failed outline, and quotes all figures", verifyPrepare);
} else if (bridge.scenario === "T4-M3-15") {
  it("T4-M3-15 confirms answers 3 and 7, then re-quotes and retries only 7", verifyGrading);
} else if (bridge.scenario === "T4-M3-17") {
  it("T4-M3-17 labels assisted, independent, regraded and retained evidence", verifyStages);
} else if (bridge.scenario === "T4-M3-18") {
  it("T4-M3-18 quotes only the deficit and hides the batch until explicitly started", verifyRetests);
} else if (bridge.scenario === "T4-M3-16") {
  it("T4-M3-16 keeps supplemental evidence separate from the reopened general version", () => {
    resetMockState();
    const details: ArtifactDetail[] = bridge.artifacts;
    for (const index of [0, 1, 2, 0]) {
      const detail = details[index];
      const artifactId = detail.summary.id;
      const meta = reviewMetadata(artifactId, detail);
      if (!meta) throw new Error("Missing publication");
      expect(meta.kind).toBe(index ? "personal" : "general");
      if (index) expect(meta.baseArtifactId).toBe(details[0].summary.id);
      const quote = decodeReviewQuote(bridge.extra.history.rounds[index].quote);
      expect(meta.digest).toBe(quote.digest);
      if (!index) {
        expect(detail.contentMd).not.toContain("记录归纳");
        continue;
      }
      const review = { artifactId, meta, navigatePage: vi.fn() };
      const view = render(
        <QueryClientProvider client={new QueryClient()}>
          <MemoryRouter>
            <DocRenderer content={detail.contentMd} citations={detail.citations}
              autoResolveCitations={false} review={review} />
          </MemoryRouter>
        </QueryClientProvider>,
      );
      for (const text of ["记录依据", "记录归纳", "AI 补充", "补充建议"])
        expect(view.container.textContent?.split(text)).toHaveLength(index + 1);
      view.unmount();
    }
    expect(mockInvoke).not.toHaveBeenCalled();
  });
} else {
  it("T4-M3-12 renders the reopened guide and resolves the physical page to the reader and original", verifyReopen);
}

// Replay Rust's observations at the native boundary. Every DTO still travels
// through the production invoke wrapper and its response decoder.
function ReviewDestination() {
  const { pathname, search } = useLocation();
  return <span data-testid="review-destination">{pathname + search}</span>;
}

async function verifyHome(day: string, home: Awaited<ReturnType<typeof api.homeTodayTasks>>,
                          summary: Awaited<ReturnType<typeof api.homeDashboardSummary>>) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
  client.setQueryData(["plans"], bridge.plans);
  client.setQueryData(["courses", { includeImplicit: false }], bridge.courses);
  client.setQueryData(["settings"], null);
  client.setQueryData(["providers"], []);
  client.setQueryData(["usageSummary"], null);
  const extra: string[] = [];
  await mockInvoke.withImplementation(async (cmd, args) => {
    if (cmd === "home_dashboard_summary") return summary;
    if (cmd === "home_today_tasks") {
      expect(args).toEqual({ date: day });
      return home;
    }
    extra.push(cmd);
    throw new Error(cmd);
  }, async () => {
    const view = render(
      <QueryClientProvider client={client}>
        <MemoryRouter>
          <Routes>
            <Route path="/" element={<HomePage />} />
            <Route path="*" element={<ReviewDestination />} />
          </Routes>
        </MemoryRouter>
      </QueryClientProvider>,
    );
    const button = await screen.findByTestId("bento-due-reviews-btn");
    expect(button).toHaveTextContent(String(summary.dueReviewCardsCount));
    await waitFor(() => expect(screen.getAllByTestId(/^today-task-/)).toHaveLength(home.length));
    for (const task of home) {
      const check = within(screen.getByTestId(`today-task-${task.id}`)).getByRole("checkbox");
      expect((check as HTMLInputElement).checked).toBe(task.completed);
    }
    fireEvent.click(button);
    expect(await screen.findByTestId("review-destination")).toHaveTextContent(
      `/courses/${summary.firstDueCourseId}?tab=review`,
    );
    view.unmount();
  });
  client.clear();
  expect(extra).toEqual([]);
}

async function verifySemester() {
  resetMockState();
  for (const step of bridge.extra.timeline) {
    const calls = step.events.map(({ req, card }: Record<string, unknown>) =>
      ["review_attempt_event", { req }, card]);
    calls.push(["review_stages", { req: step.stageReq }, step.stages]);
    if (step.modeRequest) {
      calls.push(["review_plan_state", { req: step.scope }, step.initial]);
      calls.push(["review_course_mode", { req: step.modeRequest }, step.modeResult]);
    }
    if (step.completed) {
      calls.push(["plan_daily_task_update_status", { taskId: "manual", completed: true }, step.completed]);
    }
    calls.push(
      ["review_plan_state", { req: step.scope }, step.state],
      ["home_today_tasks", { date: step.day }, step.home],
      ["home_dashboard_summary", { recentLimit: null }, step.summary],
      ["review_due_cards", {
        courseId: "digital", materialId: null, planId: null, limit: null, includeUpcoming: null,
      }, step.manualCards],
    );
    await mockInvoke.withImplementation(async (cmd, args) => {
      const [command, params, response] = calls.shift();
      expect([cmd, args]).toEqual([command, params]);
      if (command === "review_course_mode" && step.modeError) throw step.modeError;
      return response;
    }, async () => {
      for (const event of step.events) {
        const result = await api.reviewAttemptEvent(event.req);
        expect(result.questionId).toBe(event.req.questionId);
      }
      const stages = await api.reviewStages(step.stageReq);
      if (step.events.length) {
        expect(Object.fromEntries(stages.map((s) => [s.kpId, s.stage]))).toEqual({
          kmap: "independent", timing: "assisted",
        });
      }
      if (step.modeRequest) {
        const previous = await api.reviewPlanState(step.scope);
        if (step.modeError) {
          expect(previous.version).not.toBe(step.modeRequest.version);
          await expect(api.reviewCourseMode(step.modeRequest)).rejects.toMatchObject({
            code: "review_request_conflict",
          });
        } else {
          const result = await api.reviewCourseMode({ ...step.modeRequest, version: previous.version });
          if (step.modeResult.conflicts.length) {
            expect(result.conflicts.map((c) => c.reason)).toEqual(["staleCursor"]);
            expect(step.state).toEqual(step.initial);
          } else {
            expect(result.conflicts).toEqual([]);
            expect(result.modes).toMatchObject([{ mode: step.modeRequest.mode, courseId: "digital" }]);
            expect(result.version).toBe(step.state.version);
          }
        }
      }
      if (step.completed) {
        const done = await api.planDailyTaskUpdateStatus("manual", true);
        expect(done.completedDay).toBe(step.day);
        expect(done.scheduledDate).not.toBe(step.day);
      }
      const current = await api.reviewPlanState(step.scope);
      expect(current.version).toBe(step.state.version);
      const home = await api.homeTodayTasks(step.day);
      const summary = await api.homeDashboardSummary();
      const cards = await api.reviewDueCards({ courseId: "digital" });
      expect(cards.map((card) => card.id)).toEqual(["card-d"]);
      if (current.modes[0].mode === "free") {
        expect(home.filter((t) => t.courseId === "digital" && !t.completed)).toEqual([]);
        expect(summary).toMatchObject({ dueReviewCardsCount: 1, firstDueCourseId: "english" });
      } else {
        expect(summary).toMatchObject({ dueReviewCardsCount: 2, firstDueCourseId: "digital" });
      }
    });
    expect(calls).toHaveLength(0);
    if (bridge.scenario === "T4-M3-22" && step.modeRequest) {
      await verifyHome(step.day, step.home, step.summary);
    }
  }
}

async function verifyCalendar() {
  resetMockState();
  const data = bridge.extra.calendar;
  const calls = [
    ["review_plan_state", { req: data.scope }, data.initial],
    ["review_plan_preview", { req: data.draft }, data.preview],
  ];
  if (data.focused) calls.push(["review_plan_preview", { req: data.focusDraft }, data.focused]);
  if (data.changed) calls.push(["review_plan_preview", { req: data.alternative }, data.changed]);
  calls.push(["review_plan_apply", { req: data.request }, data.conflictResult ?? data.published]);
  if (data.start) {
    calls.push(["home_today_tasks", { date: data.draft.days[0].day }, data.start.home]);
    for (const step of data.checks) {
      calls.push(["plan_daily_task_update_status", { taskId: step.task, completed: step.done }, step.changed]);
      for (const planId of ["daily", "sprint"]) {
        calls.push(["plan_daily_tasks_list", { planId }, step.snapshot[planId]]);
      }
    }
  }
  calls.push(["review_plan_state", { req: data.scope }, data.state]);
  await mockInvoke.withImplementation(async (cmd, args) => {
    const [command, params, response] = calls.shift()!;
    expect([cmd, args]).toEqual([command, params]);
    return response;
  }, async () => {
    const initial = await api.reviewPlanState(data.scope);
    expect(initial.version).toBe(data.draft.version);
    const preview = await api.reviewPlanPreview(data.draft);
    if (data.focused) {
      const focused = await api.reviewPlanPreview(data.focusDraft);
      expect(focused.tasks.filter((row) => row.stage === "practice").map((row) => row.kpId)).toEqual(["k02"]);
    }
    if (data.conflictResult) {
      expect(preview.conflicts.map((row) => row.shortfallMinutes)).toEqual([15]);
      const result = await api.reviewPlanApply({ draft: data.draft, digest: preview.digest });
      expect(result).toEqual(preview);
    } else {
      const chosen = data.changed ? await api.reviewPlanPreview(data.alternative) : preview;
      expect(chosen.conflicts).toEqual([]);
      const result = await api.reviewPlanApply({
        draft: data.alternative ?? data.draft, digest: chosen.digest,
      });
      expect(result.version).not.toBe(initial.version);
      if (bridge.scenario === "T4-M3-19") {
        expect(chosen.tasks).toHaveLength(30);
        expect(chosen.omitted).toHaveLength(24);
      } else if (bridge.scenario === "T4-M3-20") {
        const home = await api.homeTodayTasks(data.draft.days[0].day);
        expect(home).toHaveLength(1);
        for (const step of data.checks) {
          const updated = await api.planDailyTaskUpdateStatus(step.task, step.done);
          expect(updated.completed).toBe(step.done);
          for (const planId of ["daily", "sprint"]) {
            const rows = await api.planDailyTasksList(planId);
            expect(rows.find((row) => row.occurrenceKey === home[0].occurrenceKey)?.completed).toBe(step.done);
          }
        }
      } else {
        const digital = chosen.dayAllocations?.[0].allocations.find((a) => a.courseId === "digital");
        expect(digital).toMatchObject({ minutes: 150, committedMinutes: 20, scheduledMinutes: 140 });
      }
    }
    const current = await api.reviewPlanState(data.scope);
    expect(current.version).toBe(data.state.version);
  });
  expect(calls).toHaveLength(0);
}

async function verifyStages() {
  resetMockState();
  const { scope, timeline } = bridge.extra.stages;
  const expected = ["借助提示答对（自评）", "首次独立答对（自评）", "首次独立答对（AI 批改）", "间隔复测通过（自评）"];
  for (const [index, { node, rows }] of timeline.entries()) {
    await mockInvoke.withImplementation(async (cmd, args) => {
      expect(cmd).toBe("review_stages");
      expect(args).toEqual({ req: scope });
      return rows;
    }, async () => {
      const view = render(
        <QueryClientProvider client={new QueryClient()}>
          <StageEvidence nodes={[node]} target={node} materialId={scope.materialId} />
        </QueryClientProvider>,
      );
      expect(await screen.findByText(expected[index])).toBeVisible();
      expect(screen.getByRole("button", { name: "查看作答" })).toBeEnabled();
      view.unmount();
    });
  }
  expect(mockInvoke).toHaveBeenCalledTimes(4);
}

async function verifyRetests() {
  resetMockState();
  const { req, quote, batch, started } = bridge.extra.retests;
  const { count, existingOnly, ...scope } = req;
  await mockInvoke.withImplementation(async (cmd, args) => {
    if (cmd === "review_retest_quote") {
      expect(args).toEqual({ req });
      return quote;
    }
    if (cmd === "review_retest_apply") {
      expect(args).toEqual({ req: { quoteId: quote.quoteId } });
      return batch;
    }
    if (cmd === "review_retest_start") {
      expect(args).toEqual({ req: { batchId: batch.batchId } });
      return started;
    }
    throw new Error("Unexpected retest IPC " + cmd);
  }, async () => {
    const view = render(
      <QueryClientProvider client={new QueryClient()}>
        <RetestControls scope={scope} kpById={new Map()} />
      </QueryClientProvider>,
    );
    fireEvent.change(screen.getByRole("spinbutton"), { target: { value: String(count) } });
    fireEvent.click(screen.getByTestId(existingOnly ? "retest-local" : "retest-quote"));
    expect(await screen.findByTestId("retest-availability")).toHaveTextContent(
      "已有 " + quote.available + " 题，缺 " + quote.missing + " 题",
    );
    expect(mockInvoke).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByTestId("retest-claim"));
    await waitFor(() => expect(screen.getByTestId("retest-start")).toBeEnabled());
    expect(mockInvoke).toHaveBeenCalledTimes(2);
    expect(view.container.textContent).not.toContain("KS_");
    expect(await api.reviewRetestStart({ batchId: batch.batchId })).toEqual(started);
    expect(mockInvoke).toHaveBeenCalledTimes(3);
  });
}

async function verifyGrading() {
  resetMockState();
  const { attempts, quotes, results, submitted } = bridge.extra.grading;
  const detail: ArtifactDetail = bridge.artifacts[0];
  const artifactId = detail.summary.id;
  const meta = reviewMetadata(artifactId, detail);
  if (!meta) throw new Error("Missing guide");
  await mockInvoke.withImplementation(async (cmd, args) => {
    if (cmd === "review_source_list") {
      const sources = bridge.extra.grading.sources;
      expect(args).toEqual({ req: { materialIds: [sources[0].materialId] } });
      return sources;
    }
    expect(cmd).toBe("review_guide_state");
    expect(args).toEqual({ req: { artifactId } });
    return submitted;
  }, async () => {
    const view = render(
      <QueryClientProvider client={new QueryClient()}>
        <MemoryRouter>
          <DocRenderer content={detail.contentMd} citations={detail.citations}
            autoResolveCitations={false} review={{ artifactId, meta, navigatePage: vi.fn() }} />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    await screen.findByTestId("guide-original-10");
    for (let i = 0; i < 10; i++) {
      expect(screen.getByTestId("guide-original-" + (i + 1))).toHaveTextContent(
        JSON.parse(submitted[i].answerJson).text,
      );
      expect(screen.getByTestId("grade-" + attempts[i])).not.toBeChecked();
    }
    expect(mockInvoke.mock.calls.map(([cmd]) => cmd).sort()).toEqual(["review_guide_state", "review_source_list"]);
    view.unmount();
  });

  const done = vi.fn();
  let step = 0;
  const calls = (name: string) => mockInvoke.mock.calls.filter(([cmd]) => cmd === name);
  await mockInvoke.withImplementation(async (cmd, args) => {
    const { quoteId, attemptIds } = quotes[step];
    if (cmd === "review_grade_quote") {
      expect(args).toEqual({ req: { attemptIds } });
      return quotes[step];
    }
    if (cmd === "review_grade_apply") {
      expect(args).toEqual({ req: { quoteId, attemptIds } });
      return results[step];
    }
    throw new Error("Unexpected grading IPC " + cmd);
  }, async () => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <GradeSelection attemptIds={attempts} onDone={done} />
      </QueryClientProvider>,
    );
    expect(screen.getAllByRole("checkbox")).toHaveLength(10);
    for (const i of [2, 6]) fireEvent.click(screen.getByTestId("grade-" + attempts[i]));
    for (step = 0; step < 2; step++) {
      const trigger = step ? "grade-retry-" + attempts[6] : "grade-quote";
      await waitFor(() => expect(screen.getByTestId(trigger)).toBeEnabled());
      fireEvent.click(screen.getByTestId(trigger));
      const confirm = await screen.findByTestId("grade-confirm");
      expect(screen.getByTestId("grade-usage")).toHaveTextContent(quotes[step].targets[0].modelId);
      expect(calls("review_grade_quote")).toHaveLength(step + 1);
      expect(calls("review_grade_apply")).toHaveLength(step);
      fireEvent.click(confirm);
      await waitFor(() => expect(done).toHaveBeenNthCalledWith(step + 1, results[step]));
      expect(calls("review_grade_apply")).toHaveLength(step + 1);
    }
    expect(screen.queryByTestId("grade-retry-" + attempts[6])).toBeNull();
  });
}

async function verifyPrepare() {
  resetMockState();
  const client = new QueryClient();
  const rounds = bridge.extra.rounds;
  const first = decodeSourceList(rounds[0].sources);
  const ids = Object.fromEntries(first.map((r) => [r.title, r.materialId]));
  const renderRound = (step: number) => (
    <QueryClientProvider client={client}>
      <PrepareSelection rows={decodeSourceList(rounds[step].sources)} onClose={vi.fn()} />
    </QueryClientProvider>
  );
  const get = (suffix: string) => screen.getByTestId("review-prepare-" + suffix);
  const click = (suffix: string) => fireEvent.click(get(suffix));
  let step = 0;
  await mockInvoke.withImplementation(async (cmd, args) => {
    const round = rounds[step];
    if (cmd === "review_prepare_estimate") {
      expect(args).toEqual({ req: round.request });
      return round.quote;
    }
    if (cmd === "review_prepare_apply") {
      const { quoteId, digest } = round.quote;
      expect(args).toEqual({ req: { quoteId, digest } });
      return round.result;
    }
    throw new Error("Unexpected preparation IPC " + cmd);
  }, async () => {
    const view = render(renderRound(0));
    expect(get("estimate")).toBeDisabled();
    click("outline-" + ids.unit04);
    click("outline-" + ids.unit06);
    click("page-" + ids.alpha + "-48");
    expect(get("outline-" + ids.unit05)).not.toBeChecked();
    expect(get("outline-" + ids.unit07)).not.toBeChecked();
    for (step = 0; step < rounds.length; step++) {
      if (step) view.rerender(renderRound(step));
      if (step === 1) {
        expect(get("failed")).toHaveTextContent("unit06");
        expect(get("outline-" + ids.unit04)).not.toBeChecked();
        expect(get("outline-" + ids.unit06)).toBeChecked();
        expect(get("page-" + ids.alpha + "-48")).not.toBeChecked();
      }
      if (step === 2) {
        expect(get("estimate")).toBeDisabled();
        expect(get("preview-" + ids.many + "-1")).toHaveTextContent("33");
        click("page-" + ids.many + "-1");
      }
      expect(mockInvoke).toHaveBeenCalledTimes(2 * step);
      click("estimate");
      await screen.findByTestId("review-prepare-apply");
      const lines = screen.getAllByTestId("review-prepare-line");
      const quote = rounds[step].quote;
      expect(lines).toHaveLength(quote.lines.length);
      lines.forEach((line, i) => {
        expect(line).toHaveTextContent("mock-gpt-4.1-mini");
        expect(line).toHaveTextContent(quote.lines[i].costCny.toFixed(4));
      });
      expect(mockInvoke).toHaveBeenCalledTimes(2 * step + 1);
      click("apply");
      const done = await screen.findAllByTestId("review-prepare-done");
      expect(done).toHaveLength(step ? 1 : 2);
      expect(done[0]).toHaveTextContent(["unit04", "unit06", "many"][step]);
    }
    expect(mockInvoke).toHaveBeenCalledTimes(6);
  });
}

async function verifyReopen() {
  resetMockState();
  expect(bridge.scenario).toBe("T4-M3-12");
  const detail: ArtifactDetail = bridge.artifacts[0];
  const audit = bridge.extra.review;
  const [alpha, beta] = decodeSourceList(audit.sources);
  const quote = decodeReviewQuote(audit.quote);
  const meta = reviewMetadata(detail.summary.id, detail);
  if (!meta) throw new Error("Reopened review metadata did not decode");
  expect(meta.digest).toBe(quote.digest);
  const navigatePage = vi.fn();
  const review = { artifactId: detail.summary.id, meta, navigatePage };
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const betaImage = beta.pages[13].imageIds[0];
  const uri = audit.images[beta.materialId][betaImage];
  const calls = (name: string) => mockInvoke.mock.calls.filter(([cmd]) => cmd === name);

  await mockInvoke.withImplementation(async (cmd, args) => {
    if (cmd === "review_source_list") {
      const { req } = args as { req: { materialIds: string[] } };
      return audit.sources.filter((s: typeof beta) => req.materialIds.includes(s.materialId));
    }
    if (cmd === "review_image_get") {
      const { req } = args as { req: { materialId: string; imageId: string } };
      return { dataUri: audit.images[req.materialId][req.imageId] };
    }
    throw new Error("Unexpected IPC on reopen " + cmd);
  }, async () => {
    render(
      <QueryClientProvider client={client}>
        <MemoryRouter>
          <ReviewCoverage review={review} />
          <DocRenderer
            content={detail.contentMd}
            citations={detail.citations}
            autoResolveCitations={false}
            review={review}
          />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(screen.getAllByRole("heading", { name: "卡诺图" })).toHaveLength(1);
    expect(screen.getByText("AI 补充")).toBeInTheDocument();
    expect(screen.getByTestId("review-coverage-" + alpha.materialId)).toHaveTextContent("8–10");
    expect(screen.getByTestId("review-coverage-" + beta.materialId)).toHaveTextContent("14");
    const buttons = await screen.findAllByTestId("review-show-image");
    expect(buttons).toHaveLength(4);
    const button = buttons.find((item) => item.parentElement!.textContent!.includes(beta.title));
    if (!button) throw new Error("Missing beta image control");
    const original = within(button.parentElement!).getByTestId("review-original");
    expect(original).toHaveTextContent("14");
    await waitFor(() => expect(original).toBeEnabled());
    fireEvent.click(original);
    expect(navigatePage).toHaveBeenCalledWith(beta.materialId, 13);
    expect(calls("review_image_get")).toHaveLength(0);
    fireEvent.click(button);
    const image = await screen.findByRole("img", { name: original.textContent! });
    expect(image).toHaveAttribute("src", uri);
    expect(calls("review_image_get")).toHaveLength(1);
    expect(calls("review_image_get")[0][1]).toEqual({
      req: { materialId: beta.materialId, revision: beta.revision, imageId: betaImage },
    });
    fireEvent.error(image);
    expect(await screen.findByTestId("review-damaged")).toBeInTheDocument();
    expect(calls("review_start")).toHaveLength(0);
    expect(calls("review_estimate")).toHaveLength(0);
  });
}
