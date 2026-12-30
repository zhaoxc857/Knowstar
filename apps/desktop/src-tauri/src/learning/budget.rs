//! Shared daily capacity after deduplicating actual work across plan sources.
use super::sprint::{Conflict, Scheduled};
use serde::{Deserialize, Serialize};

fn required_nullable<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<i64>, D::Error> {
    Option::deserialize(d)
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Allocation {
    pub course_id: String,
    #[serde(deserialize_with = "required_nullable")]
    pub locked_minutes: Option<i64>,
    #[serde(deserialize_with = "required_nullable")]
    pub requested_minutes: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DayInput {
    pub day: String,
    pub total_minutes: i64,
    pub allocations: Vec<Allocation>,
}

#[derive(Clone, Debug, Default)]
pub struct CourseUsage {
    pub course_id: String,
    pub goal: String,
    pub remaining_days: i64,
    pub weak_ratio: f64,
    pub remaining_demand: i64,
    pub frozen: Option<i64>,
    pub preserved: std::collections::BTreeSet<String>,
    pub rows: Vec<Scheduled>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CourseAllocation {
    pub course_id: String,
    pub minutes: i64,
    pub committed_minutes: i64,
    pub scheduled_minutes: i64,
    pub frozen: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DayAllocation {
    pub day: String,
    pub total_minutes: i64,
    pub unallocated_minutes: i64,
    pub allocations: Vec<CourseAllocation>,
    #[serde(skip)]
    pub conflicts: Vec<Conflict>,
}

use std::collections::BTreeMap;
struct Share {
    index: usize,
    weight: f64,
    cap: i64,
}

// Fill capped courses first, then round the proportional shares by largest
// remainder. Allocations and indices are in course ID order throughout.
fn distribute(out: &mut DayAllocation, mut shares: Vec<Share>, mut free: i64) {
    while free > 0 && !shares.is_empty() {
        let total: f64 = shares.iter().map(|s| s.weight).sum();
        let initial = free;
        let count = shares.len();
        shares.retain(|s| {
            if initial as f64 * s.weight / total >= s.cap as f64 {
                out.allocations[s.index].minutes += s.cap;
                free -= s.cap;
                false
            } else {
                true
            }
        });
        if shares.len() != count {
            continue;
        }
        let mut remainders = Vec::new();
        for s in &shares {
            let quota = initial as f64 * s.weight / total;
            let floor = quota.floor() as i64;
            out.allocations[s.index].minutes += floor;
            free -= floor;
            remainders.push((quota.fract(), s.index));
        }
        remainders.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        for (_, i) in remainders.into_iter().take(free as usize) {
            out.allocations[i].minutes += 1;
            free -= 1;
        }
        break;
    }
    out.unallocated_minutes = free;
}

fn check_windows(out: &mut DayAllocation, mut slots: Vec<(i64, i64, String)>) {
    slots.sort();
    let mut rest = slots.as_slice();
    while let Some(((start, end, key), tail)) = rest.split_first() {
        rest = tail;
        let mut latest = *end;
        let mut minutes = end - start;
        let mut keys = vec![key.clone()];
        while let Some(((next, finish, id), tail)) = rest.split_first() {
            if *next >= latest {
                break;
            }
            latest = latest.max(*finish);
            minutes += finish - next;
            keys.push(id.clone());
            rest = tail;
        }
        if keys.len() > 1 {
            out.conflicts.push(Conflict {
                day: out.day.clone(),
                course_id: None,
                shortfall_minutes: minutes - (latest - start),
                reason: "overlap".into(),
                occurrence_keys: keys,
            });
        }
    }
}

pub fn allocate_day(day: &DayInput, usage: &[CourseUsage]) -> DayAllocation {
    let mut out = DayAllocation {
        day: day.day.clone(),
        total_minutes: day.total_minutes,
        ..Default::default()
    };
    let mut shares = Vec::new();
    let mut fixed = Vec::new();
    let mut reserved = 0;
    let mut keys = Vec::new();
    let mut subjects = usage.iter().collect::<Vec<_>>();
    subjects.sort_by_key(|u| &u.course_id);
    let settings: BTreeMap<_, _> = day.allocations.iter().map(|a| (&a.course_id, a)).collect();
    let mut reason = "completed";
    for u in subjects {
        let mut rows = BTreeMap::new();
        for row in &u.rows {
            if row.fixed() || u.frozen.is_some() || u.preserved.contains(&row.occurrence_key) {
                let existing = rows.entry(&row.occurrence_key).or_insert(row);
                if row.completed {
                    *existing = row;
                }
            }
        }
        rows.retain(|_, r| r.booked_day() == day.day);
        let done: i64 = rows
            .values()
            .filter(|r| r.completed)
            .map(|r| r.minutes)
            .sum();
        let pending: i64 = rows
            .values()
            .filter(|r| !r.completed && r.fixed())
            .map(|r| r.minutes)
            .sum();
        let committed = done + pending;
        for r in rows.values().filter(|r| !r.completed) {
            if let Some(start) = r.start_minute {
                fixed.push((start, start + r.minutes, r.occurrence_key.clone()));
            }
        }
        let conf = settings.get(&u.course_id);
        let lock = conf.and_then(|a| a.locked_minutes);
        let requested = conf.and_then(|a| a.requested_minutes);
        let exact = u.frozen.or(lock).or(requested);
        // Another source's automatic task consumes time without becoming
        // a manual commitment in the editable plan.
        let minimum: i64 = rows.values().map(|r| r.minutes).sum();
        let minutes = exact.unwrap_or(minimum).max(minimum);
        let mut report = |reason: &str, shortfall_minutes: i64| {
            out.conflicts.push(Conflict {
                day: day.day.clone(),
                course_id: Some(u.course_id.clone()),
                shortfall_minutes,
                reason: reason.into(),
                occurrence_keys: rows.keys().map(|k| (*k).clone()).collect(),
            });
        };
        if let Some(fixed_total) = exact {
            if fixed_total < minimum {
                report(
                    if done >= minimum {
                        "completed"
                    } else {
                        "manual"
                    },
                    minimum - fixed_total,
                );
            }
            if u.frozen.is_none()
                && let Some(n) = requested
            {
                if let Some(locked) = lock
                    && locked != n
                {
                    report("locked", (locked - n).abs());
                } else if n > minimum + u.remaining_demand {
                    report("manual", n - minimum - u.remaining_demand);
                }
            }
        } else if u.remaining_demand > 0 {
            let factor = match u.goal.as_str() {
                "highScore" => 1.2,
                "coverage" => 1.1,
                _ => 1.,
            };
            let weight =
                (1. + u.weak_ratio.clamp(0., 1.)) * factor / (u.remaining_days.max(1) as f64);
            shares.push(Share {
                index: out.allocations.len(),
                weight,
                cap: u.remaining_demand,
            });
        }
        if lock.is_some() || u.frozen.is_some() || minimum > committed {
            reason = "locked";
        } else if reason != "locked" && (pending > 0 || requested.is_some()) {
            reason = "manual";
        }
        keys.extend(rows.keys().map(|k| (*k).clone()));
        reserved += minutes;
        out.allocations.push(CourseAllocation {
            course_id: u.course_id.clone(),
            minutes,
            committed_minutes: committed,
            scheduled_minutes: minimum,
            frozen: u.frozen.is_some(),
        });
    }
    check_windows(&mut out, fixed);
    if reserved > day.total_minutes {
        out.conflicts.push(Conflict {
            day: day.day.clone(),
            course_id: None,
            shortfall_minutes: reserved - day.total_minutes,
            reason: reason.into(),
            occurrence_keys: keys,
        });
    }
    distribute(&mut out, shares, (day.total_minutes - reserved).max(0));
    out
}

#[cfg(test)]
mod tests;
