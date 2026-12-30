//! Only a vocabulary of mathematical notation may reach the TeX interpreter.
//! Everything else is printed as escaped source. Never pass a Markdown raw block,
//! user preamble, environment name or filename through to the compiler.
use std::{collections::HashSet, sync::LazyLock};

static COMMANDS: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    "frac dfrac tfrac cfrac binom dbinom tbinom sqrt root of surd boxed
     text textrm textnormal textsf textbf textit texttt textup mbox
     mathrm mathcal mathbb mathbbm mathbf mathsf mathtt mathit mathscr mathfrak
     boldsymbol bm symbf symcal symbb symrm mathnormal operatorname
     displaystyle textstyle scriptstyle scriptscriptstyle limits nolimits substack
     left right middle big Big bigg Bigg bigl bigr bigm Bigl Bigr Bigm biggl biggr
     Biggl Biggr biggm Biggm lvert rvert vert lVert rVert Vert lceil rceil lfloor
     rfloor lbrace rbrace langle rangle lbrack rbrack backslash
     quad qquad enspace thinspace negthinspace ldots cdots dots vdots ddots dotsc
     overline underline bar hat widehat vec dot ddot dddot tilde widetilde
     check breve acute grave mathring overbrace underbrace overset underset stackrel
     overrightarrow overleftarrow overleftrightarrow underrightarrow underleftarrow
     alpha beta gamma delta epsilon varepsilon zeta eta theta vartheta iota kappa
     varkappa lambda mu nu xi omicron pi varpi rho varrho sigma varsigma tau
     upsilon phi varphi chi psi omega Gamma Delta Theta Lambda Xi Pi Sigma Upsilon
     Phi Psi Omega Alpha Beta Epsilon Zeta Eta Iota Kappa Mu Nu Omicron Rho Tau Chi
     sum prod coprod int iint iiint oint oiint iiint bigcup bigcap bigsqcup
     bigwedge bigvee bigotimes bigoplus bigodot biguplus
     sin cos tan cot sec csc arcsin arccos arctan sinh cosh tanh coth
     exp log ln lg lim min max sup inf arg limsup liminf det dim ker hom gcd
     deg Pr mod bmod pmod pod
     times div cdot cdotp ldotp colon pm mp ast star circ bullet odot oplus otimes
     ominus oslash bigcirc boxplus boxtimes triangle triangledown diamond square Box angle
     cap cup uplus setminus smallsetminus sqcap sqcup wedge vee land lor neg lnot
     le leq leqslant ge geq geqslant lt gt neq ne approx simeq sim cong asymp
     equiv not propto doteq coloneqq ll gg lesssim gtrsim prec succ preceq succeq
     in notin ni subset subseteq subsetneq supset supseteq supsetneq perp parallel
     mid nmid models vdash dashv iff implies impliedby therefore because
     to gets rightarrow longrightarrow Rightarrow Longrightarrow leftarrow
     Leftarrow Longleftarrow longleftarrow leftrightarrow Leftrightarrow
     Longleftrightarrow longleftrightarrow mapsto longmapsto hookrightarrow
     uparrow downarrow Uparrow Downarrow updownarrow rightleftharpoons
     nearrow searrow nwarrow swarrow xrightarrow xleftarrow
     partial infty emptyset varnothing forall exists nexists nabla ell hbar
     Re Im top bot aleph imath jmath prime dagger ddagger flat sharp circledast
     hline cr mathbin mathrel mathop mathord mathopen mathclose phantom vphantom hphantom
     degree"
        .split_ascii_whitespace()
        .collect()
});

fn group(s: &str) -> Option<(&str, &str)> {
    s.strip_prefix('{')?.split_once('}')
}

// Allow the spacing hints found in long division, never general TeX column
// programs. Bound the column count before accepting a partial horizontal rule.
fn array_columns(spec: &str) -> Option<usize> {
    if spec.len() > 64 {
        return None;
    }
    let mut rest = spec;
    let mut columns = 0;
    while !rest.is_empty() {
        match rest.as_bytes()[0] {
            b'l' | b'c' | b'r' => {
                columns += 1;
                rest = &rest[1..];
            }
            b'|' | b' ' => rest = &rest[1..],
            b'@' => {
                let (spacing, next) = group(&rest[1..])?;
                if !matches!(spacing, "" | r"\quad" | r"\qquad") {
                    return None;
                }
                rest = next;
            }
            _ => return None,
        }
    }
    (columns > 0).then_some(columns)
}

fn partial_rule(tail: &str, columns: usize) -> Option<&str> {
    let (range, rest) = group(tail)?;
    let (start, end) = range.split_once('-')?;
    let index = |s: &str| {
        if s.len() > 2 || !s.bytes().all(|c| c.is_ascii_digit()) || s.starts_with('0') {
            return None;
        }
        s.parse::<usize>().ok()
    };
    let (start, end) = (index(start)?, index(end)?);
    (start <= end && end <= columns).then_some(rest)
}

fn environment(s: &str, opening: bool) -> Option<(&str, &str, usize)> {
    let mut columns = 0;
    let (env, mut tail) = group(s)?;
    match env {
        "aligned" | "gathered" | "cases" | "matrix" | "pmatrix" | "bmatrix" | "Bmatrix"
        | "vmatrix" | "Vmatrix" | "smallmatrix" => {}
        "array" => {
            if opening {
                let (spec, rest) = argument(tail)?;
                columns = array_columns(&spec[1..spec.len() - 1])?;
                tail = rest;
            }
        }
        _ => return None,
    }
    Some((env, tail, columns))
}

pub(in crate::export) fn permitted(s: &str) -> bool {
    if s.is_empty() || s.len() > 16 * 1024 || s.contains("^^") {
        return false;
    }
    let mut tail = s;
    let mut groups = 0usize;
    let mut envs = Vec::new();
    while let Some(ch) = tail.chars().next() {
        tail = &tail[ch.len_utf8()..];
        match ch {
            '{' => {
                groups += 1;
                if groups > 64 {
                    return false;
                }
            }
            '}' => {
                if groups == 0 {
                    return false;
                }
                groups -= 1;
            }
            '\\' => {
                let n = tail.bytes().take_while(u8::is_ascii_alphabetic).count();
                if n == 0 {
                    let Some(symbol) = tail.chars().next() else {
                        return false;
                    };
                    if !r"\, ;:!%{}_#$&|/<>".contains(symbol) {
                        return false;
                    }
                    tail = &tail[1..];
                    continue;
                }
                let cmd = &tail[..n];
                tail = &tail[n..];
                if matches!(cmd, "begin" | "end") {
                    let Some((name, rest, columns)) = environment(tail, cmd == "begin") else {
                        return false;
                    };
                    tail = rest;
                    if cmd == "begin" {
                        if envs.len() >= 12 {
                            return false;
                        }
                        envs.push((name, groups, columns));
                    } else if envs.pop().map(|(env, depth, _)| (env, depth)) != Some((name, groups))
                    {
                        return false;
                    }
                } else if matches!(cmd, "color" | "textcolor") {
                    // OCR often colors adjacent binary digits. Accept only a
                    // fixed xcolor name, then parse the contents as usual.
                    let Some((name, rest)) = group(tail) else {
                        return false;
                    };
                    if !matches!(
                        name,
                        "red"
                            | "blue"
                            | "green"
                            | "orange"
                            | "purple"
                            | "brown"
                            | "violet"
                            | "black"
                            | "teal"
                            | "gray"
                            | "magenta"
                            | "cyan"
                    ) {
                        return false;
                    }
                    if !rest.starts_with('{') {
                        // A slide may use 00{\color{red}1}00000. The unbraced
                        // digits must end with the enclosing scope, so this
                        // declaration cannot color any following symbols.
                        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                        if cmd != "color"
                            || groups == 0
                            || !(1..=64).contains(&digits)
                            || !rest[digits..].starts_with('}')
                        {
                            return false;
                        }
                    }
                    tail = rest;
                } else if cmd == "cline" {
                    let Some(&("array", depth, columns)) = envs.last() else {
                        return false;
                    };
                    if groups != depth {
                        return false;
                    }
                    let Some(rest) = partial_rule(tail, columns) else {
                        return false;
                    };
                    tail = rest;
                } else if !COMMANDS.contains(cmd) {
                    return false;
                }
            }
            '&' if envs.is_empty() => return false,
            '$' | '#' | '%' => return false,
            _ if ch.is_control() && !matches!(ch, '\t' | '\n' | '\r') => return false,
            _ => {}
        }
    }
    groups == 0 && envs.is_empty()
}

// Use a scoped form for grouped colors so no following subscript or
// operator inherits the last digit's color. Skip literal line breaks.
pub(super) fn scoped_colors(expr: &str) -> std::borrow::Cow<'_, str> {
    if !expr.contains(r"\color{") {
        return std::borrow::Cow::Borrowed(expr);
    }
    static COLORS: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\\\\|\\color(\{[a-z]+\})\{").unwrap());
    COLORS.replace_all(expr, |caps: &regex::Captures| match caps.get(1) {
        Some(name) => format!(r"\textcolor{}{{", name.as_str()),
        None => caps[0].to_owned(),
    })
}

// A bare expression may have come from a slide's native text, including
// citations escaped as plain Markdown. Recognize a small, bounded grammar;
// never expand arbitrary TeX commands or edit inline code and link targets.
static HEAD: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"\\[a-zA-Z]+|\d*(?:cp|[a-z]?[A-Z]{1,8}|[a-zα-ωΑ-Ω])|[0-9]+").unwrap()
});

fn argument(tail: &str) -> Option<(&str, &str)> {
    let mut depth = 1;
    for (i, c) in tail.strip_prefix('{')?.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return (i > 0).then(|| tail.split_at(i + 2));
                }
            }
            '\n' | '$' | '#' | '%' | '&' => return None,
            _ => {}
        }
        if depth > 16 || i >= 512 {
            return None;
        }
    }
    None
}

// TeX treats the prime as a superscript. Attach a second power to the
// primed variable as a unit, so Q'_3^{n+1} is a legal expression.
// Accept only short literal indices, never arbitrary TeX arguments.
pub(in crate::export) fn primed_signal(text: &str) -> Option<(String, usize)> {
    static SIGNAL: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"^([A-Za-zα-ωΑ-Ω])(['′]{1,3}|[″‴])_(\{[A-Za-zα-ωΑ-Ω0-9+ -]{1,48}\}|[0-9]{1,4}|[A-Za-zα-ωΑ-Ω])(?:\^(\{[A-Za-zα-ωΑ-Ω0-9+ -]{1,48}\}|[0-9]{1,4}|[A-Za-zα-ωΑ-Ω]))?",
        )
        .unwrap()
    });
    let (_, tail) = text.split_at(text.chars().next()?.len_utf8());
    if !tail.starts_with(['\'', '′', '″', '‴']) {
        return None;
    }
    let caps = SIGNAL.captures(&text[..text.floor_char_boundary(text.len().min(224))])?;
    let end = caps[0].len();
    let rest = &text[end..];
    if rest.starts_with(|c: char| c.is_ascii_alphanumeric() || "_^".contains(c))
        || rest.strip_prefix('.').is_some_and(|s| s.starts_with(|c: char| c.is_ascii_alphanumeric()))
    {
        return None;
    }
    let group = |arg: &str| {
        if arg.starts_with('{') { arg.to_owned() } else { format!("{{{arg}}}") }
    };
    let name = &caps[1];
    let primes = match &caps[2] {
        "″" => "''",
        "‴" => "'''",
        marks => &"'''"[..marks.chars().count()],
    };
    let sub = group(&caps[3]);
    let expr = match caps.get(4) {
        Some(power) => format!("{{{name}{primes}}}_{sub}^{}", group(power.as_str())),
        None => format!("{name}{primes}_{sub}"),
    };
    Some((expr, end))
}

pub(in crate::export) fn has_primed_index(text: &str) -> bool {
    text.contains("'_") || text.contains("′_") || text.contains("″_") || text.contains("‴_")
}

pub(in crate::export) fn group_math_primes(text: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;
    if !has_primed_index(text) {
        return Cow::Borrowed(text);
    }
    let mut out = String::new();
    let mut start = 0;
    for (at, _) in text.char_indices() {
        if at < start || text[..at].ends_with(|c: char| c.is_ascii_alphabetic() || c == '\\') {
            continue;
        }
        if let Some((expr, size)) = primed_signal(&text[at..]) {
            out.push_str(&text[start..at]);
            out.push_str(&expr);
            start = at + size;
        }
    }
    out.push_str(&text[start..]);
    Cow::Owned(out)
}

fn prose_formula(text: &str) -> Option<(String, usize)> {
    if let Some(signal) = primed_signal(text) {
        return Some(signal);
    }
    static LOWER: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(
            r"^(?:[A-Z]{1,4}(?:max|min|[0-9]{0,2})|[0-9]{1,4}|in|out|max|min|[a-zα-ω])",
        )
        .unwrap()
    });
    static UPPER: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"^(?:-?[0-9]{1,4}|[ijkmn])").unwrap());
    let mut expr = String::new();
    let mut rest = text;
    let mut has_notation = false;
    let mut absolute = false;
    for i in 0..16 {
        let limit = rest.floor_char_boundary(rest.len().min(64));
        let Some(head) = HEAD
            .find(&rest[..limit])
            .filter(|m| m.start() == 0)
            .map(|m| m.as_str())
        else {
            break;
        };
        let after = &rest[head.len()..];
        let count = match head {
            r"\lvert" if i == 0 => {
                absolute = true;
                0
            }
            r"\rvert" if absolute && has_notation => {
                absolute = false;
                0
            }
            r"\frac" | r"\tfrac" | r"\dfrac" => 2,
            r"\overline" | r"\underline" | r"\sqrt" | r"\bar" | r"\hat" | r"\vec" | r"\dot"
            | r"\ddot" | r"\tilde" | r"\mathrm" | r"\mathbf" | r"\mathbb" | r"\mathcal" => 1,
            _ if head.starts_with('\\') => break,
            _ => {
                if after.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                    return None;
                }
                if head.chars().count() > 1
                    && !head.bytes().all(|c| c.is_ascii_digit())
                    && !(after.starts_with("_{")
                        || after.starts_with("^{")
                        || after.starts_with(r"\overline{")
                        || i > 0 && head.bytes().all(|c| c.is_ascii_uppercase()))
                {
                    return None;
                }
                0
            }
        };
        rest = after;
        expr.push_str(head);
        for _ in 0..count {
            let (arg, next) = argument(rest)?;
            expr.push_str(arg);
            rest = next;
            has_notation = true;
        }
        let mut previous = None;
        for _ in 0..2 {
            let Some(sign @ ('_' | '^')) = rest.chars().next() else {
                break;
            };
            if previous == Some(sign) {
                return None;
            }
            previous = Some(sign);
            expr.push(sign);
            rest = &rest[1..];
            if rest.starts_with('{') {
                let (arg, next) = argument(rest)?;
                expr.push_str(arg);
                rest = next;
            } else {
                let arg = (if sign == '_' { &LOWER } else { &UPPER })
                    .find(rest)?
                    .as_str();
                expr.push('{');
                expr.push_str(arg);
                expr.push('}');
                rest = &rest[arg.len()..];
                if rest.starts_with(|c: char| c.is_ascii_alphanumeric()) {
                    return None;
                }
            }
            has_notation = true;
        }
        // Keep numeric ratios such as 1/2^{n} together without treating
        // the slash in a path or identifier as a new formula boundary.
        if i == 0
            && !has_notation
            && head.bytes().all(|c| c.is_ascii_digit())
            && let Some(denominator) = rest.strip_prefix('/')
            && denominator.starts_with(|c: char| c.is_ascii_digit())
        {
            expr.push('/');
            rest = denominator;
            continue;
        }
        if !rest.starts_with(|c: char| c.is_ascii_alphabetic() || c == '\\') {
            break;
        }
    }
    if !has_notation
        || absolute
        || rest.starts_with(|c: char| c.is_ascii_alphanumeric() || "_^".contains(c))
        || rest
            .strip_prefix('.')
            .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_alphanumeric()))
        || !permitted(&expr)
    {
        return None;
    }
    Some((expr, text.len() - rest.len()))
}

pub(super) fn study_text(text: &str) -> String {
    // Pandoc is deliberately run without raw HTML. Only handle literal OCR
    // table separators and short, attribute-free formatting within one text
    // token. Code, URLs, unsupported tags and stored sources are not parsed.
    if !text.contains('<') {
        return plain_segment(text);
    }
    static MARKS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(concat!(
            r"(?i)<br */?>|<sub>([^<>\r\n]{1,128})</sub>",
            r"|<sup>([^<>\r\n]{1,128})</sup>|<u>([^<>\r\n]{1,128})</u>"
        ))
        .unwrap()
    });
    let mut start = 0;
    let mut out = String::new();
    for mark in MARKS.captures_iter(text) {
        let Some(span) = mark.get(0) else { continue };
        out.push_str(&plain_segment(&text[start..span.start()]));
        if let Some((command, body)) = [r"\textsubscript{", r"\textsuperscript{", r"\underline{"]
            .into_iter()
            .enumerate()
            .find_map(|(i, cmd)| mark.get(i + 1).map(|m| (cmd, m.as_str())))
        {
            out.push_str(command);
            out.push_str(&escape(body));
            out.push('}');
        } else {
            out.push_str(r"\leavevmode\newline{}");
        }
        start = span.end();
    }
    out.push_str(&plain_segment(&text[start..]));
    out
}

fn plain_segment(text: &str) -> String {
    map_notation(text, escape, |formula| format!(r"\KSmath{{{formula}}}"))
}

// Share the same bounded grammar with study citations in the other exports.
// Text outside recognized spans always goes through the destination's escaper.
pub(in crate::export) fn map_notation(
    text: &str,
    plain: impl Fn(&str) -> String,
    formula: impl Fn(&str) -> String,
) -> String {
    if !text.contains(['_', '^', '\\']) {
        return plain(text);
    }
    let mut start = 0;
    let mut out = String::with_capacity(text.len());
    for found in HEAD.find_iter(text) {
        if found.start() < start {
            continue;
        }
        let before = &text[..found.start()];
        if before.ends_with(|c: char| c.is_ascii_alphanumeric() || r"_\@^".contains(c))
            || before.ends_with('.') && !found.as_str().starts_with(|c: char| c.is_ascii_digit())
            || before.strip_suffix('/').is_some_and(|s| {
                !s.ends_with(['}', ')']) && !found.as_str().starts_with(r"\overline")
            })
        {
            continue;
        }
        if let Some((expr, len)) = prose_formula(&text[found.start()..]) {
            out.push_str(&plain(&text[start..found.start()]));
            out.push_str(&formula(&expr));
            start = found.start() + len;
        }
    }
    out.push_str(&plain(&text[start..]));
    out
}

fn unicode_script(c: char) -> Option<(bool, char)> {
    for (raised, from, to) in [
        (true, "⁰¹²³⁴⁵⁶⁷⁸⁹⁺⁻⁼⁽⁾ⁿⁱ", "0123456789+-=()ni"),
        (
            false,
            "₀₁₂₃₄₅₆₇₈₉₊₋₌₍₎ₐₑₒₓₔₕₖₗₘₙₚₛₜᵢⱼᵣᵤᵥ",
            "0123456789+-=()aeoxəhklmnpstijruv",
        ),
    ] {
        if let Some(i) = from.chars().position(|ch| ch == c) {
            return to.chars().nth(i).map(|letter| (raised, letter));
        }
    }
    None
}

pub(super) fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut script = None;
    for c in s.chars() {
        let current = if matches!(c, '²' | '³' | '¹' | '⁰'..='ₜ' | 'ᵢ' | 'ⱼ' | 'ᵣ' | 'ᵤ' | 'ᵥ')
        {
            unicode_script(c)
        } else {
            None
        };
        let raised = current.map(|(sup, _)| sup);
        if raised != script {
            if script.is_some() {
                out.push('}');
            }
            if let Some(sup) = raised {
                out.push_str(if sup {
                    r"\textsuperscript{"
                } else {
                    r"\textsubscript{"
                });
            }
            script = raised;
        }
        if let Some((_, value)) = current {
            if value == '-' {
                out.push_str(r"\ensuremath{-}");
            } else {
                out.push(value);
            }
            continue;
        }
        match c {
            '\\' => out.push_str(r"\textbackslash{}"),
            '&' | '$' | '%' | '#' | '_' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            '^' => out.push_str(r"\textasciicircum{}"),
            '~' => out.push_str(r"\textasciitilde{}"),
            '\u{2060}' | '\u{200b}' | '\u{feff}' | '\u{00ad}' => {}
            '\u{a0}' => out.push('~'),
            '\u{2610}' => out.push_str(r"\ensuremath{\mdlgwhtsquare}"),
            '\u{2611}' | '\u{2612}' | '\u{2713}' | '\u{2714}' => {
                out.push_str(r"\ensuremath{\checkmark}")
            }
            '◼' | '▪' | '■' => out.push_str(r"\ensuremath{\mdlgblksquare}"),
            '⚫' | '●' => out.push_str(r"\ensuremath{\bullet}"),
            '★' | '◆' | '❖' | '◎' | '⎧'..='⎪' => {
                out.push_str(r"\KSsymbol{");
                out.push(c);
                out.push('}');
            }
            '➔' | '➙' | '➛'..='➞' | '➡' | '➨'..='➯' => {
                out.push_str(r"\ensuremath{\rightarrow}")
            }
            '➢' | '➤' | '➧' => out.push_str(r"\ensuremath{\blacktriangleright}"),
            '🔵' => out.push_str(r"\textcolor{blue}{\ensuremath{\bullet}}"),
            '\u{1f300}'..='\u{1f64f}' => {
                out.push_str(r"\KSpictogram{");
                out.push(c);
                out.push('}');
            }
            'Ⅰ'..='Ⅻ' | 'ⅰ'..='ⅻ' => {
                let numeral = [
                    "I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X", "XI", "XII",
                ][(c as usize) & 15];
                if c >= 'ⅰ' {
                    out.push_str(&numeral.to_ascii_lowercase());
                } else {
                    out.push_str(numeral);
                }
            }
            '①'..='⑳' => {
                out.push_str(r"\textcircled{\scriptsize ");
                out.push_str(&(c as u32 - '①' as u32 + 1).to_string());
                out.push('}');
            }
            'μ' | 'µ' => out.push_str(r"\ensuremath{\mu}"),
            '°' => out.push_str(r"\ensuremath{^{\circ}}"),
            // Sans-serif slide headings often lack prime glyphs, even when
            // the body font has them. Use the selected math font for all.
            '′' => out.push_str(r"\ensuremath{{}^{\prime}}"),
            '″' => out.push_str(r"\ensuremath{{}^{\prime\prime}}"),
            '‴' => out.push_str(r"\ensuremath{{}^{\prime\prime\prime}}"),
            '×'
            | '±'
            | '÷'
            | 'α'..='ω'
            | 'Α'..='Ω'
            | '\u{1d400}'..='\u{1d7ff}'
            | '\u{2190}'..='\u{21ff}'
            | '\u{2200}'..='\u{22ff}'
            | '⟨'
            | '⟩' => {
                out.push_str(r"\ensuremath{");
                out.push(c);
                out.push('}');
            }
            _ if c.is_control() => out.push(' '),
            _ => out.push(c),
        }
    }
    if script.is_some() {
        out.push('}');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_formula_structure_and_engineering_symbols() {
        for m in [
            r"N_{OH}=\left|\frac{I_{OH}}{3\times I_{IH}}\right|\approx 6.67",
            r"\lfloor \min(10, 6.67) \rfloor=6",
            r"F=\overline{A\oplus B}=\bar A\bar B+AB",
            r"\begin{aligned}a&=b+c\\ &=\sqrt{x}\end{aligned}",
            r"\text{误差}\le 5\%,\ \bm{A}\in\mathbb{R}^{m\times n}",
            r"\boxed{2^4\times4}",
            r"\surd",
            r"\begin{pmatrix}a&b\\ c&d\end{pmatrix}",
            r"\sum_{i=0}^n\binom{n}{i}p^i (1-p)^{n-i}",
        ] {
            assert!(permitted(m), "{m}");
        }
    }

    #[test]
    fn accepts_bounded_array_spacing_and_partial_rules_only_inside_the_array() {
        assert!(permitted(
            r"\begin{array}{r|r@{\quad}r}2&155&\\ \cline{2-2}2&77&1\\ \cline{2-3}\end{array}"
        ));
        for invalid in [
            r"\cline{1-1}",
            r"\begin{matrix}x\\\cline{1-1}\end{matrix}",
            r"\begin{array}{c}x\\\cline{1-2}\end{array}",
            r"\begin{array}{c}x\\\cline{0-1}\end{array}",
            r"\begin{array}{cc}x&y\\\cline{2-1}\end{array}",
            r"\begin{array}{c}x\\\cline{1-\input}\end{array}",
            r"\begin{array}{r@{\qquad\input foo}r}x&y\end{array}",
            r"\begin{array}{r@{\quad}r}x&y\\\cline{1-9999999}\end{array}",
        ] {
            assert!(!permitted(invalid), "{invalid}");
        }
    }

    #[test]
    fn accepts_three_state_buffer_markers_as_math_only() {
        assert!(permitted(r"\triangledown \quad \overline{EN}"));
        assert_eq!(study_text("◎"), r"\KSsymbol{◎}");
        assert_eq!(study_text("➨寄存器"), r"\ensuremath{\rightarrow}寄存器");
        assert_eq!(study_text("😖🌀"), r"\KSpictogram{😖}\KSpictogram{🌀}");
        assert!(!permitted(r"\triangledown\input{file}"));
        assert!(!permitted(r"\triangledownX"));
    }

    #[test]
    fn colors_are_only_fixed_names_with_checked_content() {
        assert!(permitted(
            r"\color{blue}{Q_2}\textcolor{green}{\overline{Q}}"
        ));
        for value in [
            r"\color{blue!50!red}{x}",
            r"\textcolor{file}{x}",
            r"\color[rgb]{1,1,1}{x}",
            r"\color{red}{\input{x}}",
            r"\color{red}{x",
            r"\color{red}\end{document}",
            r"\color{red}1",
            r"{\textcolor{red}1}",
            r"{\color{red}1\input{bad}}",
            r"{\color{red}12345678901234567890123456789012345678901234567890123456789012345}",
        ] {
            assert!(!permitted(value), "{value}");
        }
    }

    #[test]
    fn equations_cannot_introduce_file_operations_or_end_the_document() {
        for m in [
            r"\input{chapter}",
            r"\includegraphics{1.png}",
            r"\def\x{a}\x",
            r"\special{pdf:literal}",
            r"\write18{untrusted}",
            r"\begin{document}",
            r"\end{document}",
            r"\end{aligned}",
            r"\begin{aligned}z\end{matrix}",
            r"\begin{aligned}a",
            r"\catcode",
            r"\directlua{}",
            r"\csname text\endcsname",
            r"x%hidden",
            r"\mathbb{A}\read1",
            r"x^^41",
            r"x\text{a}\verb|x|",
            r"\newcommand{a}{b}",
            r"{x$",
            r"a}b{",
            r"\text{}}{",
            r"x#1",
            r"\text{\input foo}",
            r"\\\end{document}",
            r"\input",
            r"\end {document}",
            r"\begin{array}{@{\input foo}c}1\end{array}",
            r"\begin{array}{>{x}c}1\end{array}",
            r"\begin{array}{*{5000000}{c}}1\end{array}",
        ] {
            assert!(!permitted(m), "{m}");
        }
    }

    #[test]
    fn formats_short_ocr_marks_but_does_not_read_html_attributes_or_tex_as_markup() {
        let tex = study_text(r"➤A<sub>10</sub><br>➧2<sup>n</sup>🔵<u>下降沿</u>➜输出");
        for s in [
            r"\blacktriangleright",
            r"\textsubscript{10}",
            r"\newline{}",
            r"\textsuperscript{n}",
            r"\bullet",
            r"\underline{下降沿}",
            r"\ensuremath{\rightarrow}输出",
        ] {
            assert!(tex.contains(s), "{tex}");
        }
        assert_eq!(
            study_text("<u class=x>text</u>"),
            escape("<u class=x>text</u>")
        );
        assert!(!study_text(r"x<sup>\input{x}</sup>").contains(r"\input"));
        assert!(!escape("x<sup>1</sup>").contains(r"\textsuperscript"));
    }

    #[test]
    fn text_code_and_headings_remain_literal() {
        let safe = escape(r"% # $ _ { } & ^ ~ \end{document} \input{x}");
        assert!(!safe.contains(r"\end{"));
        assert!(!safe.contains(r"\input"));
        assert!(safe.contains(r"\%") && safe.contains(r"\textbackslash{}"));
        assert!(!escape("a^^41\n\0b").contains("^^"));
    }
}
