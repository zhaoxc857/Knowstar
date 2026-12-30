//! Serialize Pandoc's data tree with a fixed preamble. No raw source, custom
//! attributes, URLs, or stylesheet commands are forwarded to XeLaTeX.
use super::{
    math::{escape, permitted},
    table,
};
use serde_json::Value;
use std::{collections::HashMap, fmt::Write, sync::LazyLock};

const TEMPLATE: &str = include_str!("../../../assets/latex/knowstar.tex");

// Only short, flat state labels may wrap at an arrow. Keep nested notation
// and unbounded terms inside the normal width-limited math box.
static STATE_SEQUENCE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(
        r"(?x) ^[a-zA-Z0-9]{1,8}
        (?: \s* (?: \\(?:to|gets|rightarrow|leftarrow|Rightarrow|leftrightarrow) | [→←⇒↔] )
            \s* [a-zA-Z0-9]{1,8} ){3,}$",
    )
    .unwrap()
});

pub(super) struct Renderer<'a> {
    images: &'a HashMap<String, String>,
}

pub(super) fn book(doc: &Value, title: &str, images: &HashMap<String, String>) -> Option<String> {
    let running = title.chars().take(23).collect::<String>();
    let render = Renderer { images };
    let body = render.blocks(&doc["blocks"], 0)?;
    if body.trim().is_empty() {
        return None;
    }
    Some(format!(
        "{TEMPLATE}\n\\newcommand{{\\KSrunning}}{{{}}}\n\\begin{{document}}\\color{{ksink}}\n\\KStitle{{{}}}\n{body}\n\\end{{document}}\n",
        escape(&running),
        escape(title)
    ))
}

fn class(attr: &Value, name: &str) -> bool {
    attr[1]
        .as_array()
        .is_some_and(|v| v.iter().any(|v| v == name))
}

fn is_simple_exercise(attr: &Value, children: &Value) -> bool {
    fn simple_paragraph(n: &Value) -> bool {
        matches!(n["t"].as_str(), Some("Para" | "Plain"))
    }
    (class(attr, "ks-prompt") || class(attr, "ks-exercise"))
        && children.as_array().is_some_and(|nodes| {
            nodes.iter().all(|n| {
                simple_paragraph(n)
                    || (n["t"] == "BulletList"
                        && n["c"].as_array().is_some_and(|items| {
                            items.iter().all(|item| {
                                item.as_array()
                                    .is_some_and(|row| row.iter().all(simple_paragraph))
                            })
                        }))
            })
        })
}

// Bookmarks are plain PDF strings. Read visible labels from already validated
// inlines, never from attributes, link destinations, notes or rendered TeX.
fn outline_title(nodes: &Value) -> String {
    fn collect(nodes: &Value, out: &mut String) {
        for node in nodes.as_array().into_iter().flatten() {
            let c = &node["c"];
            match node["t"].as_str().unwrap_or_default() {
                "Str" => out.push_str(c.as_str().unwrap_or_default()),
                "Space" | "SoftBreak" | "LineBreak" => out.push(' '),
                "Link" | "Span" | "Quoted" => collect(&c[1], out),
                "Strong" | "Emph" | "Underline" | "SmallCaps" | "Superscript" | "Subscript"
                | "Strikeout" => collect(c, out),
                "Code" | "Math" => out.push_str(c[1].as_str().unwrap_or_default()),
                _ => {}
            }
        }
    }
    let mut plain = String::new();
    collect(nodes, &mut plain);
    let mut title = String::new();
    for ch in plain.trim().chars().filter(|c| !c.is_control()).take(160) {
        if r"\&$%#_{}^~".contains(ch) {
            title.push_str(&escape(ch.encode_utf8(&mut [0; 4])));
        } else {
            title.push(ch);
        }
    }
    title
}

fn citation(s: &str) -> Option<u32> {
    let id = s.strip_prefix("ks_ref")?;
    if !id.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    id.parse().ok()
}

fn code_line(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        match ch {
            ' ' => out.push_str(r"\ "),
            '\t' => out.push_str(r"\ \ \ \ "),
            _ => out.push_str(&escape(ch.encode_utf8(&mut [0; 4]))),
        }
        if i % 12 == 11 || " /.,_()".contains(ch) {
            out.push_str(r"\allowbreak{}");
        }
    }
    out
}

impl Renderer<'_> {
    pub(super) fn inlines(&self, nodes: &Value, depth: usize) -> Option<String> {
        if depth > 48 {
            return None;
        }
        let mut s = String::new();
        for node in nodes.as_array()? {
            let c = &node["c"];
            let inner = |x| self.inlines(x, depth + 1);
            match node["t"].as_str()? {
                "Str" => s.push_str(&super::math::study_text(c.as_str()?)),
                "Space" | "SoftBreak" => s.push(' '),
                "LineBreak" => s.push_str("\\hfill\\break{}\n"),
                "Strong" => write!(s, "\\textbf{{{}}}", inner(c)?).ok()?,
                "Emph" => write!(s, "\\emph{{{}}}", inner(c)?).ok()?,
                "Underline" => write!(s, "\\underline{{{}}}", inner(c)?).ok()?,
                "SmallCaps" => write!(s, "\\textsc{{{}}}", inner(c)?).ok()?,
                "Superscript" => write!(s, "\\textsuperscript{{{}}}", inner(c)?).ok()?,
                "Subscript" => write!(s, "\\textsubscript{{{}}}", inner(c)?).ok()?,
                "Strikeout" => write!(s, "\\sout{{{}}}", inner(c)?).ok()?,
                "Code" => write!(s, "\\texttt{{{}}}", code_line(c[1].as_str()?)).ok()?,
                "Quoted" => {
                    let (l, r) = if c[0]["t"] == "SingleQuote" {
                        ('‘', '’')
                    } else {
                        ('“', '”')
                    };
                    write!(s, "{l}{}{r}", inner(&c[1])?).ok()?;
                }
                "Math" => {
                    let expr = c[1].as_str()?.trim();
                    if !permitted(expr) || expr.contains(r"\sqrt[]") || expr.contains(r"\frac{}") {
                        return None;
                    }
                    let expr = super::math::scoped_colors(expr);
                    let cmd = match c[0]["t"].as_str()? {
                        "InlineMath" if STATE_SEQUENCE.is_match(&expr) => "KSsequence",
                        "InlineMath" => "KSmath",
                        "DisplayMath" => "KSdisplay",
                        _ => return None,
                    };
                    write!(s, "\\{cmd}{{{expr}}}").ok()?;
                }
                "Span" => {
                    let label = inner(&c[1])?;
                    if let Some(id) = c[0][0].as_str().and_then(citation) {
                        write!(s, "\\hypertarget{{ksref{id}}}{{}}{label}").ok()?;
                    } else {
                        s.push_str(&label);
                    }
                }
                "Link" => {
                    let label = inner(&c[1])?;
                    if let Some(id) = c[2][0].as_str()?.strip_prefix('#').and_then(citation) {
                        write!(s, "\\hyperlink{{ksref{id}}}{{{label}}}").ok()?;
                    } else {
                        s.push_str(&label);
                    }
                }
                "Image" => {
                    let key = c[2][0].as_str()?;
                    // The map is constructed only from successfully staged input assets.
                    let file = self.images.get(key)?;
                    let (stem, ext) = file.split_once('.')?;
                    if !matches!(ext, "png" | "jpg")
                        || !stem
                            .strip_prefix("fig")?
                            .bytes()
                            .all(|b| b.is_ascii_digit())
                    {
                        return None;
                    }
                    write!(s, "\\KSimg{{{file}}}").ok()?;
                }
                "Note" => write!(s, "\\footnote{{{}}}", self.blocks(c, depth + 1)?.trim()).ok()?,
                _ => return None,
            }
        }
        Some(s)
    }

    pub(super) fn blocks(&self, nodes: &Value, depth: usize) -> Option<String> {
        if depth > 40 {
            return None;
        }
        let mut s = String::new();
        for node in nodes.as_array()? {
            let kind = node["t"].as_str()?;
            let c = &node["c"];
            match kind {
                "Plain" | "Para" => {
                    let text = self.inlines(c, 0)?;
                    if c.as_array()?.len() == 1 && c[0]["t"] == "Image" {
                        writeln!(s, "\\par{{\\centering {text}\\par}}").ok()?;
                    } else {
                        writeln!(s, "{text}\\par").ok()?;
                    }
                }
                "Header" => {
                    let level = c[0].as_u64()?.clamp(1, 6);
                    let title = self.inlines(&c[2], 0)?;
                    if class(&c[1], "ks-answer-key") {
                        s.push_str("\\clearpage\n");
                    }
                    let outline = outline_title(&c[2]);
                    writeln!(s, "\\KSheading{{{level}}}{{{title}}}{{{outline}}}").ok()?;
                }
                "Div" | "BlockQuote" => {
                    let (env, child) = if kind == "BlockQuote" {
                        ("KSnote", c)
                    } else if class(&c[0], "ks-source") {
                        ("KSsource", &c[1])
                    } else if is_simple_exercise(&c[0], &c[1]) {
                        ("KSexercise", &c[1])
                    } else if class(&c[0], "ks-extended")
                        || c[0][2]
                            .as_array()?
                            .iter()
                            .any(|pair| pair[0] == "custom-style")
                    {
                        ("KSnote", &c[1])
                    } else {
                        ("", &c[1])
                    };
                    if !env.is_empty() {
                        writeln!(s, "\\begin{{{env}}}").ok()?;
                    }
                    s.push_str(&self.blocks(child, depth + 1)?);
                    if !env.is_empty() {
                        writeln!(s, "\\end{{{env}}}").ok()?;
                    }
                }
                "OrderedList" | "BulletList" => {
                    let ordered = kind == "OrderedList";
                    let env = if ordered { "enumerate" } else { "itemize" };
                    let rows = if ordered { &c[1] } else { c };
                    let start = if ordered {
                        c[0][0].as_u64()?.min(999999)
                    } else {
                        1
                    };
                    write!(s, "\\begin{{{env}}}").ok()?;
                    if ordered && start != 1 {
                        write!(s, "[start={start}]").ok()?;
                    }
                    s.push('\n');
                    for row in rows.as_array()? {
                        write!(s, "\\KSitem {}", self.blocks(row, depth + 1)?).ok()?;
                    }
                    writeln!(s, "\\end{{{env}}}").ok()?;
                }
                "CodeBlock" => {
                    s.push_str("\\begin{KScode}\n");
                    for line in c[1].as_str()?.lines() {
                        writeln!(s, "\\strut {}\\par", code_line(line)).ok()?;
                    }
                    s.push_str("\\end{KScode}\n");
                }
                "HorizontalRule" => s.push_str("\\KSrule\n"),
                "LineBlock" => {
                    for line in c.as_array()? {
                        writeln!(s, "{}\\par", self.inlines(line, 0)?).ok()?;
                    }
                }
                "Table" => s.push_str(&table::longtable(self, c, depth)?),
                "Null" => {}
                _ => return None,
            }
        }
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn render(inline: Value) -> Option<String> {
        let doc = json!({"blocks":[{"t":"Para","c":inline}]});
        book(&doc, r"标题 %_\input{read-me}", &HashMap::new())
    }

    #[test]
    fn heading_bookmarks_keep_readable_labels_and_never_use_raw_commands_or_urls() {
        let doc = json!({"blocks":[{"t":"Header","c":[2, ["raw",[],[]], [
            {"t":"Strong","c":[{"t":"Str","c":"片选与 50%"}]},
            {"t":"Space"},
            {"t":"Link","c":[["",[],[]],[{"t":"Str","c":"A & B"}],["https://example.invalid",""]]},
            {"t":"Space"},{"t":"Math","c":[{"t":"InlineMath"},"Q_3"]},
            {"t":"Space"},{"t":"Str","c":r"\input{oops}"}
        ]]}]});
        let tex = book(&doc, "Study", &HashMap::new()).unwrap();
        let heading = tex
            .lines()
            .find(|l| l.starts_with(r"\KSheading{2}"))
            .unwrap();
        assert!(heading.ends_with(r"{片选与 50\% A \& B Q\_3 \textbackslash{}input\{oops\}}"));
        assert!(heading.contains(r"\KSmath{Q_3}"));
        assert!(!tex.contains(r"\input{oops}") && !tex.contains("example.invalid"));
    }

    #[test]
    fn keeps_answered_and_unanswered_exercises_together_without_boxing_long_tables() {
        for tag in ["ks-prompt", "ks-exercise"] {
            let doc = json!({"blocks":[{"t":"Div","c":[["",[tag],[]],[
                {"t":"Para","c":[{"t":"Str","c":"Question"}]},
                {"t":"BulletList","c":[[{"t":"Plain","c":[{"t":"Str","c":"A"}]}]]}
            ]]}]});
            let tex = book(&doc, "Practice", &HashMap::new()).unwrap();
            assert!(tex.contains(r"\begin{KSexercise}"));
            assert!(tex.contains(r"\end{KSexercise}"));
        }
        let doc = json!({"blocks":[{"t":"Div","c":[["",["ks-exercise"],[]],[
            {"t":"CodeBlock","c":[["",[],[]],"long\ncode"]}
        ]]}]});
        let tex = book(&doc, "Code", &HashMap::new()).unwrap();
        assert!(!tex.contains(r"\begin{KSexercise}"));
        assert!(tex.contains(r"\begin{KScode}"));
    }

    #[test]
    fn typesets_bare_ratings_combined_scripts_and_unicode_outside_code() {
        let tex = render(json!([
            {"t":"Str","c":r"I_OHmax＝−0.5，x_i^2、Q_{n+1}、G₁、10⁻³、U/\overline{D}。"},
            {"t":"Code","c":[["",[],[]],"I_OHmax"]},
            {"t":"Str","c":"a_var V_CC.png x_axis file/Q_A X_INTmaximum"}
        ]))
        .unwrap();
        assert!(tex.contains(r"\KSmath{I_{OHmax}}"));
        assert!(tex.contains(r"\KSmath{x_{i}^{2}}"));
        assert!(tex.contains(r"\KSmath{Q_{n+1}}"));
        assert!(tex.contains(r"G\textsubscript{1}"));
        assert!(tex.contains(r"10\textsuperscript{\ensuremath{-}3}"));
        assert!(tex.contains(r"U/\KSmath{\overline{D}}"));
        assert!(tex.contains(r"I\_"));
        assert!(!tex.contains(r"\KSmath{V_{CC}}"));
        assert!(!tex.contains(r"\KSmath{Q_{A}}"));
        assert!(!tex.contains(r"\KSmath{x_{a}}"));
        assert!(!tex.contains(r"\KSmath{X_{INTmax}}"));
    }

    #[test]
    fn typeset_source_fractions_and_adjacent_logic_without_enabling_raw_tex() {
        let text=render(json!([
            {"t":"Str","c":r"N_{OH}=\lvert\frac{I_{OHmax}}{I_{IHmax}}\rvert=\frac{400μA}{20μA}=20。"},
            {"t":"Str","c":r"CLK_{A}，P_{3}P_{4}，A\overline{B}，\overline{\overline{D}}Q^{n}，170m^{2}"},
            {"t":"Str","c":r"\frac{\input{a.tex}}{Q} \overline{\end{document}} .\CLK_{A}.png doc_{abc} page/A_{B}"},
            {"t":"Str","c":r"\frac{x}{ \overline{Q input_^ foo_bar"}
        ])).unwrap();
        for formula in [
            r"\lvert\frac{I_{OHmax}}{I_{IHmax}}\rvert",
            r"\frac{400μA}{20μA}",
            r"CLK_{A}",
            r"P_{3}P_{4}",
            r"A\overline{B}",
            r"\overline{\overline{D}}Q^{n}",
            r"170m^{2}",
        ] {
            assert!(
                text.contains(&format!("\\KSmath{{{formula}}}")),
                "{formula} not typeset"
            );
        }
        assert!(!text.contains(r"\input{"));
        assert_eq!(text.matches(r"\end{document}").count(), 1);
        assert!(!text.contains(r"\KSmath{doc_"));
        assert!(!text.contains(r"\KSmath{A_{B}}"));
        assert!(!text.contains(r"\KSmath{\frac{x}"));
    }

    #[test]
    fn limits_bcd_digit_colors_to_each_group() {
        let tex = render(json!([
            {"t":"Math","c":[{"t":"InlineMath"},r"(\color{red}{5}\color{blue}{3})_{10}"]}
        ]))
        .unwrap();
        assert!(tex.contains(r"(\textcolor{red}{5}\textcolor{blue}{3})_{10}"));
    }

    #[test]
    fn preserves_a_highlighted_bit_in_its_own_group() {
        let tex = render(json!([
            {"t":"Math","c":[{"t":"InlineMath"},r"00{\color{red}1}00000"]}
        ]))
        .unwrap();
        assert!(tex.contains(r"00{\color{red}1}00000"));
    }

    #[test]
    fn only_validated_math_and_numeric_internal_anchors_survive() {
        let tex = render(json!([
            {"t":"Str","c":r"50% \end{document} #1"},
            {"t":"Math","c":[{"t":"InlineMath"},r"V_{CC}^2"]},
            {"t":"Math","c":[{"t":"DisplayMath"},r"\frac{I_{OH}}{3I_{IH}}"]},
            {"t":"Link","c":[["",[],[]],[{"t":"Str","c":"[p.1]"}],["#ks_ref17",""]]},
            {"t":"Link","c":[["",[],[]],[{"t":"Str","c":"label"}],["https://example.invalid",""]]},
            {"t":"Span","c":[["ks_ref17",[],[]],[{"t":"Str","c":"source"}]]}
        ]))
        .unwrap();
        assert!(tex.contains(r"\KSmath{V_{CC}^2}"));
        assert!(tex.contains(r"\KSdisplay{\frac{I_{OH}}{3I_{IH}}}"));
        assert!(tex.contains(r"\hyperlink{ksref17}{[p.1]}"));
        assert!(tex.contains(r"\hypertarget{ksref17}"));
        assert!(tex.contains(r"50\% \textbackslash{}end\{document\} \#1"));
        assert_eq!(tex.matches(r"\end{document}").count(), 1);
        assert!(!tex.contains(r"\input{read-me}"));
        assert!(!tex.contains("example.invalid"));
    }

    #[test]
    fn keeps_the_enable_column_and_all_active_low_outputs_in_wide_truth_tables() {
        let cell = |value: &str| {
            json!([["",[],[]], {"t":"AlignDefault"}, 1, 1,
            [{"t":"Plain","c":[{"t":"Math","c":[{"t":"InlineMath"},value]}]}]])
        };
        let mut cells = vec![cell(r"\overline{ST}")];
        for i in 0..8 {
            cells.push(cell(&format!(r"\overline{{I}}_{i}")));
        }
        for pin in [
            r"\overline{Y_2}",
            r"\overline{Y_1}",
            r"\overline{Y_0}",
            r"\overline{Y_{EX}}",
            "Y_S",
        ] {
            cells.push(cell(pin));
        }
        let doc = json!({"blocks":[{"t":"Table","c":[["",[],[]], [null,[]],
            vec![json!([{"t":"AlignDefault"},{"t":"ColWidthDefault"}]); cells.len()],
            [["",[],[]],[[["",[],[]],cells]]], [], [["",[],[]],[]]
        ]}]});
        let tex = book(&doc, "Encoder", &HashMap::new()).unwrap();
        let (_, body) = tex.split_once(r"\begin{document}").unwrap();
        assert_eq!(body.matches(r"\KSmath{").count(), 14);
        assert!(tex.contains(r"\KSmath{\overline{Y_{EX}}}"));
        assert!(tex.contains(r"\KSmath{Y_S}"));
    }

    #[test]
    fn no_raw_tex_external_image_or_unknown_payload_is_compiled() {
        for node in [
            json!({"t":"RawInline","c":["tex",r"\input{chapter}"]}),
            json!({"t":"Math","c":[{"t":"InlineMath"},r"\input{chapter}"]}),
            json!({"t":"Math","c":[{"t":"DisplayMath"},r"\sqrt[]{x}"]}),
            json!({"t":"Image","c":[["",[],[]],[],["../../private.png",""]]}),
            json!({"t":"Unhandled","c":"unseen course section"}),
        ] {
            assert!(render(json!([node])).is_none());
        }
    }
}
