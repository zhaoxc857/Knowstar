//! Deterministic, single-course planning. All dates and evidence are supplied by the caller.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Scheduled {
    pub occurrence_key: String,
    pub day: String,
    pub course_id: String,
    pub plan_ids: Vec<String>,
    pub kp_id: Option<String>,
    pub stage: String,
    pub minutes: i64,
    pub start_minute: Option<i64>,
    pub manual: bool,
    pub completed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_day: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub completed_day_estimated: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Omitted {
    pub course_id: String,
    pub kp_id: Option<String>,
    pub minutes: i64,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Conflict {
    pub day: String,
    pub course_id: Option<String>,
    pub shortfall_minutes: i64,
    pub reason: String,
    pub occurrence_keys: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Activity {
    pub row: Scheduled,
    pub material_id: Option<String>,
    pub prereqs: Vec<String>,
    pub section: String,
    pub importance: i64,
    pub difficulty: i64,
    pub weak: bool,
    pub transfer: bool,
    pub unseen: bool,
    pub focused: bool,
    pub due: Option<String>,
    pub due_minute: Option<i64>,
    // Scheduling floor for new suggestions, independent of the original due
    // date used to prioritize and identify each review round.
    // The digest already includes the resulting schedule, not the clock tick.
    #[serde(skip)]
    pub(super) not_before: Option<(String, i64)>,
    pub outside_scope: bool,
    pub title: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SprintInput {
    pub goal: String,
    pub exam_day: String,
    pub exam_minute: Option<i64>,
    pub days: BTreeMap<String, i64>,
    pub candidates: Vec<Activity>,
    pub mastered: BTreeSet<String>,
    pub preserved: BTreeSet<String>,
}

#[derive(Debug, Default, PartialEq)]
pub struct SprintResult {
    pub tasks: Vec<Scheduled>,
    pub omitted: Vec<Omitted>,
    pub(super) resume_shortfall: Option<(i64, String)>,
    pub conflicts: Vec<Conflict>,
}

impl Scheduled {
    pub fn booked_day(&self) -> &str {
        self.completed_day.as_deref().unwrap_or(&self.day)
    }
    pub fn fixed(&self) -> bool {
        self.completed || self.manual || self.start_minute.is_some() || self.legacy
    }
}

// Row identity is independent of the scheduled day. Prefer actual progress and
// explicit user choices, but retain all plans and canonical evidence metadata.
pub fn merge(candidates: &[Activity]) -> BTreeMap<String, Activity> {
    let mut rows = BTreeMap::<String, Activity>::new();
    for item in candidates {
        let entry = rows
            .entry(item.row.occurrence_key.clone())
            .or_insert_with(|| item.clone());
        let mut plans = entry.row.plan_ids.clone();
        plans.extend(item.row.plan_ids.iter().cloned());
        plans.sort();
        plans.dedup();
        let priority = |r: &Scheduled| (r.completed, r.fixed(), r.task_id.is_some());
        let old = entry.row.clone();
        if item.row.task_id.is_none() {
            *entry = item.clone();
        }
        entry.row = if priority(&old) > priority(&item.row) {
            old
        } else {
            item.row.clone()
        };
        entry.row.plan_ids = plans;
    }
    rows
}

impl Activity {
    fn earliest(&self, day: &str) -> i64 {
        let release = match self.due.as_deref() {
            Some(due) if due > day => 1440,
            Some(due) if due == day => self.due_minute.unwrap_or(0),
            _ => 0,
        };
        match &self.not_before {
            Some((date, _)) if date.as_str() > day => 1440,
            Some((date, start)) if date == day => release.max(*start),
            _ => release,
        }
    }

    fn priority(
        &self,
        goal: &str,
        foundations: &BTreeSet<String>,
        covered: &BTreeSet<String>,
    ) -> (
        bool,
        &str,
        i64,
        bool,
        [i64; 4],
        std::cmp::Reverse<i64>,
        &str,
    ) {
        let core = self
            .row
            .kp_id
            .as_ref()
            .is_some_and(|id| foundations.contains(id));
        let rank = match goal {
            "coverage" => [
                i64::from(!self.unseen),
                i64::from(covered.contains(&self.section)),
                i64::from(!self.weak),
                0,
            ],
            "highScore" => [
                i64::from(!self.weak),
                self.importance.saturating_neg(),
                i64::from(!self.transfer),
                0,
            ],
            _ => [i64::from(!core), i64::from(!self.weak), self.difficulty, 0],
        };
        (
            self.due.is_none(),
            self.due.as_deref().unwrap_or_default(),
            self.due_minute.unwrap_or(0),
            !self.focused,
            rank,
            std::cmp::Reverse(self.importance),
            &self.row.occurrence_key,
        )
    }
}

// These half-open intervals prove a day's work fits. Do not persist inferred
// start times: only an explicit start should become a fixed appointment.
struct DayWindow<'a> {
    close: i64,
    gaps: Vec<(i64, i64)>,
    overlaps: BTreeSet<&'a str>,
}

impl<'a> DayWindow<'a> {
    fn new(close: i64, pins: &[&'a Scheduled]) -> Self {
        let mut starts: Vec<_> = pins
            .iter()
            .filter_map(|r| {
                let start = r.start_minute?;
                Some((start, start + r.minutes, r.occurrence_key.as_str()))
            })
            .collect();
        starts.sort_unstable();
        let mut gaps = Vec::new();
        let mut overlaps = BTreeSet::new();
        let (mut cursor, mut previous) = (0, "");
        for (start, end, key) in starts {
            if start < cursor {
                overlaps.extend([previous, key]);
            } else if cursor < close && start > cursor {
                gaps.push((cursor, start.min(close)));
            }
            if end > cursor {
                (cursor, previous) = (end, key);
            }
        }
        if cursor < close {
            gaps.push((cursor, close));
        }
        Self {
            close,
            gaps,
            overlaps,
        }
    }

    fn reserve_pin(&mut self, row: &Scheduled, earliest: i64) -> bool {
        if let Some(start) = row.start_minute {
            return start >= earliest
                && start + row.minutes <= self.close
                && !self.overlaps.contains(row.occurrence_key.as_str());
        }
        let Some(slot) = self.slot(earliest, row.minutes) else {
            return false;
        };
        self.reserve(slot, row.minutes);
        true
    }

    fn slot(&self, earliest: i64, minutes: i64) -> Option<(usize, i64)> {
        self.gaps.iter().enumerate().find_map(|(index, &(lo, hi))| {
            let start = lo.max(earliest);
            (start + minutes <= hi).then_some((index, start))
        })
    }

    fn reserve(&mut self, (index, start): (usize, i64), minutes: i64) -> i64 {
        let (lo, hi) = self.gaps.remove(index);
        let end = start + minutes;
        if end < hi {
            self.gaps.insert(index, (end, hi));
        }
        if lo < start {
            self.gaps.insert(index, (lo, start));
        }
        end
    }
}

struct WindowJob<'a> {
    row: &'a Scheduled,
    prereqs: &'a [String],
    providers: Vec<Vec<usize>>,
    open: i64,
    close: i64,
}

impl WindowJob<'_> {
    // Each prerequisite needs one finished activity in this course. The
    // caller removes knowledge already available before today's schedule.
    fn ready(&self, finishes: &[Option<i64>]) -> Option<i64> {
        self.providers.iter().try_fold(self.open, |start, group| {
            let first = group.iter().filter_map(|&i| finishes[i]).min()?;
            Some(start.max(first))
        })
    }

    fn slot(&self, window: &DayWindow<'_>, after: i64) -> Option<(usize, i64)> {
        window
            .slot(self.open.max(after), self.row.minutes)
            .filter(|(_, start)| start + self.row.minutes <= self.close)
    }
}

// Jobs are ordered by closing time. For every such prefix, count work
// confined to each suffix of the day. Prefer the narrowest worst overload
// so unrelated activities don't appear in the conflict.
fn overload(jobs: &[WindowJob<'_>]) -> Option<(i64, i64, i64)> {
    let mut demand = BTreeMap::<i64, i64>::new();
    let mut worst = None;
    for job in jobs {
        *demand.entry(job.open).or_default() += job.row.minutes;
        let mut total = 0;
        for (&open, minutes) in demand.iter().rev() {
            total += minutes;
            let span = job.close - open;
            if total > span {
                worst = worst.max(Some((total - span, -span, open, job.close)));
            }
        }
    }
    worst.map(|(missing, _, open, close)| (open, close, missing))
}

// Reserve explicit appointments before testing flexible work. A reserved
// appointment is not evidence of completion until its prerequisites fit.
fn pack_shared(
    jobs: &[WindowJob<'_>],
    mut pending: Vec<usize>,
    mut window: DayWindow<'_>,
) -> Option<(i64, Vec<String>)> {
    let mut finishes = vec![None; jobs.len()];
    let mut booked: Vec<_> = jobs
        .iter()
        .enumerate()
        .filter(|(_, a)| a.row.start_minute.is_some())
        .map(|(i, a)| (a.open, a.close, i))
        .collect();
    while !pending.is_empty() {
        let next = pending
            .iter()
            .position(|&i| jobs[i].ready(&finishes).is_some());
        let i = pending.remove(next.unwrap_or(0));
        let job = &jobs[i];
        let ready = job.ready(&finishes).unwrap_or(job.close);
        if job.row.start_minute.is_some() {
            if ready <= job.open {
                finishes[i] = Some(job.close);
                continue;
            }
        } else if let Some(slot) = job.slot(&window, ready) {
            let end = window.reserve(slot, job.row.minutes);
            booked.push((slot.1, end, i));
            finishes[i] = Some(end);
            continue;
        }
        let longest = window
            .gaps
            .iter()
            .map(|&(lo, hi)| hi.min(job.close) - lo.max(ready))
            .max()
            .unwrap_or(0)
            .max(0);
        let mut blocked = BTreeSet::from([i]);
        blocked.extend(
            booked
                .iter()
                .filter(|(lo, hi, _)| *lo < job.close && *hi > ready)
                .map(|&(_, _, id)| id),
        );
        for group in &job.providers {
            if let Some((_, id)) = group
                .iter()
                .filter_map(|&id| Some((finishes[id]?, id)))
                .min()
            {
                blocked.insert(id);
            }
        }
        let keys = blocked
            .into_iter()
            .map(|id| jobs[id].row.occurrence_key.clone())
            .collect();
        return Some((job.row.minutes - longest, keys));
    }
    None
}

// Include fixed appointments in the subset order. Each transition must
// follow at least one provider of every prerequisite; fixed jobs can only
// fit at their exact start. The earliest finish dominates for each subset.
fn can_reorder(jobs: &[WindowJob<'_>], pins: &[&Scheduled]) -> bool {
    if jobs.len() > 12 {
        let mut order: Vec<_> = (0..jobs.len()).collect();
        order.sort_by_key(|&i| {
            let a = &jobs[i];
            (a.close - a.open - a.row.minutes, a.close)
        });
        if pack_shared(jobs, order.clone(), DayWindow::new(1440, pins)).is_none() {
            return true;
        }
        // A longer activity can need the earlier gap even with more slack.
        // Order by latest possible start without expanding the subset search.
        order.sort_by_key(|&i| jobs[i].close - jobs[i].row.minutes);
        return pack_shared(jobs, order, DayWindow::new(1440, pins)).is_none();
    }
    let mut finishes = vec![1441; 1 << jobs.len()];
    finishes[0] = 0;
    for mask in 0..finishes.len() {
        let after = finishes[mask];
        if after > 1440 {
            continue;
        }
        for (i, a) in jobs.iter().enumerate() {
            let bit = 1 << i;
            let end = after.max(a.open) + a.row.minutes;
            if mask & bit == 0
                && end <= a.close
                && a.providers
                    .iter()
                    .all(|group| group.iter().any(|id| mask & (1 << id) != 0))
            {
                let finish = &mut finishes[mask | bit];
                *finish = (*finish).min(end);
            }
        }
    }
    finishes[finishes.len() - 1] <= 1440
}

pub(super) fn shared_window_conflict(day: &str, items: &[(Activity, i64)]) -> Option<Conflict> {
    let mut courses = items
        .iter()
        .filter(|(a, _)| !a.row.completed && a.row.day == day)
        .map(|(a, _)| &a.row.course_id);
    let first = courses.next()?;
    if courses.all(|id| id == first) {
        return None;
    }
    window_conflict(day, items)
}

// A sprint already packed each individual course. An ordinary proposal
// also needs to check its own flexible tasks against same-course pins.
pub(super) fn window_conflict(day: &str, items: &[(Activity, i64)]) -> Option<Conflict> {
    let mut jobs: Vec<_> = items
        .iter()
        .filter(|(a, _)| !a.row.completed && a.row.day == day)
        .map(|(a, close)| {
            let row = &a.row;
            let (open, close) = match row.start_minute {
                Some(start) => (start, start + row.minutes),
                None => (a.earliest(day), *close),
            };
            WindowJob {
                row,
                open,
                close,
                prereqs: &a.prereqs,
                providers: Vec::new(),
            }
        })
        .collect();
    jobs.sort_by_key(|a| {
        (
            a.close,
            a.open,
            std::cmp::Reverse(a.row.minutes),
            &a.row.occurrence_key,
        )
    });
    let mut providers = BTreeMap::<(&str, &str), Vec<usize>>::new();
    for (i, job) in jobs.iter().enumerate() {
        if let Some(kp) = &job.row.kp_id {
            providers
                .entry((&job.row.course_id, kp))
                .or_default()
                .push(i);
        }
    }
    for job in &mut jobs {
        job.providers = job
            .prereqs
            .iter()
            .filter_map(|kp| providers.get(&(&job.row.course_id, kp)).cloned())
            .collect();
    }
    let pins: Vec<_> = jobs
        .iter()
        .filter_map(|a| a.row.start_minute.map(|_| a.row))
        .collect();
    let window = DayWindow::new(1440, &pins);
    if !window.overlaps.is_empty() {
        return None; // allocate_day already reports explicit collisions.
    }
    let (mut missing, mut keys) = pack_shared(&jobs, (0..jobs.len()).collect(), window)?;
    if let Some((open, close, shortage)) = overload(&jobs) {
        missing = shortage;
        keys = jobs
            .iter()
            .filter(|a| a.open >= open && a.close <= close)
            .map(|a| a.row.occurrence_key.clone())
            .collect();
    } else if can_reorder(&jobs, &pins) {
        return None;
    }
    keys.sort();
    Some(Conflict {
        day: day.into(),
        course_id: None,
        shortfall_minutes: missing,
        reason: "overlap".into(),
        occurrence_keys: keys,
    })
}

pub fn build_sprint(input: &SprintInput) -> SprintResult {
    let mut result = SprintResult::default();
    let mut pending = merge(&input.candidates);
    let mut available = input.mastered.clone();
    let foundations = pending
        .values()
        .flat_map(|a| a.prereqs.iter().cloned())
        .collect();
    let mut covered = BTreeSet::new();
    let pins: Vec<_> = pending
        .extract_if(.., |key, item| {
            item.row.fixed() || input.preserved.contains(key)
        })
        .map(|(_, item)| item)
        .collect();
    let exam_close = input.exam_minute.unwrap_or(1440);
    let mut missed_window = BTreeSet::new();
    result.tasks.extend(pins.iter().map(|a| a.row.clone()));
    for (day, limit) in &input.days {
        if day > &input.exam_day {
            break;
        }
        let close = if day == &input.exam_day {
            exam_close
        } else {
            1440
        };
        let mut free = (*limit).min(close);
        let mut fixed = Vec::new();
        for item in &pins {
            let row = &item.row;
            if row.completed
                && row.booked_day() <= day.as_str()
                && let Some(kp) = &row.kp_id
            {
                available.insert(kp.clone());
            }
            if row.booked_day() == day {
                fixed.push(row);
                free -= row.minutes;
            }
        }
        // A planned prerequisite unlocks later days only after its own
        // constraints pass. Keep impossible pins visible for correction.
        let mut unlock = Vec::new();
        let mut window = DayWindow::new(close, &fixed);
        let mut todays_pins: Vec<_> = pins
            .iter()
            .filter(|a| !a.row.completed && a.row.day == *day)
            .collect();
        // Fixed starts already occupy their intervals. Use earlier releases
        // first so a later release cannot leave a short, unusable gap.
        todays_pins.sort_by_key(|a| (a.earliest(day), std::cmp::Reverse(a.row.minutes)));
        for item in todays_pins {
            let r = &item.row;
            if item.outside_scope
                || !item.prereqs.iter().all(|id| available.contains(id))
                || !window.reserve_pin(r, item.earliest(day))
            {
                result.conflicts.push(Conflict {
                    day: day.clone(),
                    course_id: Some(r.course_id.clone()),
                    shortfall_minutes: r.minutes,
                    reason: "manual".into(),
                    occurrence_keys: vec![r.occurrence_key.clone()],
                });
            } else if free >= 0
                && let Some(kp) = &r.kp_id
            {
                unlock.push(kp.clone());
            }
        }
        if free < 0 {
            result.conflicts.push(Conflict {
                day: day.clone(),
                course_id: fixed.first().map(|r| r.course_id.clone()),
                shortfall_minutes: -free,
                reason: if fixed.iter().any(|r| !r.completed) {
                    "manual"
                } else {
                    "completed"
                }
                .into(),
                occurrence_keys: fixed.iter().map(|r| r.occurrence_key.clone()).collect(),
            });
        }
        let mut ready_at = BTreeMap::new();
        let release = |a: &Activity, ready: &BTreeMap<String, i64>| {
            a.prereqs
                .iter()
                .filter_map(|id| ready.get(id))
                .copied()
                .fold(a.earliest(day), i64::max)
        };
        while free > 0 {
            let next = pending
                .iter()
                .filter(|(_, a)| {
                    !a.outside_scope
                        && a.row.minutes <= free
                        && a.due.as_ref().is_none_or(|d| d <= day)
                        && a.prereqs.iter().all(|p| available.contains(p))
                })
                .filter_map(|(key, a)| {
                    let slot = window.slot(release(a, &ready_at), a.row.minutes)?;
                    Some((key, a, slot))
                })
                .min_by_key(|(_, a, _)| a.priority(&input.goal, &foundations, &covered))
                .map(|(key, _, slot)| (key.clone(), slot));
            let Some((item, slot)) =
                next.and_then(|(key, slot)| pending.remove(&key).map(|a| (a, slot)))
            else {
                break;
            };
            let mut row = item.row;
            row.day = day.clone();
            free -= row.minutes;
            let end = window.reserve(slot, row.minutes);
            if let Some(kp) = &row.kp_id
                && available.insert(kp.clone())
            {
                ready_at.insert(kp.clone(), end);
            }
            covered.insert(item.section);
            result.tasks.push(row);
        }
        // If a resume cannot place any new work, report the smallest real
        // deficit after the same fixed appointments and release times.
        for a in pending.values().filter(|a| {
            a.not_before.is_some()
                && !a.outside_scope
                && a.due.as_ref().is_none_or(|due| due <= day)
                && a.prereqs.iter().all(|p| available.contains(p))
        }) {
            let open = release(a, &ready_at);
            let longest = window
                .gaps
                .iter()
                .map(|&(lo, hi)| hi - open.max(lo))
                .max()
                .unwrap_or(0);
            let deficit = a.row.minutes - free.min(longest).max(0);
            if deficit > 0
                && result
                    .resume_shortfall
                    .as_ref()
                    .is_none_or(|(n, _)| deficit < *n)
            {
                result.resume_shortfall = Some((deficit, day.clone()));
            }
        }
        if day == &input.exam_day {
            for (key, a) in &pending {
                let earliest = release(a, &ready_at);
                if (earliest > 0 || free >= a.row.minutes)
                    && window.slot(earliest, a.row.minutes).is_none()
                {
                    missed_window.insert(key.clone());
                }
            }
        }
        available.extend(unlock);
    }
    for item in pending.into_values() {
        let reason = if item.outside_scope {
            "outsideScope"
        } else if item.earliest(&input.exam_day) + item.row.minutes > exam_close
            || missed_window.contains(&item.row.occurrence_key)
        {
            "deadline"
        } else if !item.prereqs.iter().all(|id| available.contains(id)) {
            "prerequisite"
        } else {
            "capacity"
        };
        result.omitted.push(Omitted {
            course_id: item.row.course_id,
            kp_id: item.row.kp_id,
            minutes: item.row.minutes,
            reason: reason.into(),
        });
    }
    result
}

#[cfg(test)]
mod tests;
