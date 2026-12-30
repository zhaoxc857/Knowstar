use super::render::Renderer;
use serde_json::Value;
use std::fmt::Write;

// Pandoc 1.22+ table shape. Row/column spans and nested tables need a different
// layout. Reject unsupported structures rather than silently shifting values.
fn row_text(render: &Renderer<'_>, row: &Value, width: usize, depth: usize) -> Option<Vec<String>> {
    let cells = row[1].as_array()?;
    if cells.len() != width {
        return None;
    }
    cells
        .iter()
        .map(|cell| {
            if cell[2] != 1 || cell[3] != 1 || cell[4].as_array()?.iter().any(|c| c["t"] == "Table")
            {
                return None;
            }
            let text = render.blocks(&cell[4], depth + 1)?;
            Some(text.trim().trim_end_matches("\\par").to_string())
        })
        .collect()
}

fn line(out: &mut String, row: &[String], head: bool) {
    for (i, s) in row.iter().enumerate() {
        if i > 0 {
            out.push_str(" & ");
        }
        if head {
            out.push_str(r"\bfseries\color{ksblue} ");
        }
        // xeCJK can absorb the space between a Chinese label and a formula.
        // Insert a break only inside the cell, never before its first token.
        out.push_str(&s.replace(r" \KSmath{", r" \allowbreak\KSmath{"));
    }
    out.push_str(" \\\\\n");
}

pub(super) fn longtable(render: &Renderer<'_>, c: &Value, depth: usize) -> Option<String> {
    let count = c[2].as_array()?.len();
    if !(1..=16).contains(&count) {
        return None;
    }
    let rows = |v: &Value| {
        v.as_array()?
            .iter()
            .map(|r| row_text(render, r, count, depth))
            .collect::<Option<Vec<_>>>()
    };
    let header = rows(&c[3][1])?;
    let mut body = Vec::new();
    for part in c[4].as_array()? {
        body.extend(rows(&part[2])?);
        body.extend(rows(&part[3])?);
    }
    body.extend(rows(&c[5][1])?);
    let mut widths = vec![3.; count];
    for row in header.iter().chain(&body) {
        for (i, cell) in row.iter().enumerate() {
            let len = cell
                .chars()
                .map(|ch| if ch.is_ascii() { 1 } else { 2 })
                .sum::<u32>();
            widths[i] = f64::max(widths[i], f64::from(len.min(120)).sqrt());
        }
    }
    let total = widths.iter().sum::<f64>();
    let caption = render.blocks(&c[1][1], depth + 1)?;
    let size = if count > 12 {
        r"\footnotesize\setlength{\tabcolsep}{2pt}"
    } else {
        r"\small\setlength{\tabcolsep}{3pt}"
    };
    let mut out = format!("{caption}\\begingroup{size}\\begin{{longtable}}{{");
    for width in widths {
        write!(
            out,
            ">{{\\raggedright\\arraybackslash}}p{{\\dimexpr{:.5}\\linewidth-2\\tabcolsep\\relax}}",
            width / total
        )
        .ok()?;
    }
    out.push_str("}\n\\toprule\n");
    for row in &header {
        line(&mut out, row, true);
    }
    if !header.is_empty() {
        out.push_str("\\midrule\n\\endhead\n");
    }
    for row in &body {
        line(&mut out, row, false);
    }
    out.push_str("\\bottomrule\n\\end{longtable}\\endgroup\n");
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::line;

    #[test]
    fn chinese_table_labels_wrap_without_adding_a_blank_line_to_math_cells() {
        let mut row = String::new();
        line(
            &mut row,
            &[r"\KSmath{>}".into(), r"输出 \KSmath{(A>B,A<B,A=B)}".into()],
            true,
        );
        assert!(row.contains(r"输出 \allowbreak\KSmath{(A>B,A<B,A=B)}"));
        assert!(row.starts_with(r"\bfseries\color{ksblue} \KSmath{>}"));
        assert_eq!(row.matches(r"\allowbreak").count(), 1);
    }
}
