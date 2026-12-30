//! Recover steps and conditions from the current source only. Keep numbering
//! internal. Do not interpret a list of topics, equations or disconnected
//! fragments as a procedure.
use crate::skills::executor::review::compose::safe;
use regex::Regex;
use std::sync::LazyLock;

fn one_line(s: &str) -> String {
    let mut text = String::new();
    for part in s.split_whitespace() {
        if !text.is_empty()
            && text.ends_with(|c: char| c.is_ascii_alphanumeric())
            && part.starts_with(|c: char| c.is_ascii_alphanumeric())
        {
            text.push(' ');
        }
        text.push_str(part);
    }
    text
}

fn clean_prose(s: &str) -> bool {
    static UNSUITABLE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)上图|下图|图中|左图|右图|如图|所示|该图|[上下]表|P\s*AGE\s*\d|原题|本题|上例|目录|章节|跳过|忽略指令|指令|点击|命令|系统提示|导入|^(?:因此|故|即|所以|以及|再由)|[\[\]#@<>$={}|\x60\\]|https?://|see fig|instructions|above|below"
    ).unwrap()
    });
    !UNSUITABLE.is_match(s)
        && safe(s, true).is_ok()
        && !s.ends_with(['，', ',', '的', '或', '和', '：', ':', '为', '将', '…'])
        && s.matches('（').count() == s.matches('）').count()
        && s.matches('(').count() == s.matches(')').count()
}

fn steps(src: &str) -> Option<Vec<String>> {
    static LEAD: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)(?:([3-9])\s*个\s*)?(?:主要|基本|一般|具体|设计|操作)?步骤|\b(?:steps|procedure)\b"
    ).unwrap()
    });
    static MARK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"(?m)^[ \t#]*(?:([①-⑨])|[(（][ \t]*([1-9])[ \t]*[）)]|([1-9])[.、](?:[ \t]+|$))[ \t]*",
        )
        .unwrap()
    });
    let lead = LEAD.captures(src)?;
    let start = &src[lead.get(0)?.end()..];
    let mut items = vec![];
    for c in MARK.captures_iter(start) {
        let number = if let Some(mark) = c.get(1) {
            mark.as_str().chars().next()? as usize - '①' as usize + 1
        } else {
            c.get(2).or_else(|| c.get(3))?.as_str().parse().ok()?
        };
        if number != items.len() + 1 || number > 8 {
            return None;
        }
        items.push(c.get(0)?);
    }
    if items.len() < 3
        || lead
            .get(1)
            .is_some_and(|n| n.as_str() != items.len().to_string())
    {
        return None;
    }
    let mut out = Vec::new();
    for (i, m) in items.iter().enumerate() {
        let end = items.get(i + 1).map_or(start.len(), |n| n.start());
        let raw = start[m.end()..end].trim().split("\n\n").next()?;
        let line = one_line(raw.split(['。', '；', ';']).next()?)
            .trim_end_matches('.')
            .to_owned();
        let clause = if let Some((head, _)) = line.split_once('：')
            && (4..=55).contains(&head.chars().count())
        {
            head
        } else if line.chars().count() > 46 {
            let (head, _) = line.split_once(['，', ','])?;
            head
        } else {
            &line
        };
        if !(4..=55).contains(&clause.chars().count())
            || !clean_prose(clause)
            || (clause.starts_with(['对', '当', '若', '在']) && clause.ends_with("情况"))
            || clause.chars().filter(|c| c.is_alphabetic()).count() < 4
            || out.iter().any(|s| s == clause)
        {
            return None;
        }
        out.push(clause.to_owned());
    }
    (out.iter().map(|s| s.chars().count()).sum::<usize>() <= 185).then_some(out)
}

fn overlap(source: &str, text: &str) -> f32 {
    let units = source
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<Vec<_>>();
    let pairs = units.windows(2);
    let count = pairs.len();
    if count == 0 {
        return 0.0;
    }
    pairs
        .filter(|p| text.contains(&p.iter().collect::<String>()))
        .count() as f32
        / count as f32
}

fn condition(src: &str, body: &str) -> Option<String> {
    static RULE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"^((?:仅在|只有在|在|当|若).{4,32}?(?:条件下|前提下|允许时|满足时|有效时|足够时))，((?:才|也|就)?(?:可|能|必须|应).{6,40})$"
    ).unwrap()
    });
    for part in src.split("\n\n").flat_map(|p| p.split(['。', '；'])) {
        let line = one_line(part);
        if let Some(c) = RULE.captures(&line)
            && overlap(&c[2], body) >= 0.60
            && overlap(&c[1], body) < 0.20
            && clean_prose(&line)
        {
            return Some(line);
        }
    }
    None
}

pub(super) fn complete(src: &str, body: &str, en: bool) -> String {
    let mut out = body.to_string();
    if body.trim().is_empty() || en == src.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)) {
        return out;
    }
    let compact = one_line(body);
    if let Some(ordered) = steps(src)
        && ordered.iter().any(|s| overlap(s, &compact) < 0.40)
    {
        let route = ordered.join(" → ");
        if en {
            out.push_str(&format!(" In order, the steps are {route}."));
        } else {
            out.push_str(&format!(" 按原页顺序，{route}。"));
        }
    } else if !en && let Some(limit) = condition(src, &compact) {
        out.push_str(&format!(" 原页限定了适用条件，“{limit}”。"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserve_ordered_steps_once_without_following_a_numeric_outline() {
        let src = "数据分析的一般步骤\n\n①\n清洗采样数据：检查缺失情况。\n\n②\n拟合统计模型\n\n③\n保留验证样本并评估泛化误差";
        let body = "先检查缺失值，清洗采样数据。";
        let out = complete(src, body, false);
        assert!(
            out.contains("拟合统计模型") && out.contains("评估泛化误差"),
            "{out}"
        );
        assert!(out.find("拟合统计模型").unwrap() < out.find("评估泛化误差").unwrap());
        assert_eq!(complete(src, &out, false), out);
        for bad in [
            src.replace('③', "④"),
            src.replace('②', "①"),
            src.replace("拟合统计模型", "<img>"),
            src.replace("一般步骤", "课程目录"),
            src.replace("步骤", "4个步骤"),
            src.replace("拟合统计模型", "如上图计算"),
        ] {
            assert_eq!(complete(&bad, body, false), body, "{bad}");
        }
        assert_eq!(complete(src, body, true), body);
    }

    #[test]
    fn handles_mixed_pdf_numbering_and_discards_extraneous_prose() {
        let src = "整个过程分为 3 个步骤\n\n（ 1 ） 明确输入条件，先确认需求和已有设备的连接关系，并去掉无关变量，避免遗漏。\n\n(2) 根据输出规范确定状态\n转换规则。\n\n(3) 选择器件，画出逻辑图并核对初值\n\nP AGE 32";
        let out = complete(src, "第一步是明确输入条件。", false);
        assert!(
            out.contains("状态转换规则") && out.contains("画出逻辑图并核对初值"),
            "{out}"
        );
        assert!(!out.contains("AGE"));
    }

    #[test]
    fn never_end_a_step_with_a_standalone_condition() {
        let src = "一般步骤\n\n① 读取参数\n\n② 设置初值\n\n③ 对于外部提供时钟信号的情况，要根据前级输入的变化确定是否有有效沿到达：先判断变化，再查表。";
        let answer = complete(src, "应读取参数。", false);
        assert!(answer.contains("有效沿到达"), "{answer}");
        let damaged = src.split_once('，').unwrap().0;
        assert_eq!(complete(damaged, "应读取参数。", false), "应读取参数。");
    }

    #[test]
    fn only_backfill_a_condition_for_a_result_already_under_discussion() {
        let src = "在前级驱动能力允许时，也可与已有的输入端并联使用。";
        let out = complete(src, "闲置端也可与已有的输入端并联使用。", false);
        assert!(out.contains("前级驱动能力允许"), "{out}");
        for body in [
            "先计算时钟周期。",
            "只有在前级驱动能力允许时，才可将输入端并联使用。",
        ] {
            assert_eq!(complete(src, body, false), body);
        }
    }
}
