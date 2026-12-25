//! Local evaluation of single claims or replay of complete benchmark explanations.
use knowstar_lib::tutor::citations::semantic::{Review, Verdict};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env, fs,
    io::Write,
    time::{Duration, Instant},
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
struct Case {
    case_id: String,
    claim: String,
    chunk_ids: Vec<String>,
    expected: Verdict,
}

fn prepare(case: &Case, data: &[Value]) -> Result<Review> {
    let chunks = data
        .iter()
        .find(|v| v["id"] == case.case_id)
        .and_then(|c| c["chunks"].as_array())
        .ok_or("missing textbook")?;
    let mut sources = HashMap::new();
    let mut text = case.claim.clone();
    for id in &case.chunk_ids {
        let source = chunks
            .iter()
            .find(|c| c["id"] == *id)
            .and_then(|c| c["text"].as_str())
            .ok_or("unknown chunk")?;
        if sources.insert(id.clone(), source.to_string()).is_some() {
            return Err("duplicate source".into());
        }
        text.push_str(&format!("[[cite:{id}]]"));
    }
    if sources.is_empty() {
        return Err("no sources".into());
    }
    Ok(Review::build(&text, &sources))
}

fn inputs(transfer: bool) -> Result<(Vec<Case>, Vec<Value>)> {
    let (cases, data) = if transfer {
        (
            include_str!("../../../../eval/teaching/transfer_checks.jsonl"),
            include_str!("../../../../eval/teaching/transfer_sources.jsonl"),
        )
    } else {
        (
            include_str!("../../../../eval/teaching/semantic_checks.jsonl"),
            include_str!("../../../../eval/teaching/gold.jsonl"),
        )
    };
    let cases = cases
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<Vec<_>>>()?;
    let data = data
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<Vec<_>>>()?;
    Ok((cases, data))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let args = env::args().skip(1).collect::<Vec<_>>();
    let (model, path, transfer, replay) = match args.as_slice() {
        [model, path] => (model, path, false, None),
        [model, path, mode] if mode == "--transfer" => (model, path, true, None),
        [model, path, input] if !input.starts_with("--") => (model, path, false, Some(input)),
        _ => {
            return Err(
                "usage: semantic_eval LOCAL_MODEL NEW_OUTPUT.jsonl [--transfer | PREVIOUS_ANSWERS.jsonl]".into(),
            );
        }
    };
    let (cases, data) = inputs(transfer)?;
    knowstar_lib::init_tls_provider();
    let http = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(90))
        .build()?;
    let tags: Value = http
        .get("http://127.0.0.1:11434/api/tags")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let local = tags["models"]
        .as_array()
        .and_then(|rows| {
            rows.iter().find(|r| {
                r["name"] == *model
                    && !model.contains("cloud")
                    && r.get("remote_host").is_none()
                    && r.get("remote_model").is_none()
            })
        })
        .ok_or("select an installed local model")?;
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    let mut correct = 0;
    let mut invalid = 0;
    let mut jobs = Vec::new();
    if let Some(source) = replay {
        for line in fs::read_to_string(source)?
            .lines()
            .filter(|s| !s.trim().is_empty())
        {
            let row: Value = serde_json::from_str(line)?;
            let Some(text) = row["text"].as_str() else {
                continue;
            };
            let case = data
                .iter()
                .find(|c| c["id"] == row["case_id"] && c["task"] == "explain")
                .ok_or("unknown explanation")?;
            let sources = case["chunks"]
                .as_array()
                .ok_or("missing sources")?
                .iter()
                .map(|c| {
                    (
                        c["id"].as_str().unwrap_or_default().to_owned(),
                        c["text"].as_str().unwrap_or_default().to_owned(),
                    )
                })
                .collect();
            jobs.push((Review::build(text, &sources), Some(row)));
        }
    } else {
        for case in &cases {
            jobs.push((prepare(case, &data)?, None));
        }
    }
    if jobs.is_empty() {
        return Err("no explanations to verify".into());
    }
    let count = jobs.len();
    for (index, (review, previous)) in jobs.into_iter().enumerate() {
        let request = json!({"model":model,"messages":review.messages(),"temperature":0.0,"stream":false,
            "response_format":{"type":"json_object"},"max_tokens":600,"reasoning_effort":"none"});
        let start = Instant::now();
        let response: Value = http
            .post("http://127.0.0.1:11434/v1/chat/completions")
            .json(&request)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let raw = response["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or("");
        if let Some(row) = previous {
            let verdicts = review.verdicts(raw);
            let valid = verdicts
                .as_ref()
                .is_some_and(|v| v.iter().all(Option::is_some));
            invalid += usize::from(!valid);
            let result = json!({"case_id":row["case_id"],"run":row["run"],"model":model,"digest":local["digest"],
                "input":review,"verdicts":verdicts,"response":raw,"elapsed_ms":start.elapsed().as_millis()});
            writeln!(out, "{result}")?;
            println!("batch {}/{} valid={valid}", index + 1, count);
            continue;
        }
        let case = &cases[index];
        let prediction = review
            .verdicts(raw)
            .and_then(|v| if v.len() == 1 { v[0] } else { None });
        correct += usize::from(prediction == Some(case.expected));
        invalid += usize::from(prediction.is_none());
        let row = json!({"suite":if transfer {"transfer"} else {"teaching"},"row":index+1,"case_id":case.case_id,"claim":case.claim,"chunk_ids":case.chunk_ids,
            "expected":case.expected,"prediction":prediction,"model":model,"digest":local["digest"],
            "response":raw,"elapsed_ms":start.elapsed().as_millis()});
        writeln!(out, "{row}")?;
        println!(
            "{} {} {:?} vs {:?}",
            index + 1,
            case.case_id,
            prediction,
            case.expected
        );
    }
    if replay.is_none() {
        println!("correct={correct}/{} invalid={invalid}", cases.len());
    } else {
        println!("batches={count} invalid={invalid}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paired_claims_use_only_the_requested_sources() {
        for transfer in [false, true] {
            let (cases, data) = inputs(transfer).unwrap();
            assert_eq!(cases.len(), 24);
            for case in &cases {
                let messages = prepare(case, &data).unwrap().messages();
                let payload: Value = serde_json::from_str(&messages[1].content).unwrap();
                assert_eq!(payload["claims"].as_array().unwrap().len(), 1);
                assert_eq!(
                    payload["claims"][0]["sources"].as_array().unwrap().len(),
                    case.chunk_ids.len()
                );
                assert!(!messages[1].content.contains("expected"));
                assert!(!messages[1].content.contains("rationale"));
                for (source, id) in payload["claims"][0]["sources"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .zip(&case.chunk_ids)
                {
                    let owner = data.iter().find(|v| v["id"] == case.case_id).unwrap();
                    let chunk = owner["chunks"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|c| c["id"] == *id)
                        .unwrap();
                    assert_eq!(source["text"], chunk["text"]);
                }
            }
        }
    }
}
