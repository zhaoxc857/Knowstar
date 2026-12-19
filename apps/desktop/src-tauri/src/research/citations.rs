use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rusqlite::{Connection, params, params_from_iter, types::Value as SqlValue};
use tokio::time::sleep;
use uuid::Uuid;

use crate::db::now_millis;
use crate::error::{AppError, AppResult};
use crate::research::library::{
    LocalPaperLookupIndex, S2_API_KEY_SECRET_NAME, load_papers_by_ids, normalize_arxiv_id,
    normalize_doi, research_paper_get, research_project_get,
};
use crate::research::providers::{ProviderEndpoints, encode_url_path_identifier};
use crate::research::types::{
    CitationEdgeKind, CitationGraphEdge, CitationGraphFetchInput, CitationGraphNode,
    CitationGraphViewData, PaperReadStatus, PaperView,
};
use crate::state::AppState;

const CITATION_CACHE_TTL_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone)]
struct CitationTargetRecord {
    external_id: String,
    title: String,
    year: Option<i32>,
    authors: Vec<String>,
    doi: Option<String>,
    arxiv_id: Option<String>,
    url: Option<String>,
    pdf_url: Option<String>,
    abstract_text: Option<String>,
    citation_count: i64,
    edge_kind: CitationEdgeKind,
}

fn paper_node_status(paper: &PaperView) -> &'static str {
    if paper.read_status == PaperReadStatus::Finished {
        "finished"
    } else if paper.material_id.is_some() {
        "in_library_pdf"
    } else {
        "metadata_only"
    }
}

fn short_openalex_id(raw: &str) -> String {
    raw.trim()
        .rsplit('/')
        .next()
        .unwrap_or(raw.trim())
        .to_string()
}

static SHARED_CITATION_HTTP: OnceLock<reqwest::Client> = OnceLock::new();

fn build_citation_http() -> AppResult<reqwest::Client> {
    crate::http_client_builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .user_agent("KnowStar/1.0 (mailto:support@knowstar.dev)")
        .build()
        .map_err(|e| AppError::network(format!("Failed building citation HTTP client: {e}")))
}

fn shared_citation_http() -> AppResult<&'static reqwest::Client> {
    if let Some(client) = SHARED_CITATION_HTTP.get() {
        return Ok(client);
    }
    let built = build_citation_http()?;
    Ok(SHARED_CITATION_HTTP.get_or_init(|| built))
}

async fn citation_get_json(
    http: &reqwest::Client,
    url: &str,
    s2_api_key: Option<&str>,
    max_retry_wait_ms: u64,
) -> AppResult<serde_json::Value> {
    let mut last_err: Option<AppError> = None;
    for attempt in 0..3u32 {
        let mut req = http.get(url);
        if let Some(key) = s2_api_key.map(str::trim).filter(|s| !s.is_empty()) {
            req = req.header("x-api-key", key);
        }
        match req.send().await {
            Ok(resp) => {
                let status = resp.status().as_u16();
                if status == 429 || status == 503 {
                    let retry_ms = resp
                        .headers()
                        .get(reqwest::header::RETRY_AFTER)
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .map(|secs| secs.saturating_mul(1000))
                        .unwrap_or_else(|| 300u64.saturating_mul(1u64 << attempt))
                        .min(max_retry_wait_ms);
                    last_err = Some(if status == 429 {
                        AppError::rate_limited(format!("Citation API 429 on {url}"))
                    } else {
                        AppError::http(format!("Citation API 503 on {url}"))
                    });
                    if attempt < 2 {
                        sleep(Duration::from_millis(retry_ms)).await;
                        continue;
                    }
                    break;
                }
                if !resp.status().is_success() {
                    return Err(AppError::http(format!(
                        "Citation API HTTP {status} on {url}"
                    )));
                }
                return resp
                    .json()
                    .await
                    .map_err(|e| AppError::json_invalid(format!("Invalid citation JSON: {e}")));
            }
            Err(e) => {
                last_err = Some(AppError::network(format!("Citation request failed: {e}")));
                if attempt < 2 {
                    sleep(Duration::from_millis(
                        (250u64.saturating_mul(1u64 << attempt)).min(max_retry_wait_ms),
                    ))
                    .await;
                    continue;
                }
                break;
            }
        }
    }
    Err(last_err.unwrap_or_else(|| AppError::network("Citation request failed")))
}

async fn resolve_external_ids_for_paper(
    http: &reqwest::Client,
    paper: &PaperView,
    endpoints: &ProviderEndpoints,
    s2_api_key: Option<&str>,
) -> (Option<String>, Option<String>) {
    let mut openalex_id = paper.openalex_id.clone();
    let mut s2_id = paper.s2_id.clone();

    if openalex_id.is_none() {
        let oa_base = endpoints.openalex_base_url.trim_end_matches('/');
        if let Some(ref doi) = paper.doi
            && let Ok(enc_doi) = encode_url_path_identifier(doi, true)
        {
            let url = format!("{oa_base}/https://doi.org/{enc_doi}");
            if let Ok(json) = citation_get_json(http, &url, None, endpoints.max_retry_wait_ms).await
                && let Some(id) = json.get("id").and_then(|v| v.as_str())
            {
                openalex_id = Some(id.to_string());
            }
        }
        if openalex_id.is_none()
            && let Ok(mut url) = reqwest::Url::parse(oa_base)
        {
            url.query_pairs_mut()
                .append_pair("search", &paper.title)
                .append_pair("per-page", "3");
            if let Ok(json) =
                citation_get_json(http, url.as_str(), None, endpoints.max_retry_wait_ms).await
                && let Some(results) = json.get("results").and_then(|v| v.as_array())
            {
                let target_title = paper.title.trim().to_lowercase();
                for w in results {
                    let wt = w
                        .get("title")
                        .or_else(|| w.get("display_name"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim()
                        .to_lowercase();
                    if (wt == target_title || results.len() == 1)
                        && let Some(id) = w.get("id").and_then(|v| v.as_str())
                    {
                        openalex_id = Some(id.to_string());
                        break;
                    }
                }
            }
        }
    }

    if s2_id.is_none() {
        let s2_base = endpoints.s2_base_url.trim_end_matches('/');
        let lookup = if let Some(ref doi) = paper.doi {
            encode_url_path_identifier(doi, true)
                .ok()
                .map(|enc| format!("{s2_base}/paper/DOI:{enc}?fields=paperId"))
        } else {
            paper
                .arxiv_id
                .as_deref()
                .and_then(|aid| encode_url_path_identifier(aid, true).ok())
                .map(|enc| format!("{s2_base}/paper/ARXIV:{enc}?fields=paperId"))
        };
        if let Some(url) = lookup
            && let Ok(json) =
                citation_get_json(http, &url, s2_api_key, endpoints.max_retry_wait_ms).await
            && let Some(id) = json.get("paperId").and_then(|v| v.as_str())
        {
            s2_id = Some(id.to_string());
        }
    }

    (openalex_id, s2_id)
}

fn parse_s2_citation_target(
    wrapper: &serde_json::Value,
    inner_key: &str,
    edge_kind: CitationEdgeKind,
) -> Option<CitationTargetRecord> {
    let p = wrapper.get(inner_key).unwrap_or(wrapper);
    let title = p
        .get("title")
        .and_then(|v| v.as_str())
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())?;
    let s2_id = p
        .get("paperId")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let ext = p.get("externalIds");
    let doi = normalize_doi(ext.and_then(|e| e.get("DOI")).and_then(|v| v.as_str()));
    let arxiv_id = normalize_arxiv_id(ext.and_then(|e| e.get("ArXiv")).and_then(|v| v.as_str()));
    let external_id = s2_id
        .or_else(|| doi.clone())
        .or_else(|| arxiv_id.clone())
        .unwrap_or_else(|| format!("title:{}", title.to_lowercase()));
    let authors: Vec<String> = p
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|v| v.as_str()))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let year = p.get("year").and_then(|v| v.as_i64()).map(|y| y as i32);
    let url = p
        .get("url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| doi.as_ref().map(|d| format!("https://doi.org/{d}")));
    let pdf_url = p
        .get("openAccessPdf")
        .and_then(|o| o.get("url"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let abstract_text = p
        .get("abstract")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let citation_count = p
        .get("citationCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);

    Some(CitationTargetRecord {
        external_id,
        title,
        year,
        authors,
        doi,
        arxiv_id,
        url,
        pdf_url,
        abstract_text,
        citation_count,
        edge_kind,
    })
}

fn parse_openalex_citation_target(
    w: &serde_json::Value,
    edge_kind: CitationEdgeKind,
) -> Option<CitationTargetRecord> {
    let title = w
        .get("title")
        .or_else(|| w.get("display_name"))
        .and_then(|v| v.as_str())
        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())?;
    let oa_id = w
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let doi = normalize_doi(
        w.get("doi")
            .and_then(|v| v.as_str())
            .or_else(|| w.get("ids").and_then(|i| i.get("doi")).and_then(|v| v.as_str())),
    );
    let arxiv_id = normalize_arxiv_id(
        w.get("ids")
            .and_then(|i| i.get("arxiv"))
            .and_then(|v| v.as_str()),
    );
    let external_id = oa_id
        .clone()
        .or_else(|| doi.clone())
        .unwrap_or_else(|| format!("title:{}", title.to_lowercase()));
    let authors: Vec<String> = w
        .get("authorships")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    a.get("author")
                        .and_then(|au| au.get("display_name"))
                        .and_then(|v| v.as_str())
                })
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let year = w
        .get("publication_year")
        .and_then(|v| v.as_i64())
        .map(|y| y as i32);
    let pdf_url = w
        .get("primary_location")
        .and_then(|pl| pl.get("pdf_url"))
        .and_then(|v| v.as_str())
        .or_else(|| {
            w.get("best_oa_location")
                .and_then(|pl| pl.get("pdf_url"))
                .and_then(|v| v.as_str())
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let url = doi
        .as_ref()
        .map(|d| format!("https://doi.org/{d}"))
        .or(oa_id);
    let citation_count = w
        .get("cited_by_count")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);

    Some(CitationTargetRecord {
        external_id,
        title,
        year,
        authors,
        doi,
        arxiv_id,
        url,
        pdf_url,
        abstract_text: None,
        citation_count,
        edge_kind,
    })
}

async fn fetch_edges_for_paper(
    http: &reqwest::Client,
    paper: &PaperView,
    endpoints: &ProviderEndpoints,
    s2_api_key: Option<&str>,
) -> Vec<CitationTargetRecord> {
    let mut records = Vec::new();
    let mut seen_keys: HashSet<(String, &'static str)> = HashSet::new();

    if let Some(ref s2_id) = paper.s2_id
        && let Ok(enc_s2) = encode_url_path_identifier(s2_id, false)
    {
        let s2_base = endpoints.s2_base_url.trim_end_matches('/');
        let fields = "title,authors,year,externalIds,url,openAccessPdf,citationCount,abstract";
        let refs_url = format!("{s2_base}/paper/{enc_s2}/references?fields={fields}&limit=40");
        let cits_url = format!("{s2_base}/paper/{enc_s2}/citations?fields={fields}&limit=40");
        let (refs_res, cits_res) = tokio::join!(
            citation_get_json(http, &refs_url, s2_api_key, endpoints.max_retry_wait_ms),
            citation_get_json(http, &cits_url, s2_api_key, endpoints.max_retry_wait_ms)
        );
        if let Ok(json) = refs_res
            && let Some(data) = json.get("data").and_then(|v| v.as_array())
        {
            for item in data {
                if let Some(rec) = parse_s2_citation_target(item, "citedPaper", CitationEdgeKind::Cites)
                    && seen_keys.insert((rec.external_id.clone(), rec.edge_kind.as_str()))
                {
                    records.push(rec);
                }
            }
        }
        if let Ok(json) = cits_res
            && let Some(data) = json.get("data").and_then(|v| v.as_array())
        {
            for item in data {
                if let Some(rec) =
                    parse_s2_citation_target(item, "citingPaper", CitationEdgeKind::CitedBy)
                    && seen_keys.insert((rec.external_id.clone(), rec.edge_kind.as_str()))
                {
                    records.push(rec);
                }
            }
        }
    }

    if let Some(ref oa_id) = paper.openalex_id {
        let oa_base = endpoints.openalex_base_url.trim_end_matches('/');
        let short_id = short_openalex_id(oa_id);

        if records.iter().all(|r| r.edge_kind != CitationEdgeKind::CitedBy)
            && let Ok(mut cits_url) = reqwest::Url::parse(oa_base)
        {
            cits_url
                .query_pairs_mut()
                .append_pair("filter", &format!("cites:{short_id}"))
                .append_pair("per-page", "30");
            if let Ok(json) =
                citation_get_json(http, cits_url.as_str(), None, endpoints.max_retry_wait_ms).await
                && let Some(results) = json.get("results").and_then(|v| v.as_array())
            {
                for w in results {
                    if let Some(rec) = parse_openalex_citation_target(w, CitationEdgeKind::CitedBy)
                        && seen_keys.insert((rec.external_id.clone(), rec.edge_kind.as_str()))
                    {
                        records.push(rec);
                    }
                }
            }
        }

        if records.iter().all(|r| r.edge_kind != CitationEdgeKind::Cites)
            && let Ok(enc_short) = encode_url_path_identifier(&short_id, false)
        {
            let work_url = format!("{oa_base}/{enc_short}");
            if let Ok(work_json) =
                citation_get_json(http, &work_url, None, endpoints.max_retry_wait_ms).await
                && let Some(ref_ids) = work_json.get("referenced_works").and_then(|v| v.as_array())
            {
                let short_refs: Vec<String> = ref_ids
                    .iter()
                    .filter_map(|v| v.as_str())
                    .take(25)
                    .map(short_openalex_id)
                    .collect();
                if !short_refs.is_empty()
                    && let Ok(mut refs_url) = reqwest::Url::parse(oa_base)
                {
                    refs_url
                        .query_pairs_mut()
                        .append_pair("filter", &format!("openalex_id:{}", short_refs.join("|")))
                        .append_pair("per-page", "25");
                    if let Ok(json) = citation_get_json(
                        http,
                        refs_url.as_str(),
                        None,
                        endpoints.max_retry_wait_ms,
                    )
                    .await
                        && let Some(results) = json.get("results").and_then(|v| v.as_array())
                    {
                        for w in results {
                            if let Some(rec) =
                                parse_openalex_citation_target(w, CitationEdgeKind::Cites)
                                && seen_keys
                                    .insert((rec.external_id.clone(), rec.edge_kind.as_str()))
                            {
                                records.push(rec);
                            }
                        }
                    }
                }
            }
        }
    }

    records
}

fn collect_seed_papers(
    conn: &Connection,
    paper_id: Option<&str>,
    project_id: Option<&str>,
) -> AppResult<Vec<PaperView>> {
    let mut seeds = Vec::new();
    let mut seen = HashSet::new();
    if let Some(pid) = paper_id.map(str::trim).filter(|s| !s.is_empty()) {
        let p = research_paper_get(conn, pid)?;
        if seen.insert(p.id.clone()) {
            seeds.push(p);
        }
    } else if let Some(proj_id) = project_id.map(str::trim).filter(|s| !s.is_empty()) {
        let _ = research_project_get(conn, proj_id)?;
        let mut stmt = conn.prepare(
            "SELECT rpp.paper_id
             FROM research_project_paper rpp
             JOIN paper p ON p.id = rpp.paper_id AND p.deleted_at IS NULL
             WHERE rpp.project_id = ?1
             ORDER BY rpp.added_at ASC",
        )?;
        let ids: Vec<String> = stmt
            .query_map([proj_id], |r| r.get::<_, String>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let papers_by_id = load_papers_by_ids(conn, &ids)?;
        for id in ids {
            if seen.insert(id.clone())
                && let Some(p) = papers_by_id.get(&id)
            {
                seeds.push(p.clone());
            }
        }
    }
    Ok(seeds)
}

#[derive(Debug)]
struct CachedEdgeRow {
    id: String,
    target_paper_id: Option<String>,
    target_external_id: String,
    target_title: String,
    target_year: Option<i32>,
    target_authors_json: String,
    target_doi: Option<String>,
    target_arxiv_id: Option<String>,
    target_url: Option<String>,
    target_pdf_url: Option<String>,
    target_abstract: Option<String>,
    target_citation_count: i64,
    edge_kind: CitationEdgeKind,
    fetched_at: i64,
}

fn load_edges_for_sources(
    conn: &Connection,
    source_ids: &[String],
) -> AppResult<HashMap<String, Vec<CachedEdgeRow>>> {
    let mut unique_ids: Vec<String> = source_ids
        .iter()
        .filter(|s| !s.is_empty())
        .cloned()
        .collect();
    unique_ids.sort_unstable();
    unique_ids.dedup();
    if unique_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut out: HashMap<String, Vec<CachedEdgeRow>> = HashMap::with_capacity(unique_ids.len());
    for batch in unique_ids.chunks(200) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT source_paper_id, id, target_paper_id, target_external_id, target_title,
                    target_year, target_authors_json, target_doi, target_arxiv_id,
                    target_url, target_pdf_url, target_abstract, target_citation_count,
                    edge_kind, fetched_at
             FROM paper_citation_edge
             WHERE source_paper_id IN ({placeholders})
             ORDER BY source_paper_id ASC, target_citation_count DESC, target_title ASC, id ASC"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            let source_id: String = r.get(0)?;
            let kind_raw: String = r.get(13)?;
            Ok((
                source_id,
                CachedEdgeRow {
                    id: r.get(1)?,
                    target_paper_id: r.get(2)?,
                    target_external_id: r.get(3)?,
                    target_title: r.get(4)?,
                    target_year: r.get(5)?,
                    target_authors_json: r.get(6)?,
                    target_doi: r.get(7)?,
                    target_arxiv_id: r.get(8)?,
                    target_url: r.get(9)?,
                    target_pdf_url: r.get(10)?,
                    target_abstract: r.get(11)?,
                    target_citation_count: r.get(12)?,
                    edge_kind: CitationEdgeKind::from_db(&kind_raw)
                        .unwrap_or(CitationEdgeKind::Cites),
                    fetched_at: r.get(14)?,
                },
            ))
        })?;
        for r in rows {
            let (source_id, edge) = r?;
            out.entry(source_id).or_default().push(edge);
        }
    }
    Ok(out)
}

fn load_latest_edge_fetch_times(
    conn: &Connection,
    seeds: &[PaperView],
) -> AppResult<HashMap<String, i64>> {
    let mut unique_ids: Vec<String> = seeds.iter().map(|s| s.id.clone()).collect();
    unique_ids.sort_unstable();
    unique_ids.dedup();
    if unique_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut out = HashMap::with_capacity(unique_ids.len());
    for batch in unique_ids.chunks(200) {
        let placeholders = vec!["?"; batch.len()].join(", ");
        let bind: Vec<SqlValue> = batch.iter().cloned().map(SqlValue::Text).collect();
        let sql = format!(
            "SELECT source_paper_id, MAX(fetched_at)
             FROM paper_citation_edge
             WHERE source_paper_id IN ({placeholders})
             GROUP BY source_paper_id"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(bind), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?))
        })?;
        for r in rows {
            let (sid, ts_opt) = r?;
            if let Some(ts) = ts_opt {
                out.insert(sid, ts);
            }
        }
    }
    Ok(out)
}

pub fn research_citation_graph_get(
    conn: &Connection,
    paper_id: Option<&str>,
    project_id: Option<&str>,
) -> AppResult<CitationGraphViewData> {
    let seeds = collect_seed_papers(conn, paper_id, project_id)?;
    if seeds.is_empty() {
        return Ok(CitationGraphViewData {
            nodes: Vec::new(),
            edges: Vec::new(),
            cached_at: None,
        });
    }

    let lookup = LocalPaperLookupIndex::load(conn)?;
    let mut nodes_by_id: HashMap<String, CitationGraphNode> = HashMap::new();
    let mut paper_id_to_node_id: HashMap<String, String> = HashMap::new();
    let mut ext_to_node_id: HashMap<String, String> = HashMap::new();
    let mut edges_out: Vec<CitationGraphEdge> = Vec::new();
    let mut seen_edge_ids: HashSet<String> = HashSet::new();
    let mut max_fetched_at: Option<i64> = None;

    for seed in &seeds {
        let node_id = format!("paper:{}", seed.id);
        let ext_id = seed
            .openalex_id
            .clone()
            .or_else(|| seed.s2_id.clone())
            .or_else(|| seed.doi.clone())
            .or_else(|| seed.arxiv_id.clone())
            .unwrap_or_else(|| seed.id.clone());
        paper_id_to_node_id.insert(seed.id.clone(), node_id.clone());
        ext_to_node_id.insert(ext_id.clone(), node_id.clone());
        nodes_by_id.insert(
            node_id.clone(),
            CitationGraphNode {
                node_id,
                paper_id: Some(seed.id.clone()),
                external_id: ext_id,
                title: seed.title.clone(),
                authors: seed.authors.clone(),
                year: seed.year,
                doi: seed.doi.clone(),
                arxiv_id: seed.arxiv_id.clone(),
                url: seed.url.clone(),
                pdf_url: seed.pdf_url.clone(),
                abstract_text: seed.abstract_text.clone(),
                citation_count: seed.citation_count,
                status: paper_node_status(seed).to_string(),
                hop: 0,
            },
        );
    }

    let mut hop1_local_ids: Vec<String> = Vec::new();
    let seed_ids: Vec<String> = seeds.iter().map(|s| s.id.clone()).collect();

    for (hop, source_ids) in [(1i32, seed_ids), (2i32, Vec::new())] {
        let current_sources = if hop == 1 {
            source_ids
        } else {
            hop1_local_ids.clone()
        };
        if current_sources.is_empty() {
            continue;
        }

        let mut edges_by_source = load_edges_for_sources(conn, &current_sources)?;

        // Collect all matched local paper IDs not yet hydrated so we batch-fetch them in 1 pass
        let mut missing_local_ids: Vec<String> = Vec::new();
        for src_paper_id in &current_sources {
            if !paper_id_to_node_id.contains_key(src_paper_id) {
                continue;
            }
            if let Some(cached_edges) = edges_by_source.get(src_paper_id) {
                for row in cached_edges {
                    let matched_id = row.target_paper_id.clone().or_else(|| {
                        lookup.find(
                            row.target_doi.as_deref(),
                            row.target_arxiv_id.as_deref(),
                            Some(&row.target_title),
                            row.target_year,
                        )
                    });
                    if let Some(lid) = matched_id
                        && !paper_id_to_node_id.contains_key(&lid)
                    {
                        missing_local_ids.push(lid);
                    }
                }
            }
        }
        let local_papers_by_id = load_papers_by_ids(conn, &missing_local_ids)?;

        for src_paper_id in current_sources {
            let src_node_id = match paper_id_to_node_id.get(&src_paper_id) {
                Some(n) => n.clone(),
                None => continue,
            };
            let Some(cached_edges) = edges_by_source.remove(&src_paper_id) else {
                continue;
            };
            for row in cached_edges {
                max_fetched_at = Some(match max_fetched_at {
                    Some(prev) => prev.max(row.fetched_at),
                    None => row.fetched_at,
                });

                let matched_local_id = row.target_paper_id.clone().or_else(|| {
                    lookup.find(
                        row.target_doi.as_deref(),
                        row.target_arxiv_id.as_deref(),
                        Some(&row.target_title),
                        row.target_year,
                    )
                });

                let target_node_id = if let Some(ref local_id) = matched_local_id {
                    if let Some(existing) = paper_id_to_node_id.get(local_id) {
                        existing.clone()
                    } else if let Some(local_paper) = local_papers_by_id.get(local_id) {
                        let nid = format!("paper:{}", local_paper.id);
                        paper_id_to_node_id.insert(local_paper.id.clone(), nid.clone());
                        nodes_by_id.insert(
                            nid.clone(),
                            CitationGraphNode {
                                node_id: nid.clone(),
                                paper_id: Some(local_paper.id.clone()),
                                external_id: row.target_external_id.clone(),
                                title: local_paper.title.clone(),
                                authors: local_paper.authors.clone(),
                                year: local_paper.year,
                                doi: local_paper.doi.clone(),
                                arxiv_id: local_paper.arxiv_id.clone(),
                                url: local_paper.url.clone(),
                                pdf_url: local_paper.pdf_url.clone(),
                                abstract_text: local_paper.abstract_text.clone(),
                                citation_count: local_paper.citation_count,
                                status: paper_node_status(local_paper).to_string(),
                                hop,
                            },
                        );
                        if hop == 1 {
                            hop1_local_ids.push(local_paper.id.clone());
                        }
                        nid
                    } else {
                        format!("ext:{}", row.target_external_id)
                    }
                } else if let Some(existing_ext) = ext_to_node_id.get(&row.target_external_id) {
                    existing_ext.clone()
                } else {
                    let nid = format!("ext:{}", row.target_external_id);
                    ext_to_node_id.insert(row.target_external_id.clone(), nid.clone());
                    let authors: Vec<String> =
                        serde_json::from_str(&row.target_authors_json).unwrap_or_default();
                    nodes_by_id.insert(
                        nid.clone(),
                        CitationGraphNode {
                            node_id: nid.clone(),
                            paper_id: None,
                            external_id: row.target_external_id.clone(),
                            title: row.target_title,
                            authors,
                            year: row.target_year,
                            doi: row.target_doi,
                            arxiv_id: row.target_arxiv_id,
                            url: row.target_url,
                            pdf_url: row.target_pdf_url,
                            abstract_text: row.target_abstract,
                            citation_count: row.target_citation_count,
                            status: "recommended".to_string(),
                            hop,
                        },
                    );
                    nid
                };

                if seen_edge_ids.insert(row.id.clone()) {
                    edges_out.push(CitationGraphEdge {
                        id: row.id,
                        source_node_id: src_node_id.clone(),
                        target_node_id,
                        edge_kind: row.edge_kind,
                    });
                }
            }
        }
    }

    let mut nodes: Vec<CitationGraphNode> = nodes_by_id.into_values().collect();
    nodes.sort_by(|a, b| {
        a.hop
            .cmp(&b.hop)
            .then_with(|| b.citation_count.cmp(&a.citation_count))
            .then_with(|| a.title.cmp(&b.title))
    });

    Ok(CitationGraphViewData {
        nodes,
        edges: edges_out,
        cached_at: max_fetched_at,
    })
}

pub async fn fetch_citation_graph_with_endpoints(
    state: &Arc<AppState>,
    input: CitationGraphFetchInput,
    endpoints: &ProviderEndpoints,
) -> AppResult<CitationGraphViewData> {
    let seeds = {
        let conn = state.db_read()?;
        collect_seed_papers(&conn, input.paper_id.as_deref(), input.project_id.as_deref())?
    };
    if seeds.is_empty() {
        return Ok(CitationGraphViewData {
            nodes: Vec::new(),
            edges: Vec::new(),
            cached_at: None,
        });
    }

    let force_refresh = input.force_refresh.unwrap_or(false);
    let now = now_millis();
    let latest_fetch_by_seed = {
        let conn = state.db_read()?;
        load_latest_edge_fetch_times(&conn, &seeds)?
    };
    let s2_api_key = state
        .secrets
        .get(S2_API_KEY_SECRET_NAME)
        .ok()
        .flatten();
    let http = shared_citation_http()?;

    for mut seed in seeds {
        let latest_fetch = latest_fetch_by_seed.get(&seed.id).copied();

        if !force_refresh
            && let Some(ts) = latest_fetch
            && now.saturating_sub(ts) < CITATION_CACHE_TTL_MS
        {
            continue;
        }

        let (resolved_oa, resolved_s2) =
            resolve_external_ids_for_paper(http, &seed, endpoints, s2_api_key.as_deref()).await;

        if (resolved_oa.is_some() && seed.openalex_id.is_none())
            || (resolved_s2.is_some() && seed.s2_id.is_none())
        {
            let oa_next = seed.openalex_id.clone().or(resolved_oa);
            let s2_next = seed.s2_id.clone().or(resolved_s2);
            let conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
            conn.execute(
                "UPDATE paper SET openalex_id = ?1, s2_id = ?2, updated_at = ?3 WHERE id = ?4",
                params![oa_next, s2_next, now, seed.id],
            )?;
            seed.openalex_id = oa_next;
            seed.s2_id = s2_next;
        }

        let fetched =
            fetch_edges_for_paper(http, &seed, endpoints, s2_api_key.as_deref()).await;
        if fetched.is_empty() {
            continue;
        }

        let mut conn = state.db.lock().map_err(|_| AppError::db("DB lock poisoned"))?;
        let lookup = LocalPaperLookupIndex::load(&conn)?;
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO paper_citation_edge (
                    id, source_paper_id, target_paper_id, target_external_id, target_title,
                    target_year, target_authors_json, target_doi, target_arxiv_id,
                    target_url, target_pdf_url, target_abstract, target_citation_count,
                    edge_kind, fetched_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
                 ON CONFLICT(source_paper_id, edge_kind, target_external_id) DO UPDATE SET
                    target_paper_id = COALESCE(excluded.target_paper_id, paper_citation_edge.target_paper_id),
                    target_title = excluded.target_title,
                    target_year = COALESCE(excluded.target_year, paper_citation_edge.target_year),
                    target_authors_json = excluded.target_authors_json,
                    target_doi = COALESCE(excluded.target_doi, paper_citation_edge.target_doi),
                    target_arxiv_id = COALESCE(excluded.target_arxiv_id, paper_citation_edge.target_arxiv_id),
                    target_url = COALESCE(excluded.target_url, paper_citation_edge.target_url),
                    target_pdf_url = COALESCE(excluded.target_pdf_url, paper_citation_edge.target_pdf_url),
                    target_abstract = COALESCE(excluded.target_abstract, paper_citation_edge.target_abstract),
                    target_citation_count = MAX(paper_citation_edge.target_citation_count, excluded.target_citation_count),
                    fetched_at = excluded.fetched_at",
            )?;
            for rec in fetched {
                let target_paper_id = lookup.find(
                    rec.doi.as_deref(),
                    rec.arxiv_id.as_deref(),
                    Some(&rec.title),
                    rec.year,
                );
                let edge_id = Uuid::now_v7().to_string();
                let authors_json = serde_json::to_string(&rec.authors)?;
                stmt.execute(params![
                    edge_id,
                    seed.id,
                    target_paper_id,
                    rec.external_id,
                    rec.title,
                    rec.year,
                    authors_json,
                    rec.doi,
                    rec.arxiv_id,
                    rec.url,
                    rec.pdf_url,
                    rec.abstract_text,
                    rec.citation_count,
                    rec.edge_kind.as_str(),
                    now
                ])?;
            }
        }
        tx.commit()?;
    }

    let conn = state.db_read()?;
    research_citation_graph_get(&conn, input.paper_id.as_deref(), input.project_id.as_deref())
}

pub async fn research_citation_graph_fetch(
    state: &Arc<AppState>,
    input: CitationGraphFetchInput,
) -> AppResult<CitationGraphViewData> {
    fetch_citation_graph_with_endpoints(state, input, &ProviderEndpoints::default()).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::open_memory;
    use crate::llm::gateway::LlmGateway;
    use crate::research::library::research_paper_create;
    use crate::research::types::PaperCreateInput;
    use crate::secrets::MemoryStore;
    use crate::sidecar::SidecarManager;
    use std::sync::Mutex;
    use tempfile::tempdir;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn citation_graph_resolves_ids_caches_24h_and_reads_offline() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/s2/paper/DOI:10.5555/seed"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "paperId": "s2_seed_1"
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/s2/paper/s2_seed_1/references"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{
                    "citedPaper": {
                        "paperId": "s2_ref_1",
                        "title": "Foundational Paper",
                        "year": 2015,
                        "authors": [{"name": "Jane Doe"}],
                        "externalIds": {"DOI": "10.1000/ref1"},
                        "citationCount": 420
                    }
                }]
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/s2/paper/s2_seed_1/citations"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{
                    "citingPaper": {
                        "paperId": "s2_cit_1",
                        "title": "Followup Paper",
                        "year": 2023,
                        "authors": [{"name": "John Smith"}],
                        "externalIds": {"ArXiv": "2301.00001"},
                        "citationCount": 12
                    }
                }]
            })))
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let seed = research_paper_create(
            &conn,
            PaperCreateInput {
                title: "Seed Paper".to_string(),
                doi: Some("10.5555/seed".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let http = crate::http_client();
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

        let graph = fetch_citation_graph_with_endpoints(
            &state,
            CitationGraphFetchInput {
                paper_id: Some(seed.id.clone()),
                project_id: None,
                force_refresh: Some(false),
            },
            &endpoints,
        )
        .await
        .unwrap();

        assert_eq!(graph.nodes.len(), 3);
        assert_eq!(graph.edges.len(), 2);
        assert!(graph.cached_at.is_some());
        assert!(graph.nodes.iter().any(|n| n.status == "metadata_only"));
        assert!(graph.nodes.iter().any(|n| n.status == "recommended"));

        // Verify persisted s2_id and offline read
        let conn = state.db.lock().unwrap();
        let updated_seed = research_paper_get(&conn, &seed.id).unwrap();
        assert_eq!(updated_seed.s2_id.as_deref(), Some("s2_seed_1"));
        let offline = research_citation_graph_get(&conn, Some(&seed.id), None).unwrap();
        assert_eq!(offline.edges.len(), 2);
    }

    #[tokio::test]
    async fn citation_graph_encodes_special_doi_chars_and_blocks_traversal_s2_id() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/s2/paper/DOI:10.1002/%28sici%291097%3Fa%3D1%23b"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "paperId": "../admin"
            })))
            .expect(1)
            .mount(&server)
            .await;

        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let seed = research_paper_create(
            &conn,
            PaperCreateInput {
                title: "SICI Special DOI Paper".to_string(),
                doi: Some("10.1002/(sici)1097?a=1#b".to_string()),
                ..Default::default()
            },
        )
        .unwrap();

        let http = crate::http_client();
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
            max_retry_wait_ms: 5,
        };

        let _ = fetch_citation_graph_with_endpoints(
            &state,
            CitationGraphFetchInput {
                paper_id: Some(seed.id),
                project_id: None,
                force_refresh: Some(true),
            },
            &endpoints,
        )
        .await
        .unwrap();

        let reqs = server.received_requests().await.unwrap();
        assert!(
            !reqs.iter().any(|r| r.url.path().contains("/admin")),
            "traversal s2_id '../admin' must never escape /s2/paper/ path: {reqs:?}"
        );
    }
}
