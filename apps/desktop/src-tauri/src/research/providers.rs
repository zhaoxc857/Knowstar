use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;
use tokio::time::sleep;

use crate::error::{AppError, AppResult};
use crate::research::download::research_paper_ingest_pdf;
use crate::research::library::{
    S2_API_KEY_SECRET_NAME, create_or_dedup_paper, find_existing_paper_id, normalize_arxiv_id,
    normalize_doi,
};
use crate::research::types::{
    AcademicProviderId, PaperCreateInput, PaperIngestEvent, PaperSearchInput, PaperSearchResponse,
    PaperSearchResult, PaperView, ProviderSearchStatus,
};
use crate::state::AppState;

#[derive(Debug, Clone)]
pub struct ProviderEndpoints {
    pub arxiv_base_url: String,
    pub openalex_base_url: String,
    pub s2_base_url: String,
    pub crossref_base_url: String,
    pub max_retry_wait_ms: u64,
}

impl Default for ProviderEndpoints {
    fn default() -> Self {
        Self {
            arxiv_base_url: "https://export.arxiv.org/api/query".to_string(),
            openalex_base_url: "https://api.openalex.org/works".to_string(),
            s2_base_url: "https://api.semanticscholar.org/graph/v1".to_string(),
            crossref_base_url: "https://api.crossref.org/works".to_string(),
            max_retry_wait_ms: 3_000,
        }
    }
}

fn build_provider_http() -> AppResult<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .user_agent("KnowStar/1.0 (mailto:support@knowstar.dev)")
        .build()
        .map_err(|e| AppError::network(format!("Failed to create HTTP client: {e}")))
}

async fn get_with_retry(
    http: &reqwest::Client,
    url: &str,
    headers: &[(&str, String)],
    max_retry_wait_ms: u64,
) -> AppResult<reqwest::Response> {
    let mut last_err: Option<AppError> = None;
    for attempt in 0..3u32 {
        let mut req = http.get(url);
        for (k, v) in headers {
            req = req.header(*k, v);
        }
        match req.send().await {
            Ok(resp) => {
                let code = resp.status().as_u16();
                if code == 429 || code == 503 {
                    let retry_after_ms = resp
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .map(|secs| secs.saturating_mul(1000))
                        .unwrap_or_else(|| 300u64.saturating_mul(1u64 << attempt));
                    let wait_ms = retry_after_ms.min(max_retry_wait_ms);
                    last_err = Some(if code == 429 {
                        AppError::rate_limited(format!("Provider returned HTTP 429 for {url}"))
                    } else {
                        AppError::http(format!("Provider returned HTTP 503 for {url}"))
                    });
                    if attempt < 2 {
                        sleep(Duration::from_millis(wait_ms)).await;
                        continue;
                    }
                    break;
                }
                if !resp.status().is_success() {
                    return Err(AppError::http(format!(
                        "Provider returned HTTP {code} for {url}"
                    )));
                }
                return Ok(resp);
            }
            Err(err) => {
                last_err = Some(AppError::network(format!("Request failed for {url}: {err}")));
                if attempt < 2 {
                    let wait_ms = (250u64.saturating_mul(1u64 << attempt)).min(max_retry_wait_ms);
                    sleep(Duration::from_millis(wait_ms)).await;
                    continue;
                }
                break;
            }
        }
    }
    Err(last_err.unwrap_or_else(|| AppError::network("Academic provider request failed")))
}

fn collapse_ws(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_xml_jats_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !out.ends_with(' ') {
                    out.push(' ');
                }
            }
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    collapse_ws(&out)
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
}

fn reconstruct_openalex_abstract(inv: &serde_json::Value) -> Option<String> {
    let obj = inv.as_object()?;
    let mut positioned: Vec<(usize, &str)> = Vec::new();
    for (word, positions_val) in obj {
        if let Some(arr) = positions_val.as_array() {
            for p in arr {
                if let Some(pos) = p.as_u64() {
                    positioned.push((pos as usize, word.as_str()));
                }
            }
        }
    }
    if positioned.is_empty() {
        return None;
    }
    positioned.sort_by_key(|(pos, _)| *pos);
    let text = positioned
        .into_iter()
        .map(|(_, w)| w)
        .collect::<Vec<_>>()
        .join(" ");
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed)
    }
}

fn parse_arxiv_atom(xml: &str) -> AppResult<Vec<PaperSearchResult>> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);
    let mut buf = Vec::new();
    let mut results = Vec::new();

    #[derive(Default)]
    struct EntryAcc {
        id: String,
        title: String,
        summary: String,
        published: String,
        authors: Vec<String>,
        doi: Option<String>,
        url: Option<String>,
        pdf_url: Option<String>,
    }

    let mut cur: Option<EntryAcc> = None;
    let mut in_author = false;
    let mut cur_tag = String::new();

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                let name = e.local_name().as_ref().to_string();
                if name == "entry" {
                    cur = Some(EntryAcc::default());
                } else if cur.is_some() {
                    if name == "author" {
                        in_author = true;
                    } else if name == "link" {
                        let mut href = None;
                        let mut title_attr = None;
                        let mut type_attr = None;
                        let mut rel_attr = None;
                        for attr in e.attributes().flatten() {
                            let k = attr.key.local_name().as_ref().to_string();
                            let v = attr
                                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                                .unwrap_or_default()
                                .to_string();
                            match k.as_str() {
                                "href" => href = Some(v),
                                "title" => title_attr = Some(v),
                                "type" => type_attr = Some(v),
                                "rel" => rel_attr = Some(v),
                                _ => {}
                            }
                        }
                        if let (Some(acc), Some(h)) = (cur.as_mut(), href) {
                            if title_attr.as_deref() == Some("pdf")
                                || type_attr.as_deref() == Some("application/pdf")
                            {
                                acc.pdf_url = Some(h.replacen("http://", "https://", 1));
                            } else if rel_attr.as_deref() == Some("alternate") && acc.url.is_none() {
                                acc.url = Some(h.replacen("http://", "https://", 1));
                            }
                        }
                    }
                    cur_tag = name;
                }
            }
            Ok(Event::Empty(e)) => {
                let name = e.local_name().as_ref().to_string();
                if name == "link"
                    && let Some(acc) = cur.as_mut()
                {
                    let mut href = None;
                    let mut title_attr = None;
                    let mut type_attr = None;
                    let mut rel_attr = None;
                    for attr in e.attributes().flatten() {
                        let k = attr.key.local_name().as_ref().to_string();
                        let v = attr
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                            .unwrap_or_default()
                            .to_string();
                        match k.as_str() {
                            "href" => href = Some(v),
                            "title" => title_attr = Some(v),
                            "type" => type_attr = Some(v),
                            "rel" => rel_attr = Some(v),
                            _ => {}
                        }
                    }
                    if let Some(h) = href {
                        if title_attr.as_deref() == Some("pdf")
                            || type_attr.as_deref() == Some("application/pdf")
                        {
                            acc.pdf_url = Some(h.replacen("http://", "https://", 1));
                        } else if rel_attr.as_deref() == Some("alternate") && acc.url.is_none() {
                            acc.url = Some(h.replacen("http://", "https://", 1));
                        }
                    }
                }
            }
            Ok(Event::Text(e)) => {
                if let Some(acc) = cur.as_mut() {
                    let txt = quick_xml::escape::unescape(e.as_ref())
                        .unwrap_or_default()
                        .to_string();
                    match cur_tag.as_str() {
                        "id" => acc.id.push_str(&txt),
                        "title" => acc.title.push_str(&txt),
                        "summary" => acc.summary.push_str(&txt),
                        "published" => acc.published.push_str(&txt),
                        "name" if in_author => acc.authors.push(collapse_ws(&txt)),
                        "doi" => {
                            let d = normalize_doi(Some(&txt));
                            if d.is_some() {
                                acc.doi = d;
                            }
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::GeneralRef(e)) => {
                if let Some(acc) = cur.as_mut() {
                    let resolved = match e.resolve_char_ref() {
                        Ok(Some(ch)) => ch.to_string(),
                        _ => match e.as_ref() {
                            "amp" => "&".to_string(),
                            "lt" => "<".to_string(),
                            "gt" => ">".to_string(),
                            "quot" => "\"".to_string(),
                            "apos" => "'".to_string(),
                            _ => String::new(),
                        },
                    };
                    if !resolved.is_empty() {
                        match cur_tag.as_str() {
                            "title" => acc.title.push_str(&resolved),
                            "summary" => acc.summary.push_str(&resolved),
                            _ => {}
                        }
                    }
                }
            }
            Ok(Event::End(e)) => {
                let name = e.local_name().as_ref().to_string();
                if name == "author" {
                    in_author = false;
                } else if name == "entry" {
                    if let Some(acc) = cur.take() {
                        let title = collapse_ws(&acc.title);
                        if !title.is_empty() {
                            let arxiv_id = normalize_arxiv_id(Some(&acc.id));
                            let year = acc
                                .published
                                .trim()
                                .get(..4)
                                .and_then(|y| y.parse::<i32>().ok());
                            let pdf_url = acc.pdf_url.or_else(|| {
                                arxiv_id
                                    .as_ref()
                                    .map(|aid| format!("https://arxiv.org/pdf/{aid}.pdf"))
                            });
                            let url = acc.url.or_else(|| {
                                arxiv_id
                                    .as_ref()
                                    .map(|aid| format!("https://arxiv.org/abs/{aid}"))
                            });
                            let external_id = arxiv_id
                                .clone()
                                .unwrap_or_else(|| collapse_ws(&acc.id));
                            let abstract_text = {
                                let s = collapse_ws(&acc.summary);
                                if s.is_empty() { None } else { Some(s) }
                            };
                            results.push(PaperSearchResult {
                                external_id,
                                source_provider: AcademicProviderId::Arxiv,
                                sources: vec![AcademicProviderId::Arxiv],
                                title,
                                authors: acc.authors.into_iter().filter(|a| !a.is_empty()).collect(),
                                abstract_text,
                                year,
                                venue: Some("arXiv".to_string()),
                                doi: acc.doi,
                                arxiv_id,
                                openalex_id: None,
                                s2_id: None,
                                url,
                                pdf_url: pdf_url.clone(),
                                is_open_access: pdf_url.is_some(),
                                citation_count: 0,
                                reference_count: 0,
                                bibtex_raw: None,
                                in_library_paper_id: None,
                            });
                        }
                    }
                    in_author = false;
                }
                cur_tag.clear();
            }
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(AppError::parse_failed(format!(
                    "Failed to parse arXiv XML: {err}"
                )));
            }
            _ => {}
        }
        buf.clear();
    }

    Ok(results)
}

fn parse_openalex_work(work: &serde_json::Value) -> Option<PaperSearchResult> {
    let title = work
        .get("title")
        .or_else(|| work.get("display_name"))
        .and_then(|v| v.as_str())
        .map(collapse_ws)
        .filter(|s| !s.is_empty())?;

    let openalex_id = work
        .get("id")
        .and_then(|v| v.as_str())
        .or_else(|| work.get("ids").and_then(|i| i.get("openalex")).and_then(|v| v.as_str()))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let doi = normalize_doi(
        work.get("doi")
            .and_then(|v| v.as_str())
            .or_else(|| work.get("ids").and_then(|i| i.get("doi")).and_then(|v| v.as_str())),
    );
    let arxiv_id = normalize_arxiv_id(
        work.get("ids")
            .and_then(|i| i.get("arxiv"))
            .and_then(|v| v.as_str()),
    );

    let authors: Vec<String> = work
        .get("authorships")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    a.get("author")
                        .and_then(|au| au.get("display_name"))
                        .and_then(|v| v.as_str())
                })
                .map(collapse_ws)
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();

    let abstract_text = work
        .get("abstract_inverted_index")
        .and_then(reconstruct_openalex_abstract);

    let year = work
        .get("publication_year")
        .and_then(|v| v.as_i64())
        .map(|y| y as i32);

    let venue = work
        .get("primary_location")
        .and_then(|pl| pl.get("source"))
        .and_then(|s| s.get("display_name"))
        .and_then(|v| v.as_str())
        .map(collapse_ws)
        .filter(|s| !s.is_empty());

    let pdf_url = work
        .get("primary_location")
        .and_then(|pl| pl.get("pdf_url"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            work.get("best_oa_location")
                .and_then(|pl| pl.get("pdf_url"))
                .and_then(|v| v.as_str())
        })
        .or_else(|| {
            work.get("open_access")
                .and_then(|oa| oa.get("oa_url"))
                .and_then(|v| v.as_str())
                .filter(|u| u.to_ascii_lowercase().ends_with(".pdf"))
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let url = work
        .get("primary_location")
        .and_then(|pl| pl.get("landing_page_url"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| doi.as_ref().map(|d| format!("https://doi.org/{d}")))
        .or_else(|| openalex_id.clone());

    let is_open_access = work
        .get("open_access")
        .and_then(|oa| oa.get("is_oa"))
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || pdf_url.is_some();

    let citation_count = work
        .get("cited_by_count")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);
    let reference_count = work
        .get("referenced_works_count")
        .and_then(|v| v.as_i64())
        .or_else(|| {
            work.get("referenced_works")
                .and_then(|v| v.as_array())
                .map(|a| a.len() as i64)
        })
        .unwrap_or(0)
        .max(0);

    let external_id = openalex_id
        .clone()
        .or_else(|| doi.clone())
        .unwrap_or_else(|| title.clone());

    Some(PaperSearchResult {
        external_id,
        source_provider: AcademicProviderId::Openalex,
        sources: vec![AcademicProviderId::Openalex],
        title,
        authors,
        abstract_text,
        year,
        venue,
        doi,
        arxiv_id,
        openalex_id,
        s2_id: None,
        url,
        pdf_url,
        is_open_access,
        citation_count,
        reference_count,
        bibtex_raw: None,
        in_library_paper_id: None,
    })
}

fn parse_s2_paper(item: &serde_json::Value) -> Option<PaperSearchResult> {
    let title = item
        .get("title")
        .and_then(|v| v.as_str())
        .map(collapse_ws)
        .filter(|s| !s.is_empty())?;
    let s2_id = item
        .get("paperId")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let authors: Vec<String> = item
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|v| v.as_str()))
                .map(collapse_ws)
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let abstract_text = item
        .get("abstract")
        .and_then(|v| v.as_str())
        .map(collapse_ws)
        .filter(|s| !s.is_empty());
    let year = item.get("year").and_then(|v| v.as_i64()).map(|y| y as i32);
    let venue = item
        .get("venue")
        .and_then(|v| v.as_str())
        .map(collapse_ws)
        .filter(|s| !s.is_empty());
    let ext = item.get("externalIds");
    let doi = normalize_doi(ext.and_then(|e| e.get("DOI")).and_then(|v| v.as_str()));
    let arxiv_id = normalize_arxiv_id(ext.and_then(|e| e.get("ArXiv")).and_then(|v| v.as_str()));
    let url = item
        .get("url")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let pdf_url = item
        .get("openAccessPdf")
        .and_then(|o| o.get("url"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let is_open_access = item
        .get("isOpenAccess")
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
        || pdf_url.is_some();
    let citation_count = item
        .get("citationCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);
    let reference_count = item
        .get("referenceCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);

    let external_id = s2_id
        .clone()
        .or_else(|| doi.clone())
        .unwrap_or_else(|| title.clone());

    Some(PaperSearchResult {
        external_id,
        source_provider: AcademicProviderId::SemanticScholar,
        sources: vec![AcademicProviderId::SemanticScholar],
        title,
        authors,
        abstract_text,
        year,
        venue,
        doi,
        arxiv_id,
        openalex_id: None,
        s2_id,
        url,
        pdf_url,
        is_open_access,
        citation_count,
        reference_count,
        bibtex_raw: None,
        in_library_paper_id: None,
    })
}

fn parse_crossref_item(item: &serde_json::Value) -> Option<PaperSearchResult> {
    let title = item
        .get("title")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .map(collapse_ws)
        .filter(|s| !s.is_empty())?;
    let doi = normalize_doi(item.get("DOI").and_then(|v| v.as_str()));
    let authors: Vec<String> = item
        .get("author")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    let given = a.get("given").and_then(|v| v.as_str()).unwrap_or("").trim();
                    let family = a.get("family").and_then(|v| v.as_str()).unwrap_or("").trim();
                    let name = a.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
                    let full = if !given.is_empty() && !family.is_empty() {
                        format!("{given} {family}")
                    } else if !family.is_empty() {
                        family.to_string()
                    } else if !name.is_empty() {
                        name.to_string()
                    } else {
                        String::new()
                    };
                    if full.is_empty() { None } else { Some(full) }
                })
                .collect()
        })
        .unwrap_or_default();

    let abstract_text = item
        .get("abstract")
        .and_then(|v| v.as_str())
        .map(strip_xml_jats_tags)
        .filter(|s| !s.is_empty());

    let year = ["published-print", "published-online", "issued", "created"]
        .iter()
        .find_map(|key| {
            item.get(*key)
                .and_then(|d| d.get("date-parts"))
                .and_then(|dp| dp.as_array())
                .and_then(|outer| outer.first())
                .and_then(|inner| inner.as_array())
                .and_then(|parts| parts.first())
                .and_then(|y| y.as_i64())
                .map(|y| y as i32)
        });

    let venue = item
        .get("container-title")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|v| v.as_str())
        .map(collapse_ws)
        .filter(|s| !s.is_empty());

    let pdf_url = item
        .get("link")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter().find_map(|lnk| {
                let ct = lnk
                    .get("content-type")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if ct.eq_ignore_ascii_case("application/pdf") {
                    lnk.get("URL")
                        .and_then(|v| v.as_str())
                        .map(|u| u.trim().to_string())
                        .filter(|u| !u.is_empty())
                } else {
                    None
                }
            })
        });

    let url = item
        .get("URL")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| doi.as_ref().map(|d| format!("https://doi.org/{d}")));

    let citation_count = item
        .get("is-referenced-by-count")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);
    let reference_count = item
        .get("reference-count")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);

    let external_id = doi.clone().unwrap_or_else(|| title.clone());
    Some(PaperSearchResult {
        external_id,
        source_provider: AcademicProviderId::Crossref,
        sources: vec![AcademicProviderId::Crossref],
        title,
        authors,
        abstract_text,
        year,
        venue,
        doi,
        arxiv_id: None,
        openalex_id: None,
        s2_id: None,
        url,
        pdf_url: pdf_url.clone(),
        is_open_access: pdf_url.is_some(),
        citation_count,
        reference_count,
        bibtex_raw: None,
        in_library_paper_id: None,
    })
}

async fn search_arxiv(
    http: &reqwest::Client,
    endpoints: &ProviderEndpoints,
    query: &str,
    limit: u32,
) -> AppResult<Vec<PaperSearchResult>> {
    let mut url = reqwest::Url::parse(&endpoints.arxiv_base_url)
        .map_err(|e| AppError::invalid_input(format!("Invalid arXiv URL: {e}")))?;
    url.query_pairs_mut()
        .append_pair("search_query", &format!("all:{query}"))
        .append_pair("start", "0")
        .append_pair("max_results", &limit.to_string());
    let resp = get_with_retry(http, url.as_str(), &[], endpoints.max_retry_wait_ms).await?;
    let body = resp
        .text()
        .await
        .map_err(|e| AppError::network(format!("Failed reading arXiv response: {e}")))?;
    parse_arxiv_atom(&body)
}

async fn search_openalex(
    http: &reqwest::Client,
    endpoints: &ProviderEndpoints,
    query: &str,
    limit: u32,
) -> AppResult<Vec<PaperSearchResult>> {
    let mut url = reqwest::Url::parse(&endpoints.openalex_base_url)
        .map_err(|e| AppError::invalid_input(format!("Invalid OpenAlex URL: {e}")))?;
    url.query_pairs_mut()
        .append_pair("search", query)
        .append_pair("per-page", &limit.to_string());
    let resp = get_with_retry(http, url.as_str(), &[], endpoints.max_retry_wait_ms).await?;
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::json_invalid(format!("Invalid OpenAlex JSON: {e}")))?;
    let items = json
        .get("results")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items.iter().filter_map(parse_openalex_work).collect())
}

async fn search_s2(
    http: &reqwest::Client,
    endpoints: &ProviderEndpoints,
    s2_api_key: Option<&str>,
    query: &str,
    limit: u32,
) -> AppResult<Vec<PaperSearchResult>> {
    let base = endpoints.s2_base_url.trim_end_matches('/');
    let mut url = reqwest::Url::parse(&format!("{base}/paper/search"))
        .map_err(|e| AppError::invalid_input(format!("Invalid S2 URL: {e}")))?;
    url.query_pairs_mut()
        .append_pair("query", query)
        .append_pair("limit", &limit.to_string())
        .append_pair(
            "fields",
            "title,authors,abstract,year,venue,externalIds,url,openAccessPdf,isOpenAccess,citationCount,referenceCount",
        );
    let mut headers = Vec::new();
    if let Some(key) = s2_api_key.map(str::trim).filter(|s| !s.is_empty()) {
        headers.push(("x-api-key", key.to_string()));
    }
    let resp = get_with_retry(http, url.as_str(), &headers, endpoints.max_retry_wait_ms).await?;
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::json_invalid(format!("Invalid S2 JSON: {e}")))?;
    let items = json
        .get("data")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items.iter().filter_map(parse_s2_paper).collect())
}

async fn search_crossref(
    http: &reqwest::Client,
    endpoints: &ProviderEndpoints,
    query: &str,
    limit: u32,
) -> AppResult<Vec<PaperSearchResult>> {
    let mut url = reqwest::Url::parse(&endpoints.crossref_base_url)
        .map_err(|e| AppError::invalid_input(format!("Invalid Crossref URL: {e}")))?;
    url.query_pairs_mut()
        .append_pair("query", query)
        .append_pair("rows", &limit.to_string());
    let resp = get_with_retry(http, url.as_str(), &[], endpoints.max_retry_wait_ms).await?;
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::json_invalid(format!("Invalid Crossref JSON: {e}")))?;
    let items = json
        .get("message")
        .and_then(|m| m.get("items"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items.iter().filter_map(parse_crossref_item).collect())
}

fn title_fingerprint(title: &str, authors: &[String], year: Option<i32>) -> String {
    let norm_title: String = title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let first_author_last = authors
        .first()
        .and_then(|a| a.split_whitespace().last())
        .unwrap_or("")
        .to_lowercase();
    let y = year.map(|v| v.to_string()).unwrap_or_default();
    format!("{norm_title}|{first_author_last}|{y}")
}

pub fn merge_and_deduplicate_results(items: Vec<PaperSearchResult>) -> Vec<PaperSearchResult> {
    let mut out: Vec<PaperSearchResult> = Vec::new();
    let mut doi_idx: HashMap<String, usize> = HashMap::new();
    let mut arxiv_idx: HashMap<String, usize> = HashMap::new();
    let mut fp_idx: HashMap<String, usize> = HashMap::new();

    for mut item in items {
        item.doi = normalize_doi(item.doi.as_deref());
        item.arxiv_id = normalize_arxiv_id(item.arxiv_id.as_deref());
        let fp = title_fingerprint(&item.title, &item.authors, item.year);

        let existing = item
            .doi
            .as_ref()
            .and_then(|d| doi_idx.get(d).copied())
            .or_else(|| item.arxiv_id.as_ref().and_then(|a| arxiv_idx.get(a).copied()))
            .or_else(|| fp_idx.get(&fp).copied());

        if let Some(idx) = existing {
            let target = &mut out[idx];
            for src in item.sources {
                if !target.sources.contains(&src) {
                    target.sources.push(src);
                }
            }
            if target.authors.is_empty() && !item.authors.is_empty() {
                target.authors = item.authors;
            }
            if target.abstract_text.is_none() {
                target.abstract_text = item.abstract_text;
            }
            if target.year.is_none() {
                target.year = item.year;
            }
            if target.venue.is_none() {
                target.venue = item.venue;
            }
            if target.doi.is_none() {
                target.doi = item.doi.clone();
            }
            if target.arxiv_id.is_none() {
                target.arxiv_id = item.arxiv_id.clone();
            }
            if target.openalex_id.is_none() {
                target.openalex_id = item.openalex_id;
            }
            if target.s2_id.is_none() {
                target.s2_id = item.s2_id;
            }
            if target.url.is_none() {
                target.url = item.url;
            }
            if target.pdf_url.is_none() && item.pdf_url.is_some() {
                target.pdf_url = item.pdf_url;
            }
            target.is_open_access |= item.is_open_access || target.pdf_url.is_some();
            target.citation_count = target.citation_count.max(item.citation_count);
            target.reference_count = target.reference_count.max(item.reference_count);
            if let Some(ref d) = target.doi {
                doi_idx.insert(d.clone(), idx);
            }
            if let Some(ref a) = target.arxiv_id {
                arxiv_idx.insert(a.clone(), idx);
            }
        } else {
            let idx = out.len();
            if let Some(ref d) = item.doi {
                doi_idx.insert(d.clone(), idx);
            }
            if let Some(ref a) = item.arxiv_id {
                arxiv_idx.insert(a.clone(), idx);
            }
            fp_idx.insert(fp, idx);
            out.push(item);
        }
    }
    out
}

pub async fn search_papers_with_endpoints(
    state: &Arc<AppState>,
    input: PaperSearchInput,
    endpoints: &ProviderEndpoints,
) -> AppResult<PaperSearchResponse> {
    let query = input.query.trim();
    if query.is_empty() {
        return Err(AppError::invalid_input("Search query cannot be empty"));
    }
    let limit = input.limit.unwrap_or(15).clamp(1, 50);

    let selected: Vec<AcademicProviderId> = match input.providers {
        Some(ref list) if !list.is_empty() => {
            let mut uniq = Vec::new();
            let mut seen = HashSet::new();
            for p in list {
                if seen.insert(*p) {
                    uniq.push(*p);
                }
            }
            uniq
        }
        _ => vec![
            AcademicProviderId::Arxiv,
            AcademicProviderId::Openalex,
            AcademicProviderId::SemanticScholar,
            AcademicProviderId::Crossref,
        ],
    };

    let s2_api_key = state
        .secrets
        .get(S2_API_KEY_SECRET_NAME)
        .ok()
        .flatten();
    let http = build_provider_http()?;

    let want_arxiv = selected.contains(&AcademicProviderId::Arxiv);
    let want_oa = selected.contains(&AcademicProviderId::Openalex);
    let want_s2 = selected.contains(&AcademicProviderId::SemanticScholar);
    let want_cr = selected.contains(&AcademicProviderId::Crossref);

    let (arxiv_res, oa_res, s2_res, cr_res) = tokio::join!(
        async {
            if want_arxiv {
                Some(search_arxiv(&http, endpoints, query, limit).await)
            } else {
                None
            }
        },
        async {
            if want_oa {
                Some(search_openalex(&http, endpoints, query, limit).await)
            } else {
                None
            }
        },
        async {
            if want_s2 {
                Some(search_s2(&http, endpoints, s2_api_key.as_deref(), query, limit).await)
            } else {
                None
            }
        },
        async {
            if want_cr {
                Some(search_crossref(&http, endpoints, query, limit).await)
            } else {
                None
            }
        }
    );

    let mut statuses = Vec::new();
    let mut raw_results = Vec::new();

    for (prov, res_opt) in [
        (AcademicProviderId::Arxiv, arxiv_res),
        (AcademicProviderId::Openalex, oa_res),
        (AcademicProviderId::SemanticScholar, s2_res),
        (AcademicProviderId::Crossref, cr_res),
    ] {
        if let Some(res) = res_opt {
            match res {
                Ok(items) => {
                    statuses.push(ProviderSearchStatus {
                        provider: prov,
                        ok: true,
                        result_count: items.len(),
                        error_code: None,
                        message: None,
                    });
                    raw_results.extend(items);
                }
                Err(err) => {
                    statuses.push(ProviderSearchStatus {
                        provider: prov,
                        ok: false,
                        result_count: 0,
                        error_code: Some(err.code.to_string()),
                        message: Some(err.message),
                    });
                }
            }
        }
    }

    let mut merged = merge_and_deduplicate_results(raw_results);

    // Filter
    if let Some(yf) = input.year_from {
        merged.retain(|r| r.year.is_some_and(|y| y >= yf));
    }
    if let Some(yt) = input.year_to {
        merged.retain(|r| r.year.is_some_and(|y| y <= yt));
    }
    if input.open_access_only == Some(true) {
        merged.retain(|r| r.is_open_access || r.pdf_url.is_some());
    }

    // Sort
    match input.sort_by.as_deref() {
        Some("citations") => merged.sort_by_key(|b| std::cmp::Reverse(b.citation_count)),
        Some("year") => merged.sort_by_key(|b| std::cmp::Reverse(b.year.unwrap_or(0))),
        _ => {}
    }

    // Populate inLibraryPaperId
    {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        for r in &mut merged {
            r.in_library_paper_id = find_existing_paper_id(
                &conn,
                r.doi.as_deref(),
                r.arxiv_id.as_deref(),
                Some(&r.title),
                r.year,
            )?;
        }
    }

    Ok(PaperSearchResponse {
        results: merged,
        provider_statuses: statuses,
    })
}

pub async fn research_paper_search(
    state: &Arc<AppState>,
    input: PaperSearchInput,
) -> AppResult<PaperSearchResponse> {
    search_papers_with_endpoints(state, input, &ProviderEndpoints::default()).await
}

pub enum ParsedIdentifier {
    Doi(String),
    Arxiv(String),
}

pub fn parse_paper_identifier(raw: &str) -> AppResult<ParsedIdentifier> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("Paper identifier cannot be empty"));
    }
    let lower = trimmed.to_ascii_lowercase();
    if (lower.contains("arxiv.org") || lower.starts_with("arxiv:"))
        && let Some(aid) = normalize_arxiv_id(Some(trimmed))
    {
        return Ok(ParsedIdentifier::Arxiv(aid));
    }
    if (lower.contains("doi.org/") || lower.starts_with("doi:"))
        && let Some(doi) = normalize_doi(Some(trimmed))
    {
        return Ok(ParsedIdentifier::Doi(doi));
    }
    // Check DOI pattern: 10.<digits>/<suffix>
    if let Some(after_10) = trimmed.strip_prefix("10.")
        && let Some((reg, suffix)) = after_10.split_once('/')
        && (4..=9).contains(&reg.len())
        && reg.chars().all(|c| c.is_ascii_digit())
        && !suffix.trim().is_empty()
    {
        return Ok(ParsedIdentifier::Doi(trimmed.to_ascii_lowercase()));
    }
    // Check new-style arXiv ID: YYMM.NNNNN(vN)?
    let without_ver = normalize_arxiv_id(Some(trimmed)).unwrap_or_default();
    if let Some((left, right)) = without_ver.split_once('.')
        && left.len() == 4
        && left.chars().all(|c| c.is_ascii_digit())
        && (4..=5).contains(&right.len())
        && right.chars().all(|c| c.is_ascii_digit())
    {
        return Ok(ParsedIdentifier::Arxiv(without_ver));
    }
    // Check old-style arXiv ID: cs/0601001 or hep-th/9901001
    if let Some((cat, num)) = without_ver.split_once('/')
        && !cat.is_empty()
        && cat.chars().all(|c| c.is_ascii_lowercase() || c == '-')
        && num.len() == 7
        && num.chars().all(|c| c.is_ascii_digit())
    {
        return Ok(ParsedIdentifier::Arxiv(without_ver));
    }

    Err(AppError::invalid_input(format!(
        "Unrecognized DOI or arXiv identifier: {trimmed}"
    )))
}

pub async fn lookup_by_identifier_with_endpoints(
    state: &Arc<AppState>,
    identifier: &str,
    endpoints: &ProviderEndpoints,
) -> AppResult<PaperSearchResult> {
    let parsed = parse_paper_identifier(identifier)?;
    let http = build_provider_http()?;
    let s2_api_key = state
        .secrets
        .get(S2_API_KEY_SECRET_NAME)
        .ok()
        .flatten();
    let mut s2_headers = Vec::new();
    if let Some(key) = s2_api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        s2_headers.push(("x-api-key", key.to_string()));
    }

    let candidates: Vec<PaperSearchResult> = match parsed {
        ParsedIdentifier::Doi(doi) => {
            let cr_url = format!(
                "{}/{}",
                endpoints.crossref_base_url.trim_end_matches('/'),
                doi
            );
            let oa_url = format!(
                "{}/https://doi.org/{}",
                endpoints.openalex_base_url.trim_end_matches('/'),
                doi
            );
            let s2_url = format!(
                "{}/paper/DOI:{}?fields=title,authors,abstract,year,venue,externalIds,url,openAccessPdf,isOpenAccess,citationCount,referenceCount",
                endpoints.s2_base_url.trim_end_matches('/'),
                doi
            );

            let (cr_r, oa_r, s2_r) = tokio::join!(
                async {
                    let resp =
                        get_with_retry(&http, &cr_url, &[], endpoints.max_retry_wait_ms).await.ok()?;
                    let j: serde_json::Value = resp.json().await.ok()?;
                    j.get("message").and_then(parse_crossref_item)
                },
                async {
                    let resp =
                        get_with_retry(&http, &oa_url, &[], endpoints.max_retry_wait_ms).await.ok()?;
                    let j: serde_json::Value = resp.json().await.ok()?;
                    parse_openalex_work(&j)
                },
                async {
                    let resp =
                        get_with_retry(&http, &s2_url, &s2_headers, endpoints.max_retry_wait_ms).await.ok()?;
                    let j: serde_json::Value = resp.json().await.ok()?;
                    parse_s2_paper(&j)
                }
            );
            [cr_r, oa_r, s2_r].into_iter().flatten().collect()
        }
        ParsedIdentifier::Arxiv(aid) => {
            let mut ax_url = reqwest::Url::parse(&endpoints.arxiv_base_url)
                .map_err(|e| AppError::invalid_input(format!("Invalid arXiv URL: {e}")))?;
            ax_url.query_pairs_mut().append_pair("id_list", &aid);

            let s2_url = format!(
                "{}/paper/ARXIV:{}?fields=title,authors,abstract,year,venue,externalIds,url,openAccessPdf,isOpenAccess,citationCount,referenceCount",
                endpoints.s2_base_url.trim_end_matches('/'),
                aid
            );

            let (ax_r, s2_r) = tokio::join!(
                async {
                    let resp =
                        get_with_retry(&http, ax_url.as_str(), &[], endpoints.max_retry_wait_ms)
                            .await
                            .ok()?;
                    let body = resp.text().await.ok()?;
                    parse_arxiv_atom(&body).ok()?.into_iter().next()
                },
                async {
                    let resp =
                        get_with_retry(&http, &s2_url, &s2_headers, endpoints.max_retry_wait_ms)
                            .await
                            .ok()?;
                    let j: serde_json::Value = resp.json().await.ok()?;
                    parse_s2_paper(&j)
                }
            );
            [ax_r, s2_r].into_iter().flatten().collect()
        }
    };

    merge_and_deduplicate_results(candidates)
        .into_iter()
        .next()
        .ok_or_else(|| {
            AppError::http(format!(
                "No paper metadata found for identifier: {identifier}"
            ))
        })
}

pub async fn import_by_identifier_with_endpoints<F>(
    state: &Arc<AppState>,
    identifier: &str,
    project_id: Option<String>,
    download_pdf: Option<bool>,
    endpoints: &ProviderEndpoints,
    on_event: F,
) -> AppResult<PaperView>
where
    F: Fn(PaperIngestEvent) + Send + Sync + 'static,
{
    let meta = lookup_by_identifier_with_endpoints(state, identifier, endpoints).await?;
    let paper = {
        let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let (paper, _) = create_or_dedup_paper(
            &conn,
            PaperCreateInput {
                project_id,
                role: None,
                title: meta.title,
                authors: Some(meta.authors),
                abstract_text: meta.abstract_text,
                year: meta.year,
                venue: meta.venue,
                doi: meta.doi,
                arxiv_id: meta.arxiv_id,
                openalex_id: meta.openalex_id,
                s2_id: meta.s2_id,
                url: meta.url,
                pdf_url: meta.pdf_url.clone(),
                is_open_access: Some(meta.is_open_access),
                citation_count: Some(meta.citation_count),
                reference_count: Some(meta.reference_count),
                bibtex_raw: meta.bibtex_raw,
                tags: None,
                source_provider: Some(meta.source_provider.as_str().to_string()),
            },
        )?;
        paper
    };

    if download_pdf == Some(true) && paper.material_id.is_none() && paper.pdf_url.is_some() {
        return research_paper_ingest_pdf(state, &paper.id, None, None, on_event).await;
    }

    on_event(PaperIngestEvent::Ready {
        paper: paper.clone(),
    });
    Ok(paper)
}

pub async fn research_paper_import_by_identifier<F>(
    state: &Arc<AppState>,
    identifier: &str,
    project_id: Option<String>,
    download_pdf: Option<bool>,
    on_event: F,
) -> AppResult<PaperView>
where
    F: Fn(PaperIngestEvent) + Send + Sync + 'static,
{
    import_by_identifier_with_endpoints(
        state,
        identifier,
        project_id,
        download_pdf,
        &ProviderEndpoints::default(),
        on_event,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::llm::gateway::LlmGateway;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;
    use std::sync::Mutex;
    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn search_deduplicates_across_providers_and_degrades_gracefully_on_429() {
        let server = MockServer::start().await;

        let arxiv_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:arxiv="http://arxiv.org/schemas/atom">
  <entry>
    <id>http://arxiv.org/abs/1706.03762v7</id>
    <published>2017-06-12T17:57:34Z</published>
    <title>Attention Is All You Need</title>
    <summary>The dominant sequence transduction models...</summary>
    <author><name>Ashish Vaswani</name></author>
    <link rel="alternate" type="text/html" href="http://arxiv.org/abs/1706.03762v7"/>
    <link title="pdf" type="application/pdf" href="http://arxiv.org/pdf/1706.03762v7"/>
    <arxiv:doi>10.5555/3295222.3295349</arxiv:doi>
  </entry>
</feed>"#;

        let openalex_json = serde_json::json!({
            "results": [{
                "id": "https://openalex.org/W2626778328",
                "title": "Attention Is All You Need",
                "doi": "https://doi.org/10.5555/3295222.3295349",
                "publication_year": 2017,
                "cited_by_count": 98000,
                "referenced_works_count": 40,
                "authorships": [{"author": {"display_name": "Ashish Vaswani"}}],
                "abstract_inverted_index": {"Dominant": [0], "sequence": [1], "transduction": [2]},
                "open_access": {"is_oa": true, "oa_url": "https://arxiv.org/pdf/1706.03762.pdf"},
                "primary_location": {
                    "pdf_url": "https://arxiv.org/pdf/1706.03762.pdf",
                    "source": {"display_name": "NeurIPS"}
                }
            }]
        });

        let crossref_json = serde_json::json!({
            "message": {
                "items": [{
                    "DOI": "10.5555/3295222.3295349",
                    "title": ["Attention Is All You Need"],
                    "author": [{"given": "Ashish", "family": "Vaswani"}],
                    "abstract": "<jats:p>Sequence <jats:italic>transduction</jats:italic>.</jats:p>",
                    "published-print": {"date-parts": [[2017]]},
                    "container-title": ["NeurIPS"],
                    "is-referenced-by-count": 50000,
                    "reference-count": 35
                }]
            }
        });

        Mock::given(method("GET"))
            .and(path("/arxiv"))
            .respond_with(ResponseTemplate::new(200).set_body_string(arxiv_xml))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/openalex"))
            .respond_with(ResponseTemplate::new(200).set_body_json(openalex_json))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/s2/paper/search"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/crossref"))
            .respond_with(ResponseTemplate::new(200).set_body_json(crossref_json))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = reqwest::Client::new();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::with_dirs(None, Some(dir.path().to_path_buf()))),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });

        let endpoints = ProviderEndpoints {
            arxiv_base_url: format!("{}/arxiv", server.uri()),
            openalex_base_url: format!("{}/openalex", server.uri()),
            s2_base_url: format!("{}/s2", server.uri()),
            crossref_base_url: format!("{}/crossref", server.uri()),
            max_retry_wait_ms: 10,
        };

        let resp = search_papers_with_endpoints(
            &state,
            PaperSearchInput {
                query: "Attention Is All You Need".to_string(),
                ..Default::default()
            },
            &endpoints,
        )
        .await
        .unwrap();

        assert_eq!(resp.results.len(), 1);
        let r = &resp.results[0];
        assert_eq!(r.sources.len(), 3);
        assert_eq!(r.citation_count, 98_000);
        assert_eq!(r.arxiv_id.as_deref(), Some("1706.03762"));
        assert_eq!(r.openalex_id.as_deref(), Some("https://openalex.org/W2626778328"));

        let s2_status = resp
            .provider_statuses
            .iter()
            .find(|s| s.provider == AcademicProviderId::SemanticScholar)
            .unwrap();
        assert!(!s2_status.ok);
        assert_eq!(s2_status.error_code.as_deref(), Some("rate_limited"));
    }

    #[test]
    fn parse_paper_identifier_handles_uppercase_arxiv_version() {
        assert_eq!(
            normalize_arxiv_id(Some("1706.03762V2")).as_deref(),
            Some("1706.03762")
        );
        match parse_paper_identifier("1706.03762V2").unwrap() {
            ParsedIdentifier::Arxiv(id) => assert_eq!(id, "1706.03762"),
            ParsedIdentifier::Doi(_) => panic!("expected arxiv"),
        }
        match parse_paper_identifier("arXiv:hep-th/9901001V3").unwrap() {
            ParsedIdentifier::Arxiv(id) => assert_eq!(id, "hep-th/9901001"),
            ParsedIdentifier::Doi(_) => panic!("expected arxiv"),
        }
    }
}
