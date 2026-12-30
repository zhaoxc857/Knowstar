use super::*;
fn usage(id: &str) -> CourseUsage {
    CourseUsage {
        course_id: id.into(),
        goal: "pass".into(),
        remaining_days: 1,
        remaining_demand: 240,
        ..Default::default()
    }
}
fn day(total_minutes: i64) -> DayInput {
    DayInput {
        day: "2032-02-29".into(),
        total_minutes,
        ..Default::default()
    }
}
fn row(id: &str, minutes: i64, start_minute: Option<i64>, completed: bool) -> Scheduled {
    Scheduled {
        occurrence_key: id.into(),
        minutes,
        start_minute,
        completed,
        day: if completed {
            "2032-02-28"
        } else {
            "2032-02-29"
        }
        .into(),
        manual: true,
        completed_day: completed.then(|| "2032-02-29".into()),
        ..Default::default()
    }
}
fn mins(a: &DayAllocation) -> Vec<i64> {
    a.allocations.iter().map(|c| c.minutes).collect()
}
fn lock(course: &str, n: i64) -> Allocation {
    Allocation {
        course_id: course.into(),
        locked_minutes: Some(n),
        requested_minutes: None,
    }
}
fn request(course: &str, n: i64) -> Allocation {
    Allocation {
        course_id: course.into(),
        locked_minutes: None,
        requested_minutes: Some(n),
    }
}

#[test]
fn three_subjects_move_thirty_without_double_charging_completed_tasks() {
    let mut d = day(360);
    d.allocations = vec![lock("a", 60), request("b", 180), request("c", 120)];
    let mut us = [usage("b"), usage("a"), usage("c")];
    us[0].rows = vec![row("done", 20, None, true); 2];
    us[1].rows = vec![row("english", 20, None, true)];
    assert_eq!(mins(&allocate_day(&d, &us)), [60, 180, 120]);
    d.allocations[1] = request("b", 150);
    d.allocations[2] = request("c", 150);
    let out = allocate_day(&d, &us);
    assert_eq!(mins(&out), [60, 150, 150]);
    assert_eq!(
        out.allocations
            .iter()
            .map(|x| x.minutes - x.committed_minutes)
            .collect::<Vec<_>>(),
        [40, 130, 150]
    );
    assert!(out.conflicts.is_empty());
    let mut yesterday = d.clone();
    yesterday.day = "2032-02-28".into();
    assert!(
        allocate_day(&yesterday, &us)
            .allocations
            .iter()
            .all(|x| x.committed_minutes == 0)
    );
}
#[test]
fn exact_deficit_for_lock_and_frozen_course() {
    let mut d = day(45);
    d.allocations = vec![lock("a", 60)];
    let mut us = vec![usage("a")];
    let a = allocate_day(&d, &us);
    assert_eq!(a.conflicts.len(), 1);
    assert_eq!(a.conflicts[0].shortfall_minutes, 15);
    d.total_minutes = 95;
    us.push(CourseUsage {
        frozen: Some(50),
        ..usage("z")
    });
    let a = allocate_day(&d, &us);
    assert_eq!(mins(&a), [60, 50]);
    assert!(a.allocations[1].frozen);
    assert_eq!(a.conflicts[0].shortfall_minutes, 15);
}
#[test]
fn fixed_slots_reserve_once_and_report_overlap_and_course_floor() {
    let mut d = day(120);
    d.allocations = vec![lock("a", 60)];
    let mut us = [usage("a"), usage("b")];
    us[0].rows = vec![
        row("done", 20, None, true),
        row("manual", 55, Some(480), false),
        row("manual", 55, Some(480), false),
    ];
    us[1].rows.push(row("other", 20, Some(530), false));
    let a = allocate_day(&d, &us);
    assert_eq!(a.allocations.len(), 2);
    assert_eq!(a.allocations[0].committed_minutes, 75);
    assert_eq!(
        a.conflicts
            .iter()
            .find(|c| c.reason == "manual")
            .unwrap()
            .shortfall_minutes,
        15
    );
    let overlap = a.conflicts.iter().find(|c| c.reason == "overlap").unwrap();
    assert_eq!(overlap.shortfall_minutes, 5);
    assert_eq!(overlap.occurrence_keys, ["manual", "other"]);
    us[0].rows = vec![row("manual", 50, Some(480), false)];
    assert!(allocate_day(&d, &us).conflicts.is_empty());
}
#[test]
fn weights_largest_remainders_and_demand_caps() {
    let mut us = [usage("c"), usage("a"), usage("b")];
    assert_eq!(mins(&allocate_day(&day(5), &us)), [2, 2, 1]);
    us[1].remaining_demand = 1;
    assert_eq!(mins(&allocate_day(&day(14), &us)), [1, 7, 6]);
    us[1].remaining_demand = 240;
    us[1].remaining_days = 3;
    us[1].weak_ratio = 0.5;
    us[2].remaining_days = 2;
    us[2].goal = "highScore".into();
    us[0].remaining_days = 2;
    us[0].weak_ratio = 1.;
    us[0].goal = "coverage".into();
    assert_eq!(mins(&allocate_day(&day(22), &us)), [5, 6, 11]);
    for course in &mut us {
        course.remaining_demand = 0;
    }
    assert_eq!(allocate_day(&day(90), &us).unallocated_minutes, 90);
}
#[test]
fn excessive_requested_minutes_and_triple_intersection_are_explicit() {
    let mut d = day(360);
    d.allocations = vec![request("a", 100)];
    let mut u = usage("a");
    u.remaining_demand = 20;
    u.rows = vec![
        row("x", 25, Some(480), false),
        row("y", 15, Some(495), false),
        row("z", 25, Some(500), false),
    ];
    let a = allocate_day(&d, &[u]);
    assert_eq!(
        a.conflicts
            .iter()
            .find(|c| c.reason == "manual")
            .unwrap()
            .shortfall_minutes,
        15
    );
    assert_eq!(
        a.conflicts
            .iter()
            .find(|c| c.reason == "overlap")
            .unwrap()
            .shortfall_minutes,
        20
    );
}
