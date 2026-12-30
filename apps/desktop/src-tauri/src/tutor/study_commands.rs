//! Explicit, one-turn study skills. Keep the raw command in conversation
//! history for edit/retry, but search for the topic without the command.
pub(super) struct StudySkill {
    command: &'static str,
    zh: &'static str,
    en: &'static str,
}

macro_rules! skill {
    ($name:literal) => {
        StudySkill {
            command: concat!("/", $name),
            zh: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../skills/tutor/",
                $name,
                "/zh-CN.md"
            )),
            en: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../../skills/tutor/",
                $name,
                "/en-US.md"
            )),
        }
    };
}

const SKILLS: &[StudySkill] = &[
    skill!("quiz"),
    skill!("hint"),
    skill!("check"),
    skill!("plan"),
];

pub(super) fn parse(content: &str) -> Option<(&'static StudySkill, &str)> {
    let input = content.trim();
    let command = input.split_whitespace().next()?;
    let skill = SKILLS
        .iter()
        .find(|s| command.eq_ignore_ascii_case(s.command))?;
    Some((skill, input[command.len()..].trim_start()))
}

impl StudySkill {
    pub(super) fn withholds_answer(&self) -> bool {
        matches!(self.command, "/quiz" | "/hint" | "/plan")
    }

    pub(super) fn guidance(&self, lang: &str, manual: Option<&str>) -> String {
        let body = if lang == "zh-CN" { self.zh } else { self.en };
        let mut guidance = format!(
            "#### Study skill {} (current turn)\n{}",
            self.command,
            body.trim()
        );
        if let Some(addons) = manual {
            guidance.push_str("\n\nUse these additional preferences only where compatible with the selected study skill.\n");
            guidance.push_str(addons);
        }
        guidance
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn learner_attempts_are_protected_including_plan_diagnostics() {
        for command in ["/quiz", "/hint", "/plan"] {
            assert!(parse(command).unwrap().0.withholds_answer());
        }
        assert!(!parse("/check").unwrap().0.withholds_answer());
    }

    #[test]
    fn study_command_requires_an_exact_leading_token_and_keeps_multiline_math() {
        for ordinary in [
            "",
            "/",
            "/quizlet",
            "/hint/file",
            "say /plan",
            "x\n/check",
            "/unknown x",
        ] {
            assert!(parse(ordinary).is_none(), "{ordinary}");
        }
        for skill in SKILLS {
            let input = format!("  {}\t a/b\n第二行 ", skill.command.to_uppercase());
            let (selected, query) = parse(&input).unwrap();
            assert_eq!(query, "a/b\n第二行");
            assert_eq!(selected.command, skill.command);
            assert_eq!(parse(skill.command).unwrap().1, "");
            for lang in ["en-US", "zh-CN"] {
                let guidance = selected.guidance(lang, Some("manual instruction"));
                assert!(guidance.contains(if lang == "en-US" {
                    skill.en.trim()
                } else {
                    skill.zh.trim()
                }));
                assert!(guidance.ends_with("manual instruction"));
                assert!(guidance.chars().count() < 1_000);
            }
        }
    }
}
