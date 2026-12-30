//! A model can solve a problem correctly yet put a different letter in
//! answer_key. Reject the conflict, never silently relabel a saved exercise.
use regex::Regex;
use std::sync::LazyLock;

pub(crate) fn conflicting_choice<'a>(
    key: &str,
    reason: &str,
    option: impl Fn(usize) -> Option<&'a str>,
) -> bool {
    static CLAIM: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)(?:^|[。！？.!?；;\n，,])\s*",
            r"(?:(?:(?:所以|因此|故|综上|可知|由此)?\s*",
            r"(?:正确选项|正确答案|答案)\s*(?:是|为|应为|应选|[:：])\s*(?:选项)?",
            r"|(?:因此|故|所以|应)选(?:择)?(?:选项)?|对应(?:于)?选项",
            r"|(?:the )?(?:correct )?answer is (?:option )?",
            r"|(?:so |therefore )choose (?:option )?",
            r"|(?P<value>对应(?:于)?))",
            r"\s*(?:\*\*)?[(（]?(?<letter>(?-u:[A-Z]))[)）]?(?:\*\*)?",
            r"|(?:选项|option |choice )\s*(?<subject>(?-u:[A-Z]))\s*(?:正确|is correct))\s*",
            r"(?:[。！？.!?；;\n]|$)"
        ))
        .unwrap()
    });
    if key.len() != 1 || !key.as_bytes()[0].is_ascii_alphabetic() {
        return false;
    }
    CLAIM.captures_iter(reason).any(|m| {
        let claim = m.name("letter").or_else(|| m.name("subject")).unwrap();
        let letter = claim.as_str().as_bytes()[0].to_ascii_uppercase();
        if key.as_bytes()[0].eq_ignore_ascii_case(&letter) {
            return false;
        }
        let Some(body) = option(usize::from(letter - b'A')) else {
            return false;
        };
        if m.name("value").is_none() {
            return true;
        }
        // “对应 A” may refer to an input pin, state or variable. Only use
        // the shorthand when the immediately preceding result matches A.
        let body = body.trim();
        let mut chars = body.chars();
        let answer = match (chars.next(), chars.next()) {
            (Some(c), Some('.' | '．' | ')' | '、' | ':' | '：'))
                if c.to_ascii_uppercase() == char::from(letter) =>
            {
                chars.as_str().trim()
            }
            _ => body,
        };
        let before = reason[..m.get(0).unwrap().start()].trim_end();
        answer.chars().count() > 1
            && before.strip_suffix(answer).is_some_and(|prefix| {
                !prefix.ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            })
    })
}
