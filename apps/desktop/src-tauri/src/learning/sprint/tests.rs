use super::*;
use crate::review_contract::occurrence_key;

#[test]
fn overdue_unfinished_fixed_work_does_not_satisfy_prerequisites() {
    let mut input = sample(2, 40);
    input.candidates[0].row.manual = true;
    input.candidates[0].row.day = "2032-02-26".into();
    input.candidates[1].prereqs = vec!["k01".into()];
    let s = build_sprint(&input);
    assert_eq!(s.tasks.len(), 1);
    assert_eq!(s.omitted[0].reason, "prerequisite");
    input.candidates[0].row.completed = true;
    input.candidates[0].row.completed_day = Some("2032-02-26".into());
    assert_eq!(build_sprint(&input).tasks.len(), 2);
}

#[test]
fn invalid_pins_never_unlock_dependents_or_bypass_prerequisites() {
    for reason in ["cycle", "due", "outside"] {
        let mut input = sample(3, 20);
        input.days.insert("2032-03-01".into(), 40);
        let pinned = &mut input.candidates[0];
        pinned.row.day = "2032-02-27".into();
        pinned.row.manual = true;
        match reason {
            "cycle" => pinned.prereqs = vec!["k02".into()],
            "due" => pinned.due = Some("2032-03-01".into()),
            _ => pinned.outside_scope = true,
        }
        for i in 1..3 {
            input.candidates[i].prereqs = vec!["k01".into()];
        }
        let result = build_sprint(&input);
        assert_eq!(result.tasks.len(), 1, "{reason}");
        assert_eq!(result.omitted.len(), 2, "{reason}");
        assert_eq!(result.conflicts.len(), 1, "{reason}");
        assert_eq!(
            result.conflicts[0].occurrence_keys,
            [input.candidates[0].row.occurrence_key.clone()]
        );
    }
}

fn item(i: usize) -> Activity {
    let kp = format!("k{i:02}");
    let high = (2..=31).contains(&i);
    Activity {
        row: Scheduled {
            occurrence_key: occurrence_key("c", "learn", &kp, "0"),
            course_id: "c".into(),
            kp_id: Some(kp),
            stage: "learn".into(),
            minutes: 20,
            plan_ids: vec!["p".into()],
            ..Default::default()
        },
        difficulty: if high {
            3
        } else if i == 1 {
            1
        } else {
            2
        },
        importance: if high { 5 } else { 2 },
        prereqs: if i == 32 { vec!["k01".into()] } else { vec![] },
        weak: true,
        unseen: i != 2,
        section: format!("s{}", i % 4),
        ..Default::default()
    }
}
fn sample(n: usize, minutes: i64) -> SprintInput {
    SprintInput {
        goal: "pass".into(),
        exam_day: "2032-03-02".into(),
        days: [("2032-02-27".into(), minutes)].into(),
        candidates: (1..=n).map(item).collect(),
        ..Default::default()
    }
}
#[test]
fn fifty_four_units_fit_only_thirty_and_goal_changes_the_set() {
    let mut input = sample(54, 120);
    for day in ["2032-02-28", "2032-02-29", "2032-03-01", "2032-03-02"] {
        input.days.insert(day.into(), 120);
    }
    let original = input.clone();
    let pass = build_sprint(&input);
    assert_eq!(input, original);
    assert_eq!(pass.tasks.iter().map(|t| t.minutes).sum::<i64>(), 600);
    assert_eq!(pass.omitted.iter().map(|t| t.minutes).sum::<i64>(), 480);
    for day in input.days.keys() {
        assert_eq!(pass.tasks.iter().filter(|t| &t.day == day).count(), 6);
    }
    assert_eq!(pass.tasks[0].kp_id.as_deref(), Some("k01"));
    input.candidates.reverse();
    assert_eq!(build_sprint(&input), pass);
    input.goal = "highScore".into();
    let high = build_sprint(&input);
    assert_eq!(high.tasks.len(), 30);
    assert!(high.tasks.iter().all(|t| t.kp_id.as_deref() != Some("k01")));
    input.goal = "coverage".into();
    let coverage = build_sprint(&input);
    assert_eq!(
        coverage
            .tasks
            .iter()
            .take(4)
            .map(|t| input
                .candidates
                .iter()
                .find(|a| a.row.kp_id == t.kp_id)
                .unwrap()
                .section
                .clone())
            .collect::<BTreeSet<_>>()
            .len(),
        4
    );
}
#[test]
fn daily_and_sprint_share_one_retest_not_the_next_round() {
    let mut input = sample(1, 60);
    input.days.insert("2032-03-02".into(), 60);
    let mut first = item(1);
    first.due = Some("2032-02-27".into());
    first.row.occurrence_key = occurrence_key("c", "retest", "b:甲", "1");
    let mut daily = first.clone();
    daily.row.plan_ids = vec!["d".into()];
    daily.row.task_id = Some("task".into());
    let mut next = first.clone();
    next.row.occurrence_key = occurrence_key("c", "retest", "b:甲", "2");
    next.due = Some("2032-03-02".into());
    input.candidates = vec![first, daily, next];
    let res = build_sprint(&input);
    assert_eq!(res.tasks.len(), 2);
    assert_eq!(res.tasks[0].plan_ids, ["d", "p"]);
    assert_eq!(
        60 - res
            .tasks
            .iter()
            .filter(|t| t.day == "2032-02-27")
            .map(|t| t.minutes)
            .sum::<i64>(),
        40
    );
    assert_ne!(res.tasks[0].occurrence_key, res.tasks[1].occurrence_key);
    input.candidates[1].row.completed = true;
    input.candidates[1].row.completed_day = Some("2032-02-27".into());
    let result = build_sprint(&input);
    assert_eq!(result.tasks.iter().filter(|t| !t.completed).count(), 1);
    assert_eq!(
        result.tasks.iter().find(|t| !t.completed).unwrap().day,
        "2032-03-02"
    );
}
#[test]
fn cycles_block_dependents_and_only_whole_groups_fit() {
    let mut input = sample(4, 19);
    input.days.insert("2032-03-01".into(), 40);
    for (i, p) in [(0, "k02"), (1, "k01"), (2, "k01")] {
        input.candidates[i].prereqs = vec![p.into()];
    }
    let s = build_sprint(&input);
    assert_eq!(s.tasks.len(), 1);
    assert_eq!(s.tasks[0].day, "2032-03-01");
    assert_eq!(
        s.omitted
            .iter()
            .filter(|o| o.reason == "prerequisite")
            .count(),
        3
    );
    input.candidates[0].prereqs.clear();
    let s = build_sprint(&input);
    assert_eq!(s.tasks[0].kp_id.as_deref(), Some("k01"));
    assert_eq!(s.tasks.len(), 2);
}
#[test]
fn manual_and_completed_reserve_time_before_due_and_ordinary_items() {
    let mut input = sample(5, 60);
    input.candidates[4].row.completed = true;
    input.candidates[4].row.completed_day = Some("2032-02-27".into());
    input.candidates[4].row.day = "2032-02-26".into();
    input.candidates[3].row.manual = true;
    input.candidates[3].row.day = "2032-02-27".into();
    input.candidates[2].due = Some("2032-02-26".into());
    let result = build_sprint(&input);
    assert_eq!(result.tasks.len(), 3);
    assert!(
        result
            .tasks
            .iter()
            .any(|t| t.kp_id.as_deref() == Some("k03"))
    );
    assert_eq!(result.omitted.len(), 2);
}
#[test]
fn deadlines_scope_and_legacy_are_explicit() {
    let mut input = sample(4, 60);
    input.candidates[0].outside_scope = true;
    input.candidates[1].due = Some("2032-03-03".into());
    for i in [2, 3] {
        let task = &mut input.candidates[i].row;
        task.occurrence_key = occurrence_key("c", "legacy", &i.to_string(), "0");
        task.kp_id = Some("same".into());
        task.day = "2032-02-27".into();
        task.legacy = true;
    }
    let s = build_sprint(&input);
    assert_eq!(s.tasks.len(), 2);
    assert_eq!(
        s.omitted
            .iter()
            .map(|o| o.reason.as_str())
            .collect::<BTreeSet<_>>(),
        ["deadline", "outsideScope"].into()
    );
}

const FIRST: &str = "2032-02-27";
const SECOND: &str = "2032-02-28";

fn due_on_first(a: &mut Activity, minute: i64) {
    a.due = Some(FIRST.into());
    a.due_minute = Some(minute);
}

#[test]
fn whole_activity_must_fit_after_due_before_midnight_or_roll_to_next_day() {
    let mut input = sample(2, 40);
    due_on_first(&mut input.candidates[0], 1430);
    input.candidates[1].prereqs = vec!["k01".into()];
    input.exam_day = FIRST.into();
    let result = build_sprint(&input);
    assert!(result.tasks.is_empty());
    assert_eq!(result.omitted[0].reason, "deadline");
    assert_eq!(result.omitted[1].reason, "prerequisite");

    input.exam_day = SECOND.into();
    input.days.insert(SECOND.into(), 40);
    let next = build_sprint(&input);
    assert_eq!(next.tasks.len(), 2);
    assert!(next.tasks.iter().all(|r| r.day == SECOND));
}

#[test]
fn impossible_manual_fixed_and_shared_pins_cannot_unlock_later_days() {
    for kind in ["manual", "fixed", "shared"] {
        let mut input = sample(2, 40);
        input.days.insert(SECOND.into(), 40);
        let pin = &mut input.candidates[0];
        due_on_first(pin, 1430);
        pin.row.day = FIRST.into();
        match kind {
            "manual" => pin.row.manual = true,
            "fixed" => pin.row.start_minute = Some(1430),
            _ => {
                pin.row.plan_ids.push("other".into());
                input.preserved.insert(pin.row.occurrence_key.clone());
            }
        }
        input.candidates[1].prereqs = vec!["k01".into()];
        let result = build_sprint(&input);
        assert_eq!(result.conflicts.len(), 1, "{kind}");
        assert_eq!(result.conflicts[0].reason, "manual");
        assert_eq!(
            result.conflicts[0].occurrence_keys,
            [input.candidates[0].row.occurrence_key.clone()]
        );
        assert_eq!(result.tasks.len(), 1);
        assert_eq!(result.omitted[0].reason, "prerequisite");
    }
}

fn exam_morning(n: usize, minutes: i64) -> SprintInput {
    let mut input = sample(n, minutes);
    input.exam_day = FIRST.into();
    input.exam_minute = Some(480);
    input
}

#[test]
fn exam_cutoff_uses_due_plus_full_duration_only_on_exam_day() {
    let mut input = exam_morning(1, 20);
    due_on_first(&mut input.candidates[0], 470);
    let blocked = build_sprint(&input);
    assert!(blocked.tasks.is_empty());
    assert_eq!(blocked.omitted[0].reason, "deadline");
    input.exam_day = SECOND.into();
    assert_eq!(build_sprint(&input).tasks[0].day, FIRST);
    input.exam_day = FIRST.into();
    input.candidates[0].due_minute = Some(460);
    assert_eq!(build_sprint(&input).tasks[0].day, FIRST);
}

#[test]
fn automatic_work_cannot_reuse_the_same_end_of_day_or_reverse_prerequisites() {
    let mut input = exam_morning(4, 80);
    for a in &mut input.candidates[..2] {
        due_on_first(a, 460);
    }
    input.candidates[2].prereqs = vec!["k01".into()];
    let result = build_sprint(&input);
    assert_eq!(result.tasks.len(), 2);
    assert!(
        result
            .tasks
            .iter()
            .any(|a| a.kp_id.as_deref() == Some("k01"))
    );
    assert!(
        result
            .tasks
            .iter()
            .any(|a| a.kp_id.as_deref() == Some("k04"))
    );
    assert!(result.omitted.iter().all(|o| o.reason == "deadline"));
    assert!(result.tasks.iter().all(|a| a.start_minute.is_none()));
    input.candidates.reverse();
    assert_eq!(build_sprint(&input), result);
}

#[test]
fn explicit_starts_reserve_whole_windows_before_floating_work() {
    let mut input = exam_morning(2, 40);
    due_on_first(&mut input.candidates[0], 440);
    let fixed = &mut input.candidates[1].row;
    fixed.day = FIRST.into();
    fixed.start_minute = Some(450);
    let result = build_sprint(&input);
    assert_eq!(result.tasks.len(), 1);
    assert_eq!(result.omitted[0].reason, "deadline");
    input.candidates[0].row.day = FIRST.into();
    input.candidates[0].row.manual = true;
    assert_eq!(build_sprint(&input).conflicts.len(), 1);
    input.candidates[1].row.start_minute = Some(460);
    let fits = build_sprint(&input);
    assert_eq!(fits.tasks.len(), 2);
    assert!(fits.conflicts.is_empty());
    input.candidates[1].row.start_minute = Some(461);
    let late = build_sprint(&input);
    assert_eq!(
        late.conflicts[0].occurrence_keys,
        [input.candidates[1].row.occurrence_key.clone()]
    );
}

#[test]
fn shared_and_manual_work_cannot_both_claim_the_last_twenty_minutes() {
    let mut input = exam_morning(2, 40);
    for a in &mut input.candidates {
        due_on_first(a, 460);
        a.row.day = FIRST.into();
    }
    input.candidates[0].row.manual = true;
    input
        .preserved
        .insert(input.candidates[1].row.occurrence_key.clone());
    let result = build_sprint(&input);
    assert_eq!(result.tasks.len(), 2);
    assert_eq!(result.conflicts.len(), 1);
    assert_eq!(result.conflicts[0].reason, "manual");
}

#[test]
fn staggered_releases_can_share_an_exact_forty_minute_gap() {
    let mut input = exam_morning(2, 40);
    due_on_first(&mut input.candidates[0], 455);
    due_on_first(&mut input.candidates[1], 440);
    let automatic = build_sprint(&input);
    assert_eq!(automatic.tasks.len(), 2);
    for a in &mut input.candidates {
        a.row.manual = true;
        a.row.day = FIRST.into();
    }
    assert!(build_sprint(&input).conflicts.is_empty());
}

#[test]
fn overlapping_fixed_starts_do_not_unlock_either_prerequisite() {
    let mut input = sample(4, 80);
    input.days.insert(SECOND.into(), 40);
    for (i, start) in [440, 455].into_iter().enumerate() {
        input.candidates[i].row.day = FIRST.into();
        input.candidates[i].row.start_minute = Some(start);
        input.candidates[i + 2].prereqs = vec![format!("k0{}", i + 1)];
    }
    let result = build_sprint(&input);
    assert_eq!(result.tasks.len(), 2);
    assert_eq!(result.conflicts.len(), 2);
    assert!(result.omitted.iter().all(|o| o.reason == "prerequisite"));
}

fn shared(course: &str, due: i64, close: i64) -> (Activity, i64) {
    let mut a = item(1);
    a.row.day = FIRST.into();
    a.row.course_id = course.into();
    a.row.occurrence_key = format!("work-{course}");
    due_on_first(&mut a, due);
    (a, close)
}

#[test]
fn shared_implicit_work_must_fit_around_other_courses_fixed_starts() {
    let mut pin = shared("a", 0, 1440);
    pin.0.row.start_minute = Some(1420);
    pin.0.row.manual = true;
    let mut work = vec![pin, shared("b", 1420, 1440), shared("c", 0, 1440)];
    let conflict = shared_window_conflict(FIRST, &work).unwrap();
    assert_eq!(conflict.reason, "overlap");
    assert_eq!(conflict.day, FIRST);
    assert_eq!(conflict.course_id, None);
    assert_eq!(conflict.occurrence_keys, ["work-a", "work-b"]);
    assert_eq!(conflict.shortfall_minutes, 20);
    work[1].0.due_minute = Some(1400);
    assert!(shared_window_conflict(FIRST, &work).is_none());
    work[1].0.due_minute = Some(1410);
    assert_eq!(
        shared_window_conflict(FIRST, &work)
            .unwrap()
            .shortfall_minutes,
        10
    );
}

#[test]
fn simultaneous_releases_share_midnight_and_exam_cutoffs_across_courses() {
    for end in [480, 1440] {
        let mut work = vec![shared("a", end - 20, end), shared("b", end - 20, end)];
        let before = work.clone();
        let conflict = shared_window_conflict(FIRST, &work).unwrap();
        assert_eq!(work, before);
        assert_eq!(conflict.shortfall_minutes, 20);
        assert_eq!(conflict.occurrence_keys, ["work-a", "work-b"]);
        work.reverse();
        assert_eq!(shared_window_conflict(FIRST, &work), Some(conflict));
        work[0].0.due_minute = Some(end - 40);
        assert!(shared_window_conflict(FIRST, &work).is_none());
        work.push(shared("c", end - 20, end));
        let all = shared_window_conflict(FIRST, &work).unwrap();
        assert_eq!(all.shortfall_minutes, 20);
        work[0].0.due_minute = Some(end - 20);
        let all = shared_window_conflict(FIRST, &work).unwrap();
        assert_eq!(all.shortfall_minutes, 40);
        assert_eq!(all.occurrence_keys, ["work-a", "work-b", "work-c"]);
    }
}

#[test]
fn shared_window_ignores_completed_other_days_and_single_course_checks() {
    let mut work = vec![shared("a", 460, 480), shared("b", 460, 480)];
    work[0].0.row.completed = true;
    assert!(shared_window_conflict(FIRST, &work).is_none());
    work[0].0.row.completed = false;
    work[0].0.row.day = SECOND.into();
    assert!(shared_window_conflict(FIRST, &work).is_none());
    work[0].0.row.day = FIRST.into();
    work[0].0.row.course_id = "b".into();
    assert!(shared_window_conflict(FIRST, &work).is_none());
}

#[test]
fn shared_window_keeps_work_contiguous_and_allows_feasible_reordering() {
    let mut pin = shared("a", 0, 480);
    pin.0.row.start_minute = Some(450);
    let mut work = vec![pin, shared("b", 440, 480)];
    let broken = shared_window_conflict(FIRST, &work).unwrap();
    assert_eq!(broken.shortfall_minutes, 10);
    assert_eq!(broken.occurrence_keys, ["work-a", "work-b"]);
    // Earlier deadline alone would put b at 07:40, losing c's only 30-minute slot.
    work[0].0.row.start_minute = Some(460);
    work[1] = shared("b", 440, 500);
    work.push(shared("c", 430, 505));
    work[2].0.row.minutes = 30;
    assert!(shared_window_conflict(FIRST, &work).is_none());
    // Unrelated work crosses the exact-search threshold without changing
    // the feasible c 430..460, a 460..480, b 480..500 assignment.
    work.extend((0..10).map(|i| shared(&format!("other-{i}"), 0, 1440)));
    assert_eq!(shared_window_conflict(FIRST, &work), None);
    work.reverse();
    assert_eq!(shared_window_conflict(FIRST, &work), None);
}

fn shared_chain(pin_start: i64) -> Vec<(Activity, i64)> {
    let mut pin = shared("a", 0, 1440);
    pin.0.row.start_minute = Some(pin_start);
    pin.0.row.manual = true;
    let mut card = shared("b", 500, 540);
    card.0.row.kp_id = Some("k".into());
    card.0.row.occurrence_key = "card".into();
    let mut next = shared("b", 0, 540);
    next.0.row.kp_id = Some("j".into());
    next.0.row.occurrence_key = "next".into();
    next.0.prereqs = vec!["k".into()];
    vec![pin, card, next]
}

#[test]
fn shared_day_cannot_put_follow_up_before_its_late_card() {
    for extra in [0, 13] {
        let mut work = shared_chain(520);
        for idx in 0..extra {
            work.push(shared(&format!("other-{idx}"), 0, 1440));
        }
        let blocked = shared_window_conflict(FIRST, &work).unwrap();
        assert_eq!(blocked.shortfall_minutes, 20);
        assert_eq!(blocked.occurrence_keys, ["card", "next", "work-a"]);
        work.reverse();
        assert_eq!(shared_window_conflict(FIRST, &work), Some(blocked));
        work.last_mut().unwrap().0.row.start_minute = Some(480);
        assert!(shared_window_conflict(FIRST, &work).is_none());
    }
}

#[test]
fn shared_dependencies_use_first_same_course_provider_and_respect_fixed_starts() {
    let mut work = shared_chain(520);
    let mut early = shared("foreign", 0, 540);
    early.0.row.kp_id = Some("k".into());
    work.push(early);
    assert!(shared_window_conflict(FIRST, &work).is_some());
    work[3].0.row.course_id = "b".into();
    assert!(shared_window_conflict(FIRST, &work).is_none());
    work[3].0.row.start_minute = Some(480);
    work[2].0.row.start_minute = Some(460);
    assert!(shared_window_conflict(FIRST, &work).is_some());
    work[3].0.row.start_minute = Some(440);
    assert!(shared_window_conflict(FIRST, &work).is_none());
}

#[test]
fn shared_reordering_still_can_fit_a_dependent_after_an_earlier_provider() {
    let mut work = shared_chain(520);
    let mut early = shared("b", 0, 540);
    early.0.row.occurrence_key = "early".into();
    early.0.row.kp_id = Some("k".into());
    early.0.row.start_minute = Some(460);
    work.push(early);
    assert!(shared_window_conflict(FIRST, &work).is_none());
    work[3].0.row.start_minute = Some(481);
    work[1].0.due_minute = Some(480);
    assert!(shared_window_conflict(FIRST, &work).is_some());
}
