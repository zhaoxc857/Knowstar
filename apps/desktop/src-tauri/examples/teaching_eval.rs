//! Local, opt-in teaching regression run. Uses the production tutor system
//! prompt, grade template and grade validator without opening the user's DB.
use std::{
    collections::{HashMap, HashSet},
    env,
    error::Error,
    fs,
    io::Write,
    time::Duration,
};

use knowstar_lib::{
    db::open_memory,
    learning::grading::grade_messages,
    llm::ChatMessage,
    skills::{
        LoadedSkill, executor::validate_json_against_schema, get_skill_bundle, seed_builtin_skills,
    },
    tutor::{citations::align_citation_pages, context::build_system_prompt},
};
use reqwest::Client;
use serde::Deserialize;
use serde_json::{Value, json};

type Result<T> = std::result::Result<T, Box<dyn Error>>;
const BASE: &str = "http://127.0.0.1:11434/api";

#[derive(Deserialize)]
struct Chunk {
    id: String,
    page: u32,
    text: String,
}

// Only these inputs can ever reach the local model. Reference verdicts,
// expected concepts, citations and counterexample labels are never loaded.
#[derive(Deserialize)]
#[serde(tag = "task", rename_all = "lowercase")]
enum Task {
    Explain,
    Grade {
        student_answer: String,
        answer_key: String,
        rubric: String,
    },
}

#[derive(Deserialize)]
struct Case {
    id: String,
    question: String,
    #[serde(default)]
    chunks: Vec<Chunk>,
    #[serde(flatten)]
    task: Task,
}

impl Case {
    fn language(&self) -> &'static str {
        if self.question.chars().any(|c| ('一'..='鿿').contains(&c)) {
            "zh-CN"
        } else {
            "en-US"
        }
    }

    fn messages(&self, bundle: &LoadedSkill) -> Result<Vec<ChatMessage>> {
        let language = self.language();
        let sources = self
            .chunks
            .iter()
            .map(|c| format!("[chunk:{}|p.{}] {}", c.id, c.page, c.text))
            .collect::<Vec<_>>()
            .join("\n\n");
        match &self.task {
            Task::Explain => Ok(vec![
                ChatMessage::system(build_system_prompt(
                    language,
                    !sources.is_empty(),
                    false,
                    None,
                )),
                ChatMessage::user(format!(
                    "### Source chunks\n{sources}\n\n### Question\n{}",
                    self.question
                )),
            ]),
            Task::Grade {
                student_answer,
                answer_key,
                rubric,
            } => Ok(grade_messages(
                bundle,
                language,
                &json!({
                    "question": {"kind":"short_answer","stem":self.question,"answer_key":answer_key,"rubric":rubric},
                    "user_answer": student_answer, "source_context": sources,
                }),
            )?),
        }
    }
}

async fn ask(
    http: &Client,
    model: &str,
    run: u32,
    case: &Case,
    bundle: &LoadedSkill,
) -> Result<Value> {
    let mut request = json!({
        "model": model, "stream": false, "think": false, "keep_alive": "60s",
        "messages": case.messages(bundle)?,
        "options": {"seed": 3100+run, "temperature":0.2, "num_predict": 768}
    });
    if matches!(case.task, Task::Grade { .. }) {
        request["format"] = json!("json");
    }
    let result = http
        .post(format!("{BASE}/chat"))
        .json(&request)
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    if result["done_reason"] == "length" {
        return Err("answer truncated".into());
    }
    let answer = result["message"]["content"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or("model returned no answer")?;
    if matches!(case.task, Task::Explain) {
        return Ok(json!({"text": answer}));
    }
    // Measure first-pass reliability. A malformed response is a failed case.
    let checked = validate_json_against_schema(Some("grade_result_v1"), answer)?;
    Ok(json!({"score": checked["score"],
        "is_correct": checked.get("is_correct").or_else(|| checked.get("isCorrect")),
        "feedback": checked["feedback"]}))
}

// Replay previously collected rows without loading the model, calling a
// provider or consulting any concept labels, grading rules or source rankings.
fn replay(cases: &[Case], raw: &str, output: &str) -> Result<()> {
    let by_id: HashMap<_, _> = cases.iter().map(|c| (c.id.as_str(), c)).collect();
    let mut result = Vec::new();
    for line in fs::read_to_string(raw)?
        .lines()
        .filter(|s| !s.trim().is_empty())
    {
        let mut row: Value = serde_json::from_str(line)?;
        let id = row["case_id"].as_str().ok_or("missing case_id")?;
        let case = by_id.get(id).ok_or_else(|| format!("unknown case: {id}"))?;
        if matches!(case.task, Task::Explain)
            && let Some(text) = row["text"].as_str()
        {
            let mut pages = HashMap::new();
            for chunk in &case.chunks {
                let page = i32::try_from(chunk.page)?;
                if page <= 0 || pages.insert(chunk.id.as_str(), page).is_some() {
                    return Err(format!("{id}: invalid or duplicate source").into());
                }
            }
            row["text"] = json!(align_citation_pages(text, &pages, case.language()));
        }
        serde_json::to_writer(&mut result, &row)?;
        result.push(b'\n');
    }
    if result.is_empty() {
        return Err("no prediction rows".into());
    }
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?
        .write_all(&result)?;
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [first, second, third, fourth] = args.as_slice() else {
        return Err("usage: teaching_eval GOLD NEW_OUTPUT MODEL RUNS or teaching_eval --replay GOLD RAW NEW_OUTPUT".into());
    };
    let gold = if first == "--replay" { second } else { first };
    let cases = fs::read_to_string(gold)?
        .lines()
        .filter(|s| !s.trim().is_empty())
        .map(serde_json::from_str::<Case>)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut ids = HashSet::new();
    if cases.is_empty() || cases.iter().any(|c| c.id.is_empty() || !ids.insert(&c.id)) {
        return Err("expected a nonempty set of distinct case IDs".into());
    }
    if first == "--replay" {
        return replay(&cases, third, fourth);
    }
    let (output, model, runs) = (second, third, fourth.parse::<u32>()?);
    if !(1..=100).contains(&runs) {
        return Err("RUNS must be between 1 and 100".into());
    }
    knowstar_lib::init_tls_provider();
    let http = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(180))
        .build()?;
    let tags = http
        .get(format!("{BASE}/tags"))
        .send()
        .await?
        .error_for_status()?
        .json::<Value>()
        .await?;
    let installed = tags["models"]
        .as_array()
        .and_then(|ms| ms.iter().find(|m| m["name"] == model.as_str()))
        .filter(|m| {
            !model.contains("cloud")
                && m.get("remote_host").is_none()
                && m.get("remote_model").is_none()
        })
        .ok_or("choose a locally installed model shown by ollama list")?;
    let db = open_memory()?;
    seed_builtin_skills(&db)?;
    let grade = get_skill_bundle(&db, "ks.practice.grade-subjective")?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?;
    let mut failures = 0;
    for run in 1..=runs {
        for case in &cases {
            let mut row = match ask(&http, model, run, case, &grade).await {
                Ok(output) => output,
                Err(err) => {
                    failures += 1;
                    eprintln!("{}: {err}", case.id);
                    json!({"error":err.to_string()})
                }
            };
            row["case_id"] = json!(case.id);
            row["model"] = json!(format!("ollama/{model}"));
            row["digest"] = installed["digest"].clone();
            row["run"] = json!(run);
            writeln!(file, "{row}")?;
            file.flush()?;
            println!("run {run}/{runs} | {}", case.id);
        }
    }
    if failures != 0 {
        return Err(format!("{failures} model failures recorded in {output}").into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replay_preserves_grades_errors_and_raw_predictions() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("raw.jsonl");
        let output = dir.path().join("reconciled.jsonl");
        let input = input.to_str().unwrap();
        let output = output.to_str().unwrap();
        let cases: Vec<Case> = serde_json::from_value(json!([
            {"id":"a", "task":"explain", "question":"解释", "chunks":[{"id":"abc","page":20,"text":"原文"}]},
            {"id":"b", "task":"grade", "question":"Q?", "student_answer":"a","answer_key":"b","rubric":"no"}
        ])).unwrap();
        let rows = [
            json!({"case_id":"a","run":1,"text":"原文 [cite:abc|p.19] [cite:other]"}),
            json!({"case_id":"b","score":0,"feedback":"[cite:abc]"}),
            json!({"case_id":"a","run":2,"error":"truncated"}),
        ];
        let raw = rows
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(input, &raw).unwrap();
        replay(&cases, input, output).unwrap();
        let replayed: Vec<Value> = fs::read_to_string(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert_eq!(replayed[0]["text"], "原文 [[cite:abc|p.20]] 〔出处未核实〕");
        assert_eq!(replayed[1..], rows[1..]);
        assert!(replay(&cases, input, input).is_err());
        assert_eq!(fs::read_to_string(input).unwrap(), raw);
    }

    #[test]
    fn prompts_exclude_gold_verdicts_and_concept_checks() {
        let db = open_memory().unwrap();
        seed_builtin_skills(&db).unwrap();
        let bundle = get_skill_bundle(&db, "ks.practice.grade-subjective").unwrap();
        for task in ["grade", "explain"] {
            let c: Case = serde_json::from_value(json!({
                "task":task,"id":"hidden","question":"Explain the marginal change",
                "chunks":[{"id":"p1","page":7,"text":"Course note."}],
                "concepts":["hidden concept"],"answer_key":"teacher key","rubric":"one point",
                "student_answer":"attempt","score":0.379,"is_correct":false
            }))
            .unwrap();
            let messages = c.messages(&bundle).unwrap();
            assert_eq!(messages.len(), 2);
            let body = &messages[1].content;
            assert!(!body.contains("hidden") && !body.contains("0.379"));
            assert!(body.contains("[chunk:p1|p.7]"));
            assert_eq!(body.contains("teacher key"), task == "grade");
            assert_eq!(body.contains("attempt"), task == "grade");
        }
    }
}
