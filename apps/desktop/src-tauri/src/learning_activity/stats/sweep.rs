#[derive(Clone, Copy)]
pub(super) struct Span<'a> {
    pub id: &'a str,
    pub start: i64,
    pub end: i64,
    pub manual: bool,
    pub focus: bool,
    pub classified: bool,
}

/// Sweep *all* courses before applying a course filter. Every elementary
/// interval has one owner, so day, course and per-record totals agree.
pub(super) fn allocate(spans: &[Span<'_>], mut visit: impl FnMut(usize, i64, i64)) {
    use std::{cmp::Reverse, collections::BTreeSet};

    let mut edges = Vec::with_capacity(spans.len() * 2);
    for (i, s) in spans.iter().enumerate().filter(|(_, s)| s.start < s.end) {
        edges.push((s.start, true, i));
        edges.push((s.end, false, i));
    }
    edges.sort_unstable();

    let mut active = BTreeSet::new();
    let mut last = 0;
    for (time, entering, i) in edges {
        if time > last
            && let Some(&(_, _, _, _, _, owner)) = active.first()
        {
            visit(owner, last, time);
        }
        // Automatic time wins over manual time. Prefer foreground to the
        // timer, then explicit courses, most recent context, and stable ID.
        let s = spans[i];
        let key = (s.manual, s.focus, !s.classified, Reverse(s.start), s.id, i);
        if entering {
            active.insert(key);
        } else {
            active.remove(&key);
        }
        last = time;
    }
}

pub(super) fn duration_level(ms: i64) -> i64 {
    match ms {
        ..=0 => 0,
        1..=900_000 => 1,
        900_001..=3_600_000 => 2,
        3_600_001..=7_200_000 => 3,
        _ => 4,
    }
}

pub(super) fn activity_level(count: i64) -> i64 {
    match count {
        ..=0 => 0,
        1..=2 => 1,
        3..=5 => 2,
        6..=9 => 3,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(id: &str, start: i64, end: i64) -> Span<'_> {
        Span {
            id,
            start,
            end,
            manual: false,
            focus: false,
            classified: true,
        }
    }

    fn totals<const N: usize>(spans: &[Span<'_>; N]) -> [i64; N] {
        let mut result = [0; N];
        allocate(spans, |index, start, end| {
            assert!(start < end);
            assert!(start >= spans[index].start && end <= spans[index].end);
            result[index] += end - start;
        });
        result
    }

    #[test]
    fn reader_focus_note_union_is_fifty_minutes() {
        let spans = [
            span("read", 0, 40),
            Span {
                focus: true,
                classified: false,
                ..span("focus", 10, 35)
            },
            span("note", 30, 50),
        ];
        assert_eq!(totals(&spans), [30, 0, 20]);
    }

    #[test]
    fn manual_contributes_only_uncovered_time_and_touching_courses_do_not_overlap() {
        let spans = [
            span("auto", 480, 520),
            Span {
                manual: true,
                ..span("manual", 510, 540)
            },
            span("other", 540, 560),
        ];
        assert_eq!(totals(&spans), [40, 20, 20]);
    }

    #[test]
    fn foreground_priority_and_tie_break_are_independent_of_input_order() {
        let spans = [
            Span {
                classified: false,
                ..span("unknown", 0, 2000)
            },
            span("b", 200, 1400),
            span("a", 200, 1000),
            span("bad", 700, 100),
        ];
        assert_eq!(totals(&spans), [800, 400, 800, 0]);
        assert_eq!(
            totals(&[spans[3], spans[2], spans[0], spans[1]]),
            [0, 800, 800, 400]
        );
    }

    #[test]
    fn color_levels_have_fixed_inclusive_upper_bounds() {
        assert_eq!(
            [0, 1, 900, 901, 3600, 3601, 7200, 7201].map(|s| duration_level(s * 1000)),
            [0, 1, 1, 2, 2, 3, 3, 4]
        );
        assert_eq!(
            [0, 1, 2, 3, 5, 6, 9, 10].map(activity_level),
            [0, 1, 1, 2, 2, 3, 3, 4]
        );
    }
}
