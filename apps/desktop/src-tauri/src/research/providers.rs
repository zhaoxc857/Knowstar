use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use quick_xml::Reader;
use quick_xml::events::Event;
use sha2::{Digest, Sha256};
use tokio::time::sleep;

use crate::error::{AppError, AppResult};
use crate::research::download::research_paper_ingest_pdf;
use crate::research::library::{
    LocalPaperLookupIndex, S2_API_KEY_SECRET_NAME, create_or_dedup_paper,
    extract_arxiv_id_from_url, normalize_arxiv_id, normalize_doi,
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

#[derive(Debug, Clone)]
pub struct ExtendedProviderEndpoints {
    pub arxiv_base_url: String,
    pub dblp_base_url: String,
    pub openalex_base_url: String,
    pub s2_base_url: String,
    pub crossref_base_url: String,
    pub pubmed_base_url: String,
    pub europepmc_base_url: String,
    pub max_retry_wait_ms: u64,
}

impl Default for ExtendedProviderEndpoints {
    fn default() -> Self {
        let core = ProviderEndpoints::default();
        Self {
            arxiv_base_url: core.arxiv_base_url,
            dblp_base_url: "https://dblp.org/search/publ/api".to_string(),
            openalex_base_url: core.openalex_base_url,
            s2_base_url: core.s2_base_url,
            crossref_base_url: core.crossref_base_url,
            pubmed_base_url: "https://eutils.ncbi.nlm.nih.gov/entrez/eutils".to_string(),
            europepmc_base_url: "https://www.ebi.ac.uk/europepmc/webservices/rest/search"
                .to_string(),
            max_retry_wait_ms: core.max_retry_wait_ms,
        }
    }
}

fn loopback_origin(raw_url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?;
    let is_loopback = host.eq_ignore_ascii_case("localhost")
        || host == "127.0.0.1"
        || host == "::1"
        || host == "[::1]";
    if !is_loopback {
        return None;
    }
    Some(parsed.origin().ascii_serialization())
}

impl From<&ProviderEndpoints> for ExtendedProviderEndpoints {
    fn from(core: &ProviderEndpoints) -> Self {
        let defaults = Self::default();
        // If legacy 4-provider endpoints point to a local mock server, keep the extended
        // providers scoped to that mock server so unit tests never perform real network calls.
        let mock_origin = loopback_origin(&core.openalex_base_url)
            .or_else(|| loopback_origin(&core.arxiv_base_url))
            .or_else(|| loopback_origin(&core.s2_base_url))
            .or_else(|| loopback_origin(&core.crossref_base_url));
        let (dblp_base_url, pubmed_base_url, europepmc_base_url) = match mock_origin {
            Some(origin) => (
                format!("{origin}/dblp"),
                format!("{origin}/pubmed"),
                format!("{origin}/europepmc"),
            ),
            None => (
                defaults.dblp_base_url,
                defaults.pubmed_base_url,
                defaults.europepmc_base_url,
            ),
        };
        Self {
            arxiv_base_url: core.arxiv_base_url.clone(),
            dblp_base_url,
            openalex_base_url: core.openalex_base_url.clone(),
            s2_base_url: core.s2_base_url.clone(),
            crossref_base_url: core.crossref_base_url.clone(),
            pubmed_base_url,
            europepmc_base_url,
            max_retry_wait_ms: core.max_retry_wait_ms,
        }
    }
}

const SEARCH_CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const SEARCH_CACHE_CAP: usize = 256;
const LOOKUP_CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const LOOKUP_CACHE_CAP: usize = 512;

struct TtlLruNode<K, V> {
    key: K,
    val: V,
    inserted_at: Instant,
    prev: Option<usize>,
    next: Option<usize>,
}

pub(crate) struct TtlLruCache<K, V> {
    cap: usize,
    ttl: Duration,
    map: HashMap<K, usize>,
    nodes: Vec<Option<TtlLruNode<K, V>>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K: Eq + Hash + Clone, V: Clone> TtlLruCache<K, V> {
    pub(crate) fn new(cap: usize, ttl: Duration) -> Self {
        Self {
            cap: cap.max(1),
            ttl,
            map: HashMap::with_capacity(cap.min(64)),
            nodes: Vec::with_capacity(cap.min(64)),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    fn unlink(&mut self, idx: usize) {
        let (prev, next) = {
            let node = self.nodes[idx].as_ref().expect("valid LRU node");
            (node.prev, node.next)
        };
        if let Some(p) = prev {
            if let Some(pn) = self.nodes[p].as_mut() {
                pn.next = next;
            }
        } else {
            self.head = next;
        }
        if let Some(n) = next {
            if let Some(nn) = self.nodes[n].as_mut() {
                nn.prev = prev;
            }
        } else {
            self.tail = prev;
        }
        if let Some(node) = self.nodes[idx].as_mut() {
            node.prev = None;
            node.next = None;
        }
    }

    fn push_front(&mut self, idx: usize) {
        let old_head = self.head;
        if let Some(node) = self.nodes[idx].as_mut() {
            node.prev = None;
            node.next = old_head;
        }
        if let Some(h) = old_head
            && let Some(hn) = self.nodes[h].as_mut()
        {
            hn.prev = Some(idx);
        }
        self.head = Some(idx);
        if self.tail.is_none() {
            self.tail = Some(idx);
        }
    }

    fn move_to_front(&mut self, idx: usize) {
        if self.head == Some(idx) {
            return;
        }
        self.unlink(idx);
        self.push_front(idx);
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<V> {
        let idx = *self.map.get(key)?;
        let expired = {
            let node = self.nodes[idx].as_ref()?;
            node.inserted_at.elapsed() >= self.ttl
        };
        if expired {
            self.map.remove(key);
            self.unlink(idx);
            self.nodes[idx] = None;
            self.free.push(idx);
            return None;
        }
        self.move_to_front(idx);
        self.nodes[idx].as_ref().map(|n| n.val.clone())
    }

    pub(crate) fn insert(&mut self, key: K, val: V) {
        let now = Instant::now();
        if let Some(&idx) = self.map.get(&key) {
            if let Some(node) = self.nodes[idx].as_mut() {
                node.val = val;
                node.inserted_at = now;
            }
            self.move_to_front(idx);
            return;
        }

        let idx = if let Some(free_idx) = self.free.pop() {
            free_idx
        } else if self.map.len() < self.cap {
            let new_idx = self.nodes.len();
            self.nodes.push(None);
            new_idx
        } else {
            let evict_idx = self.tail.expect("non-empty LRU must have tail");
            self.unlink(evict_idx);
            if let Some(old) = self.nodes[evict_idx].take() {
                self.map.remove(&old.key);
            }
            evict_idx
        };

        self.nodes[idx] = Some(TtlLruNode {
            key: key.clone(),
            val,
            inserted_at: now,
            prev: None,
            next: None,
        });
        self.map.insert(key, idx);
        self.push_front(idx);
    }
}

pub(crate) fn hash_optional_secret(secret: Option<&str>) -> Option<[u8; 32]> {
    let trimmed = secret.map(str::trim).filter(|s| !s.is_empty())?;
    let mut hasher = Sha256::new();
    hasher.update(trimmed.as_bytes());
    let digest = hasher.finalize();
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    Some(out)
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SearchCacheKey {
    arxiv_base_url: String,
    dblp_base_url: String,
    openalex_base_url: String,
    s2_base_url: String,
    crossref_base_url: String,
    pubmed_base_url: String,
    europepmc_base_url: String,
    query: String,
    providers: Vec<String>,
    year_from: Option<i32>,
    year_to: Option<i32>,
    open_access_only: Option<bool>,
    sort_by: Option<String>,
    limit: u32,
    s2_api_key_hash: Option<[u8; 32]>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LookupCacheKey {
    arxiv_base_url: String,
    openalex_base_url: String,
    s2_base_url: String,
    crossref_base_url: String,
    canonical_kind: &'static str,
    canonical_id: String,
    s2_api_key_hash: Option<[u8; 32]>,
}

type InflightSearchResult = Result<PaperSearchResponse, (&'static str, String)>;
type InflightSearchCell = Arc<tokio::sync::OnceCell<InflightSearchResult>>;

static SHARED_PROVIDER_HTTP: OnceLock<reqwest::Client> = OnceLock::new();
static SEARCH_PAPERS_CACHE: OnceLock<Mutex<TtlLruCache<SearchCacheKey, PaperSearchResponse>>> =
    OnceLock::new();
static INFLIGHT_SEARCHES: OnceLock<Mutex<HashMap<SearchCacheKey, InflightSearchCell>>> =
    OnceLock::new();
static LOOKUP_IDENTIFIER_CACHE: OnceLock<Mutex<TtlLruCache<LookupCacheKey, PaperSearchResult>>> =
    OnceLock::new();

fn search_papers_cache() -> &'static Mutex<TtlLruCache<SearchCacheKey, PaperSearchResponse>> {
    SEARCH_PAPERS_CACHE
        .get_or_init(|| Mutex::new(TtlLruCache::new(SEARCH_CACHE_CAP, SEARCH_CACHE_TTL)))
}

fn inflight_searches() -> &'static Mutex<HashMap<SearchCacheKey, InflightSearchCell>> {
    INFLIGHT_SEARCHES.get_or_init(|| Mutex::new(HashMap::new()))
}

struct InflightSearchCleanupGuard {
    key: SearchCacheKey,
    cell: InflightSearchCell,
}

impl Drop for InflightSearchCleanupGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = inflight_searches().lock()
            && map
                .get(&self.key)
                .is_some_and(|existing| Arc::ptr_eq(existing, &self.cell))
        {
            map.remove(&self.key);
        }
    }
}

fn lookup_identifier_cache() -> &'static Mutex<TtlLruCache<LookupCacheKey, PaperSearchResult>> {
    LOOKUP_IDENTIFIER_CACHE
        .get_or_init(|| Mutex::new(TtlLruCache::new(LOOKUP_CACHE_CAP, LOOKUP_CACHE_TTL)))
}

fn build_provider_http() -> AppResult<reqwest::Client> {
    crate::http_client_builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(15))
        .user_agent("KnowStar/1.0 (mailto:support@knowstar.dev)")
        .build()
        .map_err(|e| AppError::network(format!("Failed to create HTTP client: {e}")))
}

fn shared_provider_http() -> AppResult<&'static reqwest::Client> {
    if let Some(client) = SHARED_PROVIDER_HTTP.get() {
        return Ok(client);
    }
    let built = build_provider_http()?;
    Ok(SHARED_PROVIDER_HTTP.get_or_init(|| built))
}

fn is_transient_provider_error(err: &AppError) -> bool {
    err.code == "rate_limited"
        || err.code == "network"
        || (err.code == "http"
            && (err.message.contains("HTTP 5") || err.message.contains("HTTP 429")))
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
        .replace("&apos;", "'")
}

fn trim_trailing_period(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.ends_with('.') && !trimmed.ends_with("..") {
        trimmed.trim_end_matches('.').trim().to_string()
    } else {
        trimmed.to_string()
    }
}

fn extract_year_from_date_str(raw: &str) -> Option<i32> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i + 4 <= bytes.len() {
        if bytes[i..i + 4].iter().all(|b| b.is_ascii_digit()) {
            let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
            let next_digit = i + 4 < bytes.len() && bytes[i + 4].is_ascii_digit();
            if !prev_digit && !next_digit
                && let Ok(s) = std::str::from_utf8(&bytes[i..i + 4])
                && let Ok(year) = s.parse::<i32>()
                && (1800..=2100).contains(&year)
            {
                return Some(year);
            }
        }
        i += 1;
    }
    None
}

fn extract_pmcid(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    if let Some(pos) = upper.find("PMC") {
        let rest = &upper[pos + 3..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            return Some(format!("PMC{digits}"));
        }
    }
    if trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Some(format!("PMC{trimmed}"));
    }
    None
}

fn openalex_year_filter(year_from: Option<i32>, year_to: Option<i32>) -> Option<String> {
    match (year_from, year_to) {
        (Some(yf), Some(yt)) => Some(format!("publication_year:{yf}-{yt}")),
        (Some(yf), None) => Some(format!("publication_year:>{}", yf.saturating_sub(1))),
        (None, Some(yt)) => Some(format!("publication_year:<{}", yt.saturating_add(1))),
        (None, None) => None,
    }
}

fn s2_year_param(year_from: Option<i32>, year_to: Option<i32>) -> Option<String> {
    match (year_from, year_to) {
        (Some(yf), Some(yt)) => Some(format!("{yf}-{yt}")),
        (Some(yf), None) => Some(format!("{yf}-")),
        (None, Some(yt)) => Some(format!("-{yt}")),
        (None, None) => None,
    }
}

fn build_europepmc_query(query: &str, year_from: Option<i32>, year_to: Option<i32>) -> String {
    let base = format!("(SRC:PPR) AND ({query})");
    match (year_from, year_to) {
        (Some(yf), Some(yt)) => format!("{base} AND PUB_YEAR:[{yf} TO {yt}]"),
        (Some(yf), None) => format!("{base} AND PUB_YEAR:[{yf} TO 3000]"),
        (None, Some(yt)) => format!("{base} AND PUB_YEAR:[1800 TO {yt}]"),
        (None, None) => base,
    }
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

fn extract_dblp_author_name(v: &serde_json::Value) -> Option<String> {
    v.as_str()
        .or_else(|| v.get("text").and_then(|t| t.as_str()))
        .or_else(|| v.get("name").and_then(|t| t.as_str()))
        .map(collapse_ws)
        .filter(|s| !s.is_empty())
}

fn extract_dblp_ee_urls(v: Option<&serde_json::Value>) -> Vec<String> {
    let mut urls = Vec::new();
    let Some(val) = v else {
        return urls;
    };
    let push_one = |item: &serde_json::Value, acc: &mut Vec<String>| {
        if let Some(s) = item
            .as_str()
            .or_else(|| item.get("text").and_then(|t| t.as_str()))
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            acc.push(s.to_string());
        }
    };
    if let Some(arr) = val.as_array() {
        for item in arr {
            push_one(item, &mut urls);
        }
    } else {
        push_one(val, &mut urls);
    }
    urls
}

fn parse_dblp_hit(hit: &serde_json::Value) -> Option<PaperSearchResult> {
    let info = hit.get("info").unwrap_or(hit);
    let title = info
        .get("title")
        .and_then(|v| v.as_str())
        .map(strip_xml_jats_tags)
        .map(|s| trim_trailing_period(&s))
        .filter(|s| !s.is_empty())?;

    let authors: Vec<String> = match info.get("authors").and_then(|a| a.get("author")) {
        Some(serde_json::Value::Array(arr)) => {
            arr.iter().filter_map(extract_dblp_author_name).collect()
        }
        Some(single) => extract_dblp_author_name(single).into_iter().collect(),
        None => Vec::new(),
    };

    let venue = match info.get("venue") {
        Some(serde_json::Value::String(s)) => {
            let cleaned = collapse_ws(s);
            if cleaned.is_empty() {
                None
            } else {
                Some(cleaned)
            }
        }
        Some(serde_json::Value::Array(arr)) => {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|v| v.as_str())
                .map(collapse_ws)
                .filter(|s| !s.is_empty())
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(" / "))
            }
        }
        _ => None,
    };

    let year = info.get("year").and_then(|v| {
        v.as_i64()
            .map(|y| y as i32)
            .or_else(|| v.as_str().and_then(|s| s.trim().parse::<i32>().ok()))
    });

    let ee_urls = extract_dblp_ee_urls(info.get("ee"));
    let doi = normalize_doi(info.get("doi").and_then(|v| v.as_str())).or_else(|| {
        ee_urls.iter().find_map(|u| {
            let lower = u.to_ascii_lowercase();
            if lower.contains("doi.org/") {
                normalize_doi(Some(u))
            } else {
                None
            }
        })
    });

    let arxiv_id = ee_urls
        .iter()
        .find_map(|u| extract_arxiv_id_from_url(Some(u)))
        .or_else(|| {
            doi.as_deref()
                .and_then(|d| d.strip_prefix("10.48550/arxiv."))
                .and_then(|suffix| normalize_arxiv_id(Some(suffix)))
        });

    let pdf_url = ee_urls
        .iter()
        .find(|u| u.to_ascii_lowercase().ends_with(".pdf"))
        .map(|u| u.replacen("http://arxiv.org/", "https://arxiv.org/", 1))
        .or_else(|| {
            arxiv_id
                .as_ref()
                .map(|aid| format!("https://arxiv.org/pdf/{aid}.pdf"))
        });

    let url = ee_urls
        .first()
        .map(|u| u.replacen("http://arxiv.org/", "https://arxiv.org/", 1))
        .or_else(|| {
            info.get("url")
                .or_else(|| hit.get("url"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        })
        .or_else(|| doi.as_ref().map(|d| format!("https://doi.org/{d}")));

    let is_open_access = info
        .get("access")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("open"))
        || pdf_url.is_some();

    let key = info
        .get("key")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let external_id = key
        .or_else(|| doi.clone())
        .or_else(|| arxiv_id.clone())
        .unwrap_or_else(|| title.clone());

    Some(PaperSearchResult {
        external_id,
        source_provider: AcademicProviderId::Dblp,
        sources: vec![AcademicProviderId::Dblp],
        title,
        authors,
        abstract_text: None,
        year,
        venue,
        doi,
        arxiv_id,
        openalex_id: None,
        s2_id: None,
        url,
        pdf_url,
        is_open_access,
        citation_count: 0,
        reference_count: 0,
        bibtex_raw: None,
        in_library_paper_id: None,
    })
}

fn parse_pubmed_summary(uid: &str, item: &serde_json::Value) -> Option<PaperSearchResult> {
    let title = item
        .get("title")
        .and_then(|v| v.as_str())
        .map(strip_xml_jats_tags)
        .map(|s| trim_trailing_period(&s))
        .filter(|s| !s.is_empty())?;

    let pmid = item
        .get("uid")
        .and_then(|v| v.as_str())
        .unwrap_or(uid)
        .trim()
        .to_string();

    let authors: Vec<String> = item
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    a.get("name")
                        .and_then(|n| n.as_str())
                        .or_else(|| a.as_str())
                        .map(collapse_ws)
                        .filter(|s| !s.is_empty())
                })
                .collect()
        })
        .unwrap_or_default();

    let venue = item
        .get("fulljournalname")
        .and_then(|v| v.as_str())
        .map(collapse_ws)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.get("source")
                .and_then(|v| v.as_str())
                .map(collapse_ws)
                .filter(|s| !s.is_empty())
        });

    let year = ["pubdate", "sortpubdate", "epubdate"]
        .iter()
        .find_map(|key| {
            item.get(*key)
                .and_then(|v| v.as_str())
                .and_then(extract_year_from_date_str)
        });

    let mut doi: Option<String> = None;
    let mut pmcid: Option<String> = None;
    if let Some(article_ids) = item.get("articleids").and_then(|v| v.as_array()) {
        for aid in article_ids {
            let id_type = aid
                .get("idtype")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            let val = aid
                .get("value")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if val.is_empty() {
                continue;
            }
            if id_type.eq_ignore_ascii_case("doi") && doi.is_none() {
                doi = normalize_doi(Some(val));
            } else if (id_type.eq_ignore_ascii_case("pmc")
                || id_type.eq_ignore_ascii_case("pmcid"))
                && pmcid.is_none()
            {
                pmcid = extract_pmcid(val);
            }
        }
    }

    let pdf_url = pmcid
        .as_ref()
        .map(|pmc| format!("https://europepmc.org/backend/ptpmcrender.fcgi?accid={pmc}&blobtype=pdf"));
    let url = if !pmid.is_empty() {
        Some(format!("https://pubmed.ncbi.nlm.nih.gov/{pmid}/"))
    } else {
        pmcid
            .as_ref()
            .map(|pmc| format!("https://pmc.ncbi.nlm.nih.gov/articles/{pmc}/"))
            .or_else(|| doi.as_ref().map(|d| format!("https://doi.org/{d}")))
    };

    let external_id = if !pmid.is_empty() {
        pmid
    } else {
        doi.clone().unwrap_or_else(|| title.clone())
    };

    Some(PaperSearchResult {
        external_id,
        source_provider: AcademicProviderId::Pubmed,
        sources: vec![AcademicProviderId::Pubmed],
        title,
        authors,
        abstract_text: None,
        year,
        venue,
        doi,
        arxiv_id: None,
        openalex_id: None,
        s2_id: None,
        url,
        pdf_url: pdf_url.clone(),
        is_open_access: pdf_url.is_some(),
        citation_count: 0,
        reference_count: 0,
        bibtex_raw: None,
        in_library_paper_id: None,
    })
}

fn parse_europepmc_preprint(item: &serde_json::Value) -> Option<PaperSearchResult> {
    let title = item
        .get("title")
        .and_then(|v| v.as_str())
        .map(strip_xml_jats_tags)
        .map(|s| trim_trailing_period(&s))
        .filter(|s| !s.is_empty())?;

    let doi = normalize_doi(item.get("doi").and_then(|v| v.as_str()));

    let mut authors: Vec<String> = item
        .get("authorList")
        .and_then(|al| al.get("author"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| {
                    if let Some(full) = a
                        .get("fullName")
                        .and_then(|v| v.as_str())
                        .map(collapse_ws)
                        .filter(|s| !s.is_empty())
                    {
                        return Some(full);
                    }
                    let first = a
                        .get("firstName")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    let last = a
                        .get("lastName")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .trim();
                    if !first.is_empty() && !last.is_empty() {
                        Some(format!("{first} {last}"))
                    } else if !last.is_empty() {
                        Some(last.to_string())
                    } else {
                        a.get("collectiveName")
                            .and_then(|v| v.as_str())
                            .map(collapse_ws)
                            .filter(|s| !s.is_empty())
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    if authors.is_empty()
        && let Some(raw_authors) = item.get("authorString").and_then(|v| v.as_str())
    {
        authors = raw_authors
            .trim()
            .trim_end_matches('.')
            .split(',')
            .map(collapse_ws)
            .filter(|s| !s.is_empty())
            .collect();
    }

    let year = item
        .get("pubYear")
        .and_then(|v| {
            v.as_i64()
                .map(|y| y as i32)
                .or_else(|| v.as_str().and_then(extract_year_from_date_str))
        })
        .or_else(|| {
            item.get("bookOrReportDetails")
                .and_then(|b| b.get("yearOfPublication"))
                .and_then(|v| {
                    v.as_i64()
                        .map(|y| y as i32)
                        .or_else(|| v.as_str().and_then(extract_year_from_date_str))
                })
        });

    let venue = item
        .get("bookOrReportDetails")
        .and_then(|b| b.get("publisher"))
        .and_then(|v| v.as_str())
        .map(collapse_ws)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            item.get("journalInfo")
                .and_then(|j| j.get("journal"))
                .and_then(|j| j.get("title"))
                .and_then(|v| v.as_str())
                .map(collapse_ws)
                .filter(|s| !s.is_empty())
        })
        .or_else(|| Some("bioRxiv".to_string()));

    let abstract_text = item
        .get("abstractText")
        .and_then(|v| v.as_str())
        .map(strip_xml_jats_tags)
        .filter(|s| !s.is_empty());

    let mut listed_pdf_url: Option<String> = None;
    let mut listed_html_url: Option<String> = None;
    if let Some(ft_urls) = item
        .get("fullTextUrlList")
        .and_then(|l| l.get("fullTextUrl"))
        .and_then(|v| v.as_array())
    {
        for entry in ft_urls {
            let Some(u) = entry
                .get("url")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let style = entry
                .get("documentStyle")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if listed_pdf_url.is_none()
                && (style.eq_ignore_ascii_case("pdf") || u.to_ascii_lowercase().ends_with(".pdf"))
            {
                listed_pdf_url = Some(u.to_string());
            } else if listed_html_url.is_none()
                && (style.eq_ignore_ascii_case("html")
                    || style.eq_ignore_ascii_case("doi")
                    || style.eq_ignore_ascii_case("abs"))
            {
                listed_html_url = Some(u.to_string());
            }
        }
    }

    let pdf_url = listed_pdf_url.or_else(|| {
        doi.as_deref()
            .filter(|d| d.starts_with("10.1101/"))
            .map(|d| {
                let is_medrxiv = venue
                    .as_deref()
                    .is_some_and(|v| v.to_ascii_lowercase().contains("medrxiv"));
                if is_medrxiv {
                    format!("https://www.medrxiv.org/content/{d}v1.full.pdf")
                } else {
                    format!("https://www.biorxiv.org/content/{d}v1.full.pdf")
                }
            })
    });

    let ppr_id = item
        .get("id")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let url = listed_html_url
        .or_else(|| doi.as_ref().map(|d| format!("https://doi.org/{d}")))
        .or_else(|| {
            ppr_id
                .as_ref()
                .map(|id| format!("https://europepmc.org/article/PPR/{id}"))
        });

    let is_open_access = item
        .get("isOpenAccess")
        .and_then(|v| v.as_str())
        .is_some_and(|s| s.eq_ignore_ascii_case("Y"))
        || pdf_url.is_some()
        || venue.as_deref().is_some_and(|v| {
            let lower = v.to_ascii_lowercase();
            lower.contains("biorxiv") || lower.contains("medrxiv")
        });

    let citation_count = item
        .get("citedByCount")
        .and_then(|v| v.as_i64())
        .unwrap_or(0)
        .max(0);

    let external_id = ppr_id
        .or_else(|| doi.clone())
        .unwrap_or_else(|| title.clone());

    Some(PaperSearchResult {
        external_id,
        source_provider: AcademicProviderId::Biorxiv,
        sources: vec![AcademicProviderId::Biorxiv],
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
        pdf_url,
        is_open_access,
        citation_count,
        reference_count: 0,
        bibtex_raw: None,
        in_library_paper_id: None,
    })
}

async fn search_arxiv(
    http: &reqwest::Client,
    endpoints: &ExtendedProviderEndpoints,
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

async fn search_dblp(
    http: &reqwest::Client,
    endpoints: &ExtendedProviderEndpoints,
    query: &str,
    limit: u32,
) -> AppResult<Vec<PaperSearchResult>> {
    let mut url = reqwest::Url::parse(&endpoints.dblp_base_url)
        .map_err(|e| AppError::invalid_input(format!("Invalid DBLP URL: {e}")))?;
    url.query_pairs_mut()
        .append_pair("q", query)
        .append_pair("h", &limit.to_string())
        .append_pair("format", "json");
    let resp = get_with_retry(http, url.as_str(), &[], endpoints.max_retry_wait_ms).await?;
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::json_invalid(format!("Invalid DBLP JSON: {e}")))?;
    let hit_val = json
        .get("result")
        .and_then(|r| r.get("hits"))
        .and_then(|h| h.get("hit"));
    let results = match hit_val {
        Some(serde_json::Value::Array(arr)) => arr.iter().filter_map(parse_dblp_hit).collect(),
        Some(single @ serde_json::Value::Object(_)) => {
            parse_dblp_hit(single).into_iter().collect()
        }
        _ => Vec::new(),
    };
    Ok(results)
}

async fn search_openalex(
    http: &reqwest::Client,
    endpoints: &ExtendedProviderEndpoints,
    query: &str,
    limit: u32,
    year_from: Option<i32>,
    year_to: Option<i32>,
) -> AppResult<Vec<PaperSearchResult>> {
    let mut url = reqwest::Url::parse(&endpoints.openalex_base_url)
        .map_err(|e| AppError::invalid_input(format!("Invalid OpenAlex URL: {e}")))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("search", query)
            .append_pair("per-page", &limit.to_string());
        if let Some(filter) = openalex_year_filter(year_from, year_to) {
            pairs.append_pair("filter", &filter);
        }
    }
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
    endpoints: &ExtendedProviderEndpoints,
    s2_api_key: Option<&str>,
    query: &str,
    limit: u32,
    year_from: Option<i32>,
    year_to: Option<i32>,
) -> AppResult<Vec<PaperSearchResult>> {
    let base = endpoints.s2_base_url.trim_end_matches('/');
    let mut url = reqwest::Url::parse(&format!("{base}/paper/search"))
        .map_err(|e| AppError::invalid_input(format!("Invalid S2 URL: {e}")))?;
    {
        let mut pairs = url.query_pairs_mut();
        pairs
            .append_pair("query", query)
            .append_pair("limit", &limit.to_string())
            .append_pair(
                "fields",
                "title,authors,abstract,year,venue,externalIds,url,openAccessPdf,isOpenAccess,citationCount,referenceCount",
            );
        if let Some(year_param) = s2_year_param(year_from, year_to) {
            pairs.append_pair("year", &year_param);
        }
    }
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
    endpoints: &ExtendedProviderEndpoints,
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

async fn search_pubmed(
    http: &reqwest::Client,
    endpoints: &ExtendedProviderEndpoints,
    query: &str,
    limit: u32,
    year_from: Option<i32>,
    year_to: Option<i32>,
) -> AppResult<Vec<PaperSearchResult>> {
    let base = endpoints.pubmed_base_url.trim_end_matches('/');
    let mut search_url = reqwest::Url::parse(&format!("{base}/esearch.fcgi"))
        .map_err(|e| AppError::invalid_input(format!("Invalid PubMed esearch URL: {e}")))?;
    {
        let mut pairs = search_url.query_pairs_mut();
        pairs
            .append_pair("db", "pubmed")
            .append_pair("term", query)
            .append_pair("retmax", &limit.to_string())
            .append_pair("retmode", "json");
        if year_from.is_some() || year_to.is_some() {
            let min_date = year_from.unwrap_or(1800).to_string();
            let max_date = year_to.unwrap_or(3000).to_string();
            pairs
                .append_pair("datetype", "pdat")
                .append_pair("mindate", &min_date)
                .append_pair("maxdate", &max_date);
        }
    }
    let search_resp =
        get_with_retry(http, search_url.as_str(), &[], endpoints.max_retry_wait_ms).await?;
    let search_json: serde_json::Value = search_resp
        .json()
        .await
        .map_err(|e| AppError::json_invalid(format!("Invalid PubMed esearch JSON: {e}")))?;
    let pmids: Vec<String> = search_json
        .get("esearchresult")
        .and_then(|r| r.get("idlist"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    v.as_str()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
                .collect()
        })
        .unwrap_or_default();
    if pmids.is_empty() {
        return Ok(Vec::new());
    }

    let mut summary_url = reqwest::Url::parse(&format!("{base}/esummary.fcgi"))
        .map_err(|e| AppError::invalid_input(format!("Invalid PubMed esummary URL: {e}")))?;
    summary_url
        .query_pairs_mut()
        .append_pair("db", "pubmed")
        .append_pair("id", &pmids.join(","))
        .append_pair("retmode", "json");
    let summary_resp =
        get_with_retry(http, summary_url.as_str(), &[], endpoints.max_retry_wait_ms).await?;
    let summary_json: serde_json::Value = summary_resp
        .json()
        .await
        .map_err(|e| AppError::json_invalid(format!("Invalid PubMed esummary JSON: {e}")))?;
    let Some(result_obj) = summary_json.get("result").and_then(|v| v.as_object()) else {
        return Ok(Vec::new());
    };

    let ordered_uids: Vec<String> = result_obj
        .get("uids")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned))
                .collect()
        })
        .filter(|v: &Vec<String>| !v.is_empty())
        .unwrap_or(pmids);

    let mut out = Vec::new();
    for uid in ordered_uids {
        if let Some(entry) = result_obj.get(&uid)
            && let Some(parsed) = parse_pubmed_summary(&uid, entry)
        {
            out.push(parsed);
        }
    }
    Ok(out)
}

async fn search_biorxiv(
    http: &reqwest::Client,
    endpoints: &ExtendedProviderEndpoints,
    query: &str,
    limit: u32,
    year_from: Option<i32>,
    year_to: Option<i32>,
) -> AppResult<Vec<PaperSearchResult>> {
    let mut url = reqwest::Url::parse(&endpoints.europepmc_base_url)
        .map_err(|e| AppError::invalid_input(format!("Invalid Europe PMC URL: {e}")))?;
    let epmc_query = build_europepmc_query(query, year_from, year_to);
    url.query_pairs_mut()
        .append_pair("query", &epmc_query)
        .append_pair("format", "json")
        .append_pair("resultType", "core")
        .append_pair("pageSize", &limit.to_string());
    let resp = get_with_retry(http, url.as_str(), &[], endpoints.max_retry_wait_ms).await?;
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| AppError::json_invalid(format!("Invalid Europe PMC JSON: {e}")))?;
    let items = json
        .get("resultList")
        .and_then(|rl| rl.get("result"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    Ok(items.iter().filter_map(parse_europepmc_preprint).collect())
}

fn normalize_title_key(title: &str) -> String {
    title
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_preprint_venue(venue: Option<&str>) -> bool {
    let Some(v) = venue.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let lower = v.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "arxiv" | "corr" | "biorxiv" | "medrxiv" | "preprint"
    ) || lower.starts_with("arxiv ")
        || lower.starts_with("corr ")
}

fn title_fingerprint(title: &str, authors: &[String], year: Option<i32>) -> String {
    let norm_title = normalize_title_key(title);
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
    let mut norm_title_idx: HashMap<String, Vec<usize>> = HashMap::new();

    for mut item in items {
        item.doi = normalize_doi(item.doi.as_deref());
        item.arxiv_id = normalize_arxiv_id(item.arxiv_id.as_deref());
        let norm_title = normalize_title_key(&item.title);
        let fp = title_fingerprint(&item.title, &item.authors, item.year);

        let existing = item
            .doi
            .as_ref()
            .and_then(|d| doi_idx.get(d).copied())
            .or_else(|| item.arxiv_id.as_ref().and_then(|a| arxiv_idx.get(a).copied()))
            .or_else(|| fp_idx.get(&fp).copied())
            .or_else(|| {
                if norm_title.len() < 12 {
                    return None;
                }
                norm_title_idx.get(&norm_title).and_then(|candidates| {
                    candidates.iter().copied().find(|&idx| {
                        match (out[idx].year, item.year) {
                            (Some(y1), Some(y2)) => y1.abs_diff(y2) <= 1,
                            _ => true,
                        }
                    })
                })
            });

        if let Some(idx) = existing {
            let target = &mut out[idx];
            for src in item.sources {
                if !target.sources.contains(&src) {
                    target.sources.push(src);
                }
            }
            if target.authors.is_empty() || item.authors.len() > target.authors.len() {
                target.authors = item.authors;
            }
            let replace_abstract = match (&target.abstract_text, &item.abstract_text) {
                (None, Some(_)) => true,
                (Some(cur), Some(cand)) => cand.len() > cur.len(),
                _ => false,
            };
            if replace_abstract {
                target.abstract_text = item.abstract_text;
            }
            if target.year.is_none() {
                target.year = item.year;
            }
            let replace_venue = match (&target.venue, &item.venue) {
                (None, Some(_)) => true,
                (Some(cur), Some(cand)) => {
                    is_preprint_venue(Some(cur)) && !is_preprint_venue(Some(cand))
                }
                _ => false,
            };
            if replace_venue {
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
            let target_is_dblp_rec = target
                .url
                .as_deref()
                .is_some_and(|u| u.contains("dblp.org/rec/"));
            if (target.url.is_none() || target_is_dblp_rec) && item.url.is_some() {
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
            if norm_title.len() >= 12 {
                norm_title_idx.entry(norm_title).or_default().push(idx);
            }
            out.push(item);
        }
    }
    out
}

pub async fn search_papers_with_extended_endpoints(
    state: &Arc<AppState>,
    input: PaperSearchInput,
    endpoints: &ExtendedProviderEndpoints,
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
            AcademicProviderId::Dblp,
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
    let want_s2 = selected.contains(&AcademicProviderId::SemanticScholar);
    let s2_key_hash = if want_s2 {
        hash_optional_secret(s2_api_key.as_deref())
    } else {
        None
    };

    let mut canonical_providers: Vec<String> = selected
        .iter()
        .map(|p| p.as_str().to_string())
        .collect();
    canonical_providers.sort();

    let cache_key = SearchCacheKey {
        arxiv_base_url: endpoints.arxiv_base_url.trim_end_matches('/').to_string(),
        dblp_base_url: endpoints.dblp_base_url.trim_end_matches('/').to_string(),
        openalex_base_url: endpoints.openalex_base_url.trim_end_matches('/').to_string(),
        s2_base_url: endpoints.s2_base_url.trim_end_matches('/').to_string(),
        crossref_base_url: endpoints.crossref_base_url.trim_end_matches('/').to_string(),
        pubmed_base_url: endpoints.pubmed_base_url.trim_end_matches('/').to_string(),
        europepmc_base_url: endpoints.europepmc_base_url.trim_end_matches('/').to_string(),
        query: query.to_string(),
        providers: canonical_providers,
        year_from: input.year_from,
        year_to: input.year_to,
        open_access_only: input.open_access_only,
        sort_by: input
            .sort_by
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        limit,
        s2_api_key_hash: s2_key_hash,
    };

    if let Ok(mut cache) = search_papers_cache().lock()
        && let Some(mut cached) = cache.get(&cache_key)
    {
        drop(cache);
        let conn = state.db_read()?;
        if !cached.results.is_empty() {
            let lookup = LocalPaperLookupIndex::load(&conn)?;
            for r in &mut cached.results {
                r.in_library_paper_id = lookup.find(
                    r.doi.as_deref(),
                    r.arxiv_id.as_deref(),
                    Some(&r.title),
                    r.year,
                );
            }
        }
        return Ok(cached);
    }

    let inflight_cell = {
        let mut map = inflight_searches()
            .lock()
            .map_err(|_| AppError::unknown("In-flight search coalescer lock poisoned"))?;
        Arc::clone(
            map.entry(cache_key.clone())
                .or_insert_with(|| Arc::new(tokio::sync::OnceCell::new())),
        )
    };

    let cell_for_guard = Arc::clone(&inflight_cell);
    let cache_key_for_flight = cache_key.clone();
    let endpoints_cloned = endpoints.clone();
    let query_owned = query.to_string();
    let sort_by_owned = input.sort_by.clone();
    let open_access_only = input.open_access_only;
    let year_from = input.year_from;
    let year_to = input.year_to;

    let shared_res = inflight_cell
        .get_or_init(|| async move {
            let _cleanup = InflightSearchCleanupGuard {
                key: cache_key_for_flight.clone(),
                cell: cell_for_guard,
            };

            let http = shared_provider_http().map_err(|e| (e.code, e.message))?;

            let want_arxiv = selected.contains(&AcademicProviderId::Arxiv);
            let want_dblp = selected.contains(&AcademicProviderId::Dblp);
            let want_oa = selected.contains(&AcademicProviderId::Openalex);
            let want_cr = selected.contains(&AcademicProviderId::Crossref);
            let want_pubmed = selected.contains(&AcademicProviderId::Pubmed);
            let want_biorxiv = selected.contains(&AcademicProviderId::Biorxiv);

            let (arxiv_res, dblp_res, oa_res, s2_res, cr_res, pubmed_res, biorxiv_res) = tokio::join!(
                async {
                    if want_arxiv {
                        Some(
                            search_arxiv(http, &endpoints_cloned, &query_owned, limit).await,
                        )
                    } else {
                        None
                    }
                },
                async {
                    if want_dblp {
                        Some(search_dblp(http, &endpoints_cloned, &query_owned, limit).await)
                    } else {
                        None
                    }
                },
                async {
                    if want_oa {
                        Some(
                            search_openalex(
                                http,
                                &endpoints_cloned,
                                &query_owned,
                                limit,
                                year_from,
                                year_to,
                            )
                            .await,
                        )
                    } else {
                        None
                    }
                },
                async {
                    if want_s2 {
                        Some(
                            search_s2(
                                http,
                                &endpoints_cloned,
                                s2_api_key.as_deref(),
                                &query_owned,
                                limit,
                                year_from,
                                year_to,
                            )
                            .await,
                        )
                    } else {
                        None
                    }
                },
                async {
                    if want_cr {
                        Some(
                            search_crossref(http, &endpoints_cloned, &query_owned, limit)
                                .await,
                        )
                    } else {
                        None
                    }
                },
                async {
                    if want_pubmed {
                        Some(
                            search_pubmed(
                                http,
                                &endpoints_cloned,
                                &query_owned,
                                limit,
                                year_from,
                                year_to,
                            )
                            .await,
                        )
                    } else {
                        None
                    }
                },
                async {
                    if want_biorxiv {
                        Some(
                            search_biorxiv(
                                http,
                                &endpoints_cloned,
                                &query_owned,
                                limit,
                                year_from,
                                year_to,
                            )
                            .await,
                        )
                    } else {
                        None
                    }
                }
            );

            let mut statuses = Vec::new();
            let mut raw_results = Vec::new();

            for (prov, res_opt) in [
                (AcademicProviderId::Arxiv, arxiv_res),
                (AcademicProviderId::Dblp, dblp_res),
                (AcademicProviderId::Openalex, oa_res),
                (AcademicProviderId::SemanticScholar, s2_res),
                (AcademicProviderId::Crossref, cr_res),
                (AcademicProviderId::Pubmed, pubmed_res),
                (AcademicProviderId::Biorxiv, biorxiv_res),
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

            // Post-hoc client filter (handles providers without native range params: arXiv/DBLP/Crossref)
            if let Some(yf) = year_from {
                merged.retain(|r| r.year.is_some_and(|y| y >= yf));
            }
            if let Some(yt) = year_to {
                merged.retain(|r| r.year.is_some_and(|y| y <= yt));
            }
            if open_access_only == Some(true) {
                merged.retain(|r| r.is_open_access || r.pdf_url.is_some());
            }

            match sort_by_owned.as_deref() {
                Some("citations") => merged.sort_by_key(|b| std::cmp::Reverse(b.citation_count)),
                Some("year") => merged.sort_by_key(|b| std::cmp::Reverse(b.year.unwrap_or(0))),
                _ => {}
            }

            let has_errors = statuses.iter().any(|s| !s.ok);
            for r in &mut merged {
                r.in_library_paper_id = None;
            }

            let unhydrated = PaperSearchResponse {
                results: merged,
                provider_statuses: statuses,
            };

            if !has_errors && let Ok(mut cache) = search_papers_cache().lock() {
                cache.insert(cache_key_for_flight, unhydrated.clone());
            }

            Ok(unhydrated)
        })
        .await;

    let mut response = match shared_res {
        Ok(resp) => resp.clone(),
        Err((code, msg)) => return Err(AppError::new(code, msg.clone())),
    };

    // Rehydrate inLibraryPaperId against caller's SQLite DB
    {
        let conn = state.db_read()?;
        if !response.results.is_empty() {
            let lookup = LocalPaperLookupIndex::load(&conn)?;
            for r in &mut response.results {
                r.in_library_paper_id = lookup.find(
                    r.doi.as_deref(),
                    r.arxiv_id.as_deref(),
                    Some(&r.title),
                    r.year,
                );
            }
        }
    }

    Ok(response)
}

pub async fn search_papers_with_endpoints(
    state: &Arc<AppState>,
    input: PaperSearchInput,
    endpoints: &ProviderEndpoints,
) -> AppResult<PaperSearchResponse> {
    let extended = ExtendedProviderEndpoints::from(endpoints);
    search_papers_with_extended_endpoints(state, input, &extended).await
}

pub async fn research_paper_search(
    state: &Arc<AppState>,
    input: PaperSearchInput,
) -> AppResult<PaperSearchResponse> {
    search_papers_with_extended_endpoints(state, input, &ExtendedProviderEndpoints::default()).await
}

pub enum ParsedIdentifier {
    Doi(String),
    Arxiv(String),
}

fn percent_decode_bytes(raw: &str) -> Vec<u8> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((h << 4) | l) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn percent_encode_path_segment(seg: &str) -> String {
    let mut out = String::with_capacity(seg.len());
    for &b in seg.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b':') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub(crate) fn encode_url_path_identifier(
    raw: &str,
    allow_path_slashes: bool,
) -> AppResult<String> {
    if raw.chars().any(|c| c.is_control() || c == '\\') {
        return Err(AppError::invalid_input(
            "URL identifier contains forbidden control characters or backslashes",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_input("URL identifier cannot be empty"));
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err(AppError::invalid_input(
            "URL identifier contains forbidden whitespace characters",
        ));
    }

    let decoded = percent_decode_bytes(trimmed);
    if decoded
        .iter()
        .any(|&b| b <= 0x20 || b == 0x7f || b == b'\\')
    {
        return Err(AppError::invalid_input(
            "URL identifier contains encoded whitespace, control characters, or backslashes",
        ));
    }
    for dec_seg in decoded.split(|&b| b == b'/') {
        if dec_seg == b"." || dec_seg == b".." {
            return Err(AppError::invalid_input(
                "URL identifier must not contain '.' or '..' path traversal segments",
            ));
        }
    }
    for raw_seg in trimmed.split('/') {
        if raw_seg == "." || raw_seg == ".." {
            return Err(AppError::invalid_input(
                "URL identifier must not contain '.' or '..' path traversal segments",
            ));
        }
        if allow_path_slashes && raw_seg.is_empty() {
            return Err(AppError::invalid_input(
                "URL identifier contains empty '/' path segment",
            ));
        }
    }

    if allow_path_slashes {
        let encoded_segments: Vec<String> = trimmed
            .split('/')
            .map(percent_encode_path_segment)
            .collect();
        Ok(encoded_segments.join("/"))
    } else {
        Ok(percent_encode_path_segment(trimmed))
    }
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
    let s2_api_key = state
        .secrets
        .get(S2_API_KEY_SECRET_NAME)
        .ok()
        .flatten();
    let s2_key_hash = hash_optional_secret(s2_api_key.as_deref());

    let (canonical_kind, canonical_id) = match &parsed {
        ParsedIdentifier::Doi(doi) => ("doi", doi.clone()),
        ParsedIdentifier::Arxiv(aid) => ("arxiv", aid.clone()),
    };

    let cache_key = LookupCacheKey {
        arxiv_base_url: endpoints.arxiv_base_url.trim_end_matches('/').to_string(),
        openalex_base_url: endpoints.openalex_base_url.trim_end_matches('/').to_string(),
        s2_base_url: endpoints.s2_base_url.trim_end_matches('/').to_string(),
        crossref_base_url: endpoints.crossref_base_url.trim_end_matches('/').to_string(),
        canonical_kind,
        canonical_id,
        s2_api_key_hash: s2_key_hash,
    };

    if let Ok(mut cache) = lookup_identifier_cache().lock()
        && let Some(hit) = cache.get(&cache_key)
    {
        return Ok(hit);
    }

    let http = shared_provider_http()?;
    let mut s2_headers = Vec::new();
    if let Some(key) = s2_api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        s2_headers.push(("x-api-key", key.to_string()));
    }

    let (candidates, had_transient_error): (Vec<PaperSearchResult>, bool) = match parsed {
        ParsedIdentifier::Doi(doi) => {
            let enc_doi = encode_url_path_identifier(&doi, true)?;
            let cr_url = format!(
                "{}/{}",
                endpoints.crossref_base_url.trim_end_matches('/'),
                enc_doi
            );
            let oa_url = format!(
                "{}/https://doi.org/{}",
                endpoints.openalex_base_url.trim_end_matches('/'),
                enc_doi
            );
            let s2_url = format!(
                "{}/paper/DOI:{}?fields=title,authors,abstract,year,venue,externalIds,url,openAccessPdf,isOpenAccess,citationCount,referenceCount",
                endpoints.s2_base_url.trim_end_matches('/'),
                enc_doi
            );

            let (cr_r, oa_r, s2_r) = tokio::join!(
                async {
                    match get_with_retry(http, &cr_url, &[], endpoints.max_retry_wait_ms).await {
                        Ok(resp) => match resp.json::<serde_json::Value>().await {
                            Ok(j) => (j.get("message").and_then(parse_crossref_item), false),
                            Err(_) => (None, false),
                        },
                        Err(e) => (None, is_transient_provider_error(&e)),
                    }
                },
                async {
                    match get_with_retry(http, &oa_url, &[], endpoints.max_retry_wait_ms).await {
                        Ok(resp) => match resp.json::<serde_json::Value>().await {
                            Ok(j) => (parse_openalex_work(&j), false),
                            Err(_) => (None, false),
                        },
                        Err(e) => (None, is_transient_provider_error(&e)),
                    }
                },
                async {
                    match get_with_retry(http, &s2_url, &s2_headers, endpoints.max_retry_wait_ms)
                        .await
                    {
                        Ok(resp) => match resp.json::<serde_json::Value>().await {
                            Ok(j) => (parse_s2_paper(&j), false),
                            Err(_) => (None, false),
                        },
                        Err(e) => (None, is_transient_provider_error(&e)),
                    }
                }
            );
            let transient = cr_r.1 || oa_r.1 || s2_r.1;
            let list = [cr_r.0, oa_r.0, s2_r.0].into_iter().flatten().collect();
            (list, transient)
        }
        ParsedIdentifier::Arxiv(aid) => {
            let enc_aid = encode_url_path_identifier(&aid, true)?;
            let mut ax_url = reqwest::Url::parse(&endpoints.arxiv_base_url)
                .map_err(|e| AppError::invalid_input(format!("Invalid arXiv URL: {e}")))?;
            ax_url.query_pairs_mut().append_pair("id_list", &aid);

            let s2_url = format!(
                "{}/paper/ARXIV:{}?fields=title,authors,abstract,year,venue,externalIds,url,openAccessPdf,isOpenAccess,citationCount,referenceCount",
                endpoints.s2_base_url.trim_end_matches('/'),
                enc_aid
            );

            let (ax_r, s2_r) = tokio::join!(
                async {
                    match get_with_retry(http, ax_url.as_str(), &[], endpoints.max_retry_wait_ms)
                        .await
                    {
                        Ok(resp) => match resp.text().await {
                            Ok(body) => (
                                parse_arxiv_atom(&body).ok().and_then(|v| v.into_iter().next()),
                                false,
                            ),
                            Err(_) => (None, false),
                        },
                        Err(e) => (None, is_transient_provider_error(&e)),
                    }
                },
                async {
                    match get_with_retry(http, &s2_url, &s2_headers, endpoints.max_retry_wait_ms)
                        .await
                    {
                        Ok(resp) => match resp.json::<serde_json::Value>().await {
                            Ok(j) => (parse_s2_paper(&j), false),
                            Err(_) => (None, false),
                        },
                        Err(e) => (None, is_transient_provider_error(&e)),
                    }
                }
            );
            let transient = ax_r.1 || s2_r.1;
            let list = [ax_r.0, s2_r.0].into_iter().flatten().collect();
            (list, transient)
        }
    };

    let result = merge_and_deduplicate_results(candidates)
        .into_iter()
        .next()
        .ok_or_else(|| {
            AppError::http(format!(
                "No paper metadata found for identifier: {identifier}"
            ))
        })?;

    if !had_transient_error && let Ok(mut cache) = lookup_identifier_cache().lock() {
        cache.insert(cache_key, result.clone());
    }

    Ok(result)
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
    use tempfile::{TempDir, tempdir};
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn build_test_state() -> (Arc<AppState>, TempDir) {
        let dir = tempdir().unwrap();
        let conn = open_memory().unwrap();
        let http = crate::http_client();
        let state = Arc::new(AppState {
            db: Mutex::new(conn),
            secrets: Arc::new(MemoryStore::new()),
            http: http.clone(),
            llm: Arc::new(LlmGateway::new(http)),
            streams: Arc::new(Mutex::new(HashMap::new())),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            import_locks: Arc::new(Mutex::new(HashMap::new())),
            sidecar: Arc::new(SidecarManager::with_dirs(
                None,
                Some(dir.path().to_path_buf()),
            )),
            data_dir: dir.path().to_path_buf(),
            resource_dir: None,
            app_version: "0.1.0".to_string(),
        });
        (state, dir)
    }

    fn mock_extended_endpoints(server: &MockServer) -> ExtendedProviderEndpoints {
        ExtendedProviderEndpoints {
            arxiv_base_url: format!("{}/arxiv", server.uri()),
            dblp_base_url: format!("{}/dblp", server.uri()),
            openalex_base_url: format!("{}/openalex", server.uri()),
            s2_base_url: format!("{}/s2", server.uri()),
            crossref_base_url: format!("{}/crossref", server.uri()),
            pubmed_base_url: format!("{}/pubmed", server.uri()),
            europepmc_base_url: format!("{}/europepmc", server.uri()),
            max_retry_wait_ms: 10,
        }
    }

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

        let dblp_json = serde_json::json!({
            "result": {
                "hits": {
                    "hit": [{
                        "info": {
                            "authors": {
                                "author": [
                                    { "text": "Ashish Vaswani" },
                                    { "text": "Noam Shazeer" }
                                ]
                            },
                            "title": "Attention is All you Need.",
                            "venue": "NeurIPS",
                            "year": "2017",
                            "key": "conf/nips/VaswaniSPUJGKP17",
                            "doi": "10.5555/3295222.3295349",
                            "ee": "https://proceedings.neurips.cc/paper/2017/hash/3f5ee243547dee91fbd053c1c4a845aa-Abstract.html"
                        }
                    }]
                }
            }
        });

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
            .and(path("/dblp"))
            .respond_with(ResponseTemplate::new(200).set_body_json(dblp_json))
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

        let (state, _dir) = build_test_state();
        let endpoints = mock_extended_endpoints(&server);

        let resp = search_papers_with_extended_endpoints(
            &state,
            PaperSearchInput {
                query: "Attention Is All You Need".to_string(),
                ..Default::default()
            },
            &endpoints,
        )
        .await
        .unwrap();

        assert_eq!(resp.provider_statuses.len(), 5);
        assert!(
            resp.provider_statuses
                .iter()
                .all(|s| s.provider != AcademicProviderId::Pubmed
                    && s.provider != AcademicProviderId::Biorxiv)
        );
        assert_eq!(resp.results.len(), 1);
        let r = &resp.results[0];
        assert_eq!(r.sources.len(), 4);
        assert!(r.sources.contains(&AcademicProviderId::Arxiv));
        assert!(r.sources.contains(&AcademicProviderId::Dblp));
        assert!(r.sources.contains(&AcademicProviderId::Openalex));
        assert!(r.sources.contains(&AcademicProviderId::Crossref));
        assert_eq!(r.venue.as_deref(), Some("NeurIPS"));
        assert_eq!(r.authors, vec!["Ashish Vaswani", "Noam Shazeer"]);
        assert_eq!(r.citation_count, 98_000);
        assert_eq!(r.arxiv_id.as_deref(), Some("1706.03762"));
        assert_eq!(
            r.openalex_id.as_deref(),
            Some("https://openalex.org/W2626778328")
        );

        let s2_status = resp
            .provider_statuses
            .iter()
            .find(|s| s.provider == AcademicProviderId::SemanticScholar)
            .unwrap();
        assert!(!s2_status.ok);
        assert_eq!(s2_status.error_code.as_deref(), Some("rate_limited"));
    }

    #[tokio::test]
    async fn search_dblp_parses_polymorphic_authors_and_merges_with_arxiv_and_openalex() {
        let server = MockServer::start().await;

        let dblp_json = serde_json::json!({
            "result": {
                "hits": {
                    "hit": [
                        {
                            "info": {
                                "authors": {
                                    "author": { "@pid": "10/1234", "text": "Kaiming He" }
                                },
                                "title": "Denoising Autoencoders Revisited.",
                                "venue": "CoRR",
                                "year": "2024",
                                "key": "journals/corr/abs-2401-01234",
                                "ee": "http://arxiv.org/abs/2401.01234v2"
                            }
                        },
                        {
                            "info": {
                                "authors": {
                                    "author": [
                                        { "@pid": "11/1", "text": "Tri Dao" },
                                        { "@pid": "11/2", "text": "Jay Shah" }
                                    ]
                                },
                                "title": "FlashAttention-3: Fast and Accurate Attention with Asynchrony.",
                                "venue": "NeurIPS",
                                "year": "2024",
                                "key": "conf/nips/ShahD24",
                                "ee": [
                                    "https://proceedings.neurips.cc/paper/2024/flash3",
                                    "https://arxiv.org/abs/2407.08608"
                                ]
                            }
                        },
                        {
                            "info": {
                                "authors": {
                                    "author": ["Ada Lovelace", "Alan Turing"]
                                },
                                "title": "Algorithmic Foundations of Symbolic Computation.",
                                "venue": ["ICLR", "Workshop"],
                                "year": 2023,
                                "key": "conf/iclr/LovelaceT23",
                                "access": "open",
                                "ee": "https://openreview.net/pdf?id=abc123.pdf"
                            }
                        }
                    ]
                }
            }
        });

        let arxiv_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <entry>
    <id>http://arxiv.org/abs/2407.08608v1</id>
    <published>2024-07-11T17:00:00Z</published>
    <title>FlashAttention-3: Fast and Accurate Attention with Asynchrony</title>
    <summary>Hardware-aware asynchronous FP8 attention kernels for Hopper GPUs.</summary>
    <author><name>Jay Shah</name></author>
    <author><name>Tri Dao</name></author>
    <link rel="alternate" type="text/html" href="http://arxiv.org/abs/2407.08608v1"/>
    <link title="pdf" type="application/pdf" href="http://arxiv.org/pdf/2407.08608v1"/>
  </entry>
</feed>"#;

        let openalex_json = serde_json::json!({
            "results": [{
                "id": "https://openalex.org/W4400123456",
                "title": "FlashAttention-3: Fast and Accurate Attention with Asynchrony",
                "doi": "https://doi.org/10.48550/arxiv.2407.08608",
                "ids": { "arxiv": "https://arxiv.org/abs/2407.08608" },
                "publication_year": 2024,
                "cited_by_count": 512,
                "referenced_works_count": 48,
                "authorships": [
                    {"author": {"display_name": "Jay Shah"}},
                    {"author": {"display_name": "Tri Dao"}},
                    {"author": {"display_name": "Ganesh Bikshandi"}}
                ],
                "open_access": {"is_oa": true},
                "primary_location": {
                    "pdf_url": "https://arxiv.org/pdf/2407.08608.pdf",
                    "source": {"display_name": "arXiv"}
                }
            }]
        });

        Mock::given(method("GET"))
            .and(path("/dblp"))
            .and(query_param("format", "json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(dblp_json))
            .mount(&server)
            .await;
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

        let (state, _dir) = build_test_state();
        let endpoints = mock_extended_endpoints(&server);

        let resp = search_papers_with_extended_endpoints(
            &state,
            PaperSearchInput {
                query: "FlashAttention".to_string(),
                providers: Some(vec![
                    AcademicProviderId::Arxiv,
                    AcademicProviderId::Dblp,
                    AcademicProviderId::Openalex,
                ]),
                ..Default::default()
            },
            &endpoints,
        )
        .await
        .unwrap();

        assert_eq!(resp.results.len(), 3);

        // 1. Merged FlashAttention-3 hit: keeps NeurIPS from DBLP + abstract & PDF from arXiv + citations & 3 authors from OpenAlex
        let flash = resp
            .results
            .iter()
            .find(|r| r.title.contains("FlashAttention-3"))
            .expect("FlashAttention-3 result");
        assert_eq!(flash.sources.len(), 3);
        assert!(flash.sources.contains(&AcademicProviderId::Arxiv));
        assert!(flash.sources.contains(&AcademicProviderId::Dblp));
        assert!(flash.sources.contains(&AcademicProviderId::Openalex));
        assert_eq!(flash.venue.as_deref(), Some("NeurIPS"));
        assert!(
            flash
                .abstract_text
                .as_deref()
                .unwrap_or("")
                .contains("Hopper GPUs")
        );
        assert_eq!(
            flash.pdf_url.as_deref(),
            Some("https://arxiv.org/pdf/2407.08608v1")
        );
        assert_eq!(flash.citation_count, 512);
        assert_eq!(flash.authors.len(), 3);

        // 2. Single-author object DBLP hit with arXiv ee URL
        let single_author = resp
            .results
            .iter()
            .find(|r| r.external_id == "journals/corr/abs-2401-01234")
            .expect("single-author DBLP hit");
        assert_eq!(single_author.authors, vec!["Kaiming He"]);
        assert_eq!(single_author.arxiv_id.as_deref(), Some("2401.01234"));
        assert_eq!(
            single_author.pdf_url.as_deref(),
            Some("https://arxiv.org/pdf/2401.01234.pdf")
        );
        assert!(single_author.is_open_access);

        // 3. String-array author & array venue DBLP hit
        let string_authors = resp
            .results
            .iter()
            .find(|r| r.external_id == "conf/iclr/LovelaceT23")
            .expect("string-array author DBLP hit");
        assert_eq!(string_authors.authors, vec!["Ada Lovelace", "Alan Turing"]);
        assert_eq!(string_authors.venue.as_deref(), Some("ICLR / Workshop"));
        assert_eq!(string_authors.year, Some(2023));
        assert!(string_authors.is_open_access);
    }

    #[tokio::test]
    async fn search_pubmed_two_step_json_and_server_side_year_filters() {
        let server = MockServer::start().await;

        let esearch_json = serde_json::json!({
            "esearchresult": {
                "count": "2",
                "retmax": "10",
                "idlist": ["38123456", "37654321"]
            }
        });

        let esummary_json = serde_json::json!({
            "result": {
                "uids": ["38123456", "37654321"],
                "38123456": {
                    "uid": "38123456",
                    "pubdate": "2024 Mar 15",
                    "source": "Nat Med",
                    "fulljournalname": "Nature Medicine",
                    "title": "In vivo <i>CRISPR-Cas9</i> therapeutic editing.",
                    "authors": [
                        { "name": "Smith JA", "authtype": "Author" },
                        { "name": "Doe B", "authtype": "Author" }
                    ],
                    "articleids": [
                        { "idtype": "pubmed", "value": "38123456" },
                        { "idtype": "doi", "value": "10.1038/s41591-024-00001-x" },
                        { "idtype": "pmc", "value": "PMC10987654" }
                    ]
                },
                "37654321": {
                    "uid": "37654321",
                    "pubdate": "2022 Nov",
                    "source": "Science",
                    "fulljournalname": "",
                    "title": "Prime editing efficiency across cell lines.",
                    "authors": [
                        { "name": "Chen L", "authtype": "Author" }
                    ],
                    "articleids": [
                        { "idtype": "pubmed", "value": "37654321" },
                        { "idtype": "doi", "value": "10.1126/science.abc1234" }
                    ]
                }
            }
        });

        Mock::given(method("GET"))
            .and(path("/pubmed/esearch.fcgi"))
            .and(query_param("db", "pubmed"))
            .and(query_param("term", "CRISPR"))
            .and(query_param("retmode", "json"))
            .and(query_param("datetype", "pdat"))
            .and(query_param("mindate", "2021"))
            .and(query_param("maxdate", "2024"))
            .respond_with(ResponseTemplate::new(200).set_body_json(esearch_json))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/pubmed/esummary.fcgi"))
            .and(query_param("db", "pubmed"))
            .and(query_param("id", "38123456,37654321"))
            .and(query_param("retmode", "json"))
            .respond_with(ResponseTemplate::new(200).set_body_json(esummary_json))
            .expect(1)
            .mount(&server)
            .await;

        let (state, _dir) = build_test_state();
        let endpoints = mock_extended_endpoints(&server);

        let resp = search_papers_with_extended_endpoints(
            &state,
            PaperSearchInput {
                query: "CRISPR".to_string(),
                providers: Some(vec![AcademicProviderId::Pubmed]),
                year_from: Some(2021),
                year_to: Some(2024),
                limit: Some(10),
                ..Default::default()
            },
            &endpoints,
        )
        .await
        .unwrap();

        assert_eq!(resp.provider_statuses.len(), 1);
        assert!(resp.provider_statuses[0].ok);
        assert_eq!(resp.results.len(), 2);

        let first = &resp.results[0];
        assert_eq!(first.source_provider, AcademicProviderId::Pubmed);
        assert_eq!(first.external_id, "38123456");
        assert_eq!(first.title, "In vivo CRISPR-Cas9 therapeutic editing");
        assert_eq!(first.authors, vec!["Smith JA", "Doe B"]);
        assert_eq!(first.venue.as_deref(), Some("Nature Medicine"));
        assert_eq!(first.year, Some(2024));
        assert_eq!(first.doi.as_deref(), Some("10.1038/s41591-024-00001-x"));
        assert_eq!(
            first.url.as_deref(),
            Some("https://pubmed.ncbi.nlm.nih.gov/38123456/")
        );
        assert_eq!(
            first.pdf_url.as_deref(),
            Some("https://europepmc.org/backend/ptpmcrender.fcgi?accid=PMC10987654&blobtype=pdf")
        );
        assert!(first.is_open_access);

        let second = &resp.results[1];
        assert_eq!(second.external_id, "37654321");
        assert_eq!(second.venue.as_deref(), Some("Science"));
        assert_eq!(second.year, Some(2022));
        assert!(second.pdf_url.is_none());
        assert!(!second.is_open_access);
    }

    #[tokio::test]
    async fn search_biorxiv_europepmc_preprints_and_server_side_pub_year() {
        let server = MockServer::start().await;

        let epmc_json = serde_json::json!({
            "hitCount": 2,
            "resultList": {
                "result": [
                    {
                        "id": "PPR789012",
                        "source": "PPR",
                        "doi": "10.1101/2024.01.15.575789",
                        "title": "Single-cell foundation models for spatial transcriptomics.",
                        "authorList": {
                            "author": [
                                { "fullName": "Alice Chen" },
                                { "firstName": "Bob", "lastName": "Lee" }
                            ]
                        },
                        "pubYear": "2024",
                        "isOpenAccess": "Y",
                        "citedByCount": 14,
                        "abstractText": "<p>We introduce a foundation model for <i>spatial</i> transcriptomics.</p>",
                        "bookOrReportDetails": {
                            "publisher": "bioRxiv",
                            "yearOfPublication": 2024
                        },
                        "fullTextUrlList": {
                            "fullTextUrl": [
                                {
                                    "documentStyle": "pdf",
                                    "site": "bioRxiv",
                                    "url": "https://www.biorxiv.org/content/10.1101/2024.01.15.575789v2.full.pdf"
                                },
                                {
                                    "documentStyle": "html",
                                    "site": "Europe_PMC",
                                    "url": "https://europepmc.org/article/PPR/PPR789012"
                                }
                            ]
                        }
                    },
                    {
                        "id": "PPR654321",
                        "source": "PPR",
                        "doi": "10.1101/2023.08.10.23293900",
                        "title": "Clinical risk stratification with multimodal EHR transformers.",
                        "authorString": "Carol Wu, David Kim.",
                        "pubYear": "2023",
                        "bookOrReportDetails": {
                            "publisher": "medRxiv",
                            "yearOfPublication": 2023
                        }
                    }
                ]
            }
        });

        Mock::given(method("GET"))
            .and(path("/europepmc"))
            .and(query_param(
                "query",
                "(SRC:PPR) AND (spatial transcriptomics) AND PUB_YEAR:[2022 TO 2025]",
            ))
            .and(query_param("format", "json"))
            .and(query_param("resultType", "core"))
            .and(query_param("pageSize", "12"))
            .respond_with(ResponseTemplate::new(200).set_body_json(epmc_json))
            .expect(1)
            .mount(&server)
            .await;

        let (state, _dir) = build_test_state();
        let endpoints = mock_extended_endpoints(&server);

        let resp = search_papers_with_extended_endpoints(
            &state,
            PaperSearchInput {
                query: "spatial transcriptomics".to_string(),
                providers: Some(vec![AcademicProviderId::Biorxiv]),
                year_from: Some(2022),
                year_to: Some(2025),
                limit: Some(12),
                ..Default::default()
            },
            &endpoints,
        )
        .await
        .unwrap();

        assert_eq!(resp.provider_statuses.len(), 1);
        assert!(resp.provider_statuses[0].ok);
        assert_eq!(resp.results.len(), 2);

        let bio = &resp.results[0];
        assert_eq!(bio.source_provider, AcademicProviderId::Biorxiv);
        assert_eq!(bio.external_id, "PPR789012");
        assert_eq!(bio.venue.as_deref(), Some("bioRxiv"));
        assert_eq!(bio.year, Some(2024));
        assert_eq!(bio.authors, vec!["Alice Chen", "Bob Lee"]);
        assert_eq!(
            bio.abstract_text.as_deref(),
            Some("We introduce a foundation model for spatial transcriptomics.")
        );
        assert_eq!(
            bio.pdf_url.as_deref(),
            Some("https://www.biorxiv.org/content/10.1101/2024.01.15.575789v2.full.pdf")
        );
        assert_eq!(
            bio.url.as_deref(),
            Some("https://europepmc.org/article/PPR/PPR789012")
        );
        assert_eq!(bio.citation_count, 14);
        assert!(bio.is_open_access);

        let med = &resp.results[1];
        assert_eq!(med.venue.as_deref(), Some("medRxiv"));
        assert_eq!(med.authors, vec!["Carol Wu", "David Kim"]);
        assert_eq!(
            med.pdf_url.as_deref(),
            Some("https://www.medrxiv.org/content/10.1101/2023.08.10.23293900v1.full.pdf")
        );
        assert!(med.is_open_access);
    }

    #[tokio::test]
    async fn server_side_year_filters_for_openalex_and_s2_and_posthoc_for_dblp() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/openalex"))
            .and(query_param("filter", "publication_year:2022-2024"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "results": [{
                    "id": "https://openalex.org/W2024",
                    "title": "Modern Diffusion Transformers",
                    "publication_year": 2024,
                    "doi": "https://doi.org/10.1000/dit.2024"
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/s2/paper/search"))
            .and(query_param("year", "2022-2024"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "data": [{
                    "paperId": "s2_2023",
                    "title": "Scalable Vision Mamba Backbones",
                    "year": 2023
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/dblp"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": {
                    "hits": {
                        "hit": [
                            {
                                "info": {
                                    "title": "Legacy CNN Baseline.",
                                    "year": "2019",
                                    "venue": "CVPR",
                                    "key": "conf/cvpr/Legacy19"
                                }
                            },
                            {
                                "info": {
                                    "title": "Recent Vision Transformer Paper.",
                                    "year": "2023",
                                    "venue": "CVPR",
                                    "key": "conf/cvpr/Recent23"
                                }
                            }
                        ]
                    }
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        let (state, _dir) = build_test_state();
        let endpoints = mock_extended_endpoints(&server);

        let resp = search_papers_with_extended_endpoints(
            &state,
            PaperSearchInput {
                query: "vision transformers".to_string(),
                providers: Some(vec![
                    AcademicProviderId::Openalex,
                    AcademicProviderId::SemanticScholar,
                    AcademicProviderId::Dblp,
                ]),
                year_from: Some(2022),
                year_to: Some(2024),
                ..Default::default()
            },
            &endpoints,
        )
        .await
        .unwrap();

        assert_eq!(resp.results.len(), 3);
        assert!(resp.results.iter().all(|r| matches!(r.year, Some(2022..=2024))));
        assert!(resp.results.iter().all(|r| r.external_id != "conf/cvpr/Legacy19"));
    }

    #[tokio::test]
    async fn all_seven_providers_partial_degradation_on_500_and_429() {
        let server = MockServer::start().await;

        let arxiv_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <entry>
    <id>http://arxiv.org/abs/2402.00001v1</id>
    <published>2024-02-01T00:00:00Z</published>
    <title>ArXiv Protein Language Model</title>
    <author><name>Alice Smith</name></author>
  </entry>
</feed>"#;

        Mock::given(method("GET"))
            .and(path("/arxiv"))
            .respond_with(ResponseTemplate::new(200).set_body_string(arxiv_xml))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/dblp"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "result": {
                    "hits": {
                        "hit": [{
                            "info": {
                                "title": "DBLP Bioinformatics Conference Paper.",
                                "venue": "ISMB",
                                "year": "2024",
                                "key": "conf/ismb/Bio24",
                                "authors": { "author": { "text": "Bob Jones" } }
                            }
                        }]
                    }
                }
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/openalex"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "results": [{
                    "id": "https://openalex.org/W555",
                    "title": "OpenAlex Molecular Folding Benchmark",
                    "publication_year": 2024
                }]
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/s2/paper/search"))
            .respond_with(ResponseTemplate::new(429))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/crossref"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "message": {
                    "items": [{
                        "DOI": "10.1000/crossref.bio.2024",
                        "title": ["Crossref Structural Biology Study"],
                        "issued": { "date-parts": [[2024]] }
                    }]
                }
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/pubmed/esearch.fcgi"))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/europepmc"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "resultList": {
                    "result": [{
                        "id": "PPR900001",
                        "doi": "10.1101/2024.03.01.582001",
                        "title": "bioRxiv Single-Cell Atlas Preprint",
                        "pubYear": "2024",
                        "bookOrReportDetails": { "publisher": "bioRxiv" }
                    }]
                }
            })))
            .mount(&server)
            .await;

        let (state, _dir) = build_test_state();
        let endpoints = mock_extended_endpoints(&server);

        let resp = search_papers_with_extended_endpoints(
            &state,
            PaperSearchInput {
                query: "protein".to_string(),
                providers: Some(vec![
                    AcademicProviderId::Arxiv,
                    AcademicProviderId::Dblp,
                    AcademicProviderId::Openalex,
                    AcademicProviderId::SemanticScholar,
                    AcademicProviderId::Crossref,
                    AcademicProviderId::Pubmed,
                    AcademicProviderId::Biorxiv,
                ]),
                ..Default::default()
            },
            &endpoints,
        )
        .await
        .unwrap();

        assert_eq!(resp.provider_statuses.len(), 7);
        assert_eq!(resp.results.len(), 5);

        let ok_count = resp.provider_statuses.iter().filter(|s| s.ok).count();
        assert_eq!(ok_count, 5);

        let s2 = resp
            .provider_statuses
            .iter()
            .find(|s| s.provider == AcademicProviderId::SemanticScholar)
            .unwrap();
        assert!(!s2.ok);
        assert_eq!(s2.error_code.as_deref(), Some("rate_limited"));

        let pubmed = resp
            .provider_statuses
            .iter()
            .find(|s| s.provider == AcademicProviderId::Pubmed)
            .unwrap();
        assert!(!pubmed.ok);
        assert_eq!(pubmed.error_code.as_deref(), Some("http"));
    }

    #[tokio::test]
    async fn pubmed_empty_idlist_skips_esummary_and_normalized_title_merges_without_doi() {
        let server = MockServer::start().await;

        Mock::given(method("GET"))
            .and(path("/pubmed/esearch.fcgi"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "esearchresult": {
                    "count": "0",
                    "idlist": []
                }
            })))
            .expect(1)
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/pubmed/esummary.fcgi"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        let (state, _dir) = build_test_state();
        let endpoints = mock_extended_endpoints(&server);

        let resp = search_papers_with_extended_endpoints(
            &state,
            PaperSearchInput {
                query: "nonexistent_rare_query_xyz".to_string(),
                providers: Some(vec![AcademicProviderId::Pubmed]),
                ..Default::default()
            },
            &endpoints,
        )
        .await
        .unwrap();

        assert!(resp.results.is_empty());
        assert_eq!(resp.provider_statuses.len(), 1);
        assert!(resp.provider_statuses[0].ok);

        // Verify normalized-title deduplication merges DBLP (no abstract/PDF, venue=ICLR)
        // with arXiv (has abstract/PDF, venue=arXiv) even without shared DOI or arXiv ID.
        let merged = merge_and_deduplicate_results(vec![
            PaperSearchResult {
                external_id: "conf/iclr/Doe24".to_string(),
                source_provider: AcademicProviderId::Dblp,
                sources: vec![AcademicProviderId::Dblp],
                title: "Sparse Mixture of Experts for Long-Context Reasoning".to_string(),
                authors: vec!["Jane Doe".to_string()],
                abstract_text: None,
                year: Some(2024),
                venue: Some("ICLR".to_string()),
                doi: None,
                arxiv_id: None,
                openalex_id: None,
                s2_id: None,
                url: Some("https://dblp.org/rec/conf/iclr/Doe24".to_string()),
                pdf_url: None,
                is_open_access: false,
                citation_count: 0,
                reference_count: 0,
                bibtex_raw: None,
                in_library_paper_id: None,
            },
            PaperSearchResult {
                external_id: "2312.99999".to_string(),
                source_provider: AcademicProviderId::Arxiv,
                sources: vec![AcademicProviderId::Arxiv],
                title: "Sparse Mixture-of-Experts for Long Context Reasoning".to_string(),
                authors: vec!["Jane Doe".to_string(), "John Smith".to_string()],
                abstract_text: Some("We study sparse MoE routing for 128k context.".to_string()),
                year: Some(2023),
                venue: Some("arXiv".to_string()),
                doi: None,
                arxiv_id: Some("2312.99999".to_string()),
                openalex_id: None,
                s2_id: None,
                url: Some("https://arxiv.org/abs/2312.99999".to_string()),
                pdf_url: Some("https://arxiv.org/pdf/2312.99999.pdf".to_string()),
                is_open_access: true,
                citation_count: 42,
                reference_count: 15,
                bibtex_raw: None,
                in_library_paper_id: None,
            },
        ]);

        assert_eq!(merged.len(), 1);
        let m = &merged[0];
        assert_eq!(
            m.sources,
            vec![AcademicProviderId::Dblp, AcademicProviderId::Arxiv]
        );
        assert_eq!(m.venue.as_deref(), Some("ICLR"));
        assert_eq!(
            m.abstract_text.as_deref(),
            Some("We study sparse MoE routing for 128k context.")
        );
        assert_eq!(
            m.pdf_url.as_deref(),
            Some("https://arxiv.org/pdf/2312.99999.pdf")
        );
        assert_eq!(m.url.as_deref(), Some("https://arxiv.org/abs/2312.99999"));
        assert_eq!(m.authors, vec!["Jane Doe", "John Smith"]);
        assert!(m.is_open_access);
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

    #[test]
    fn url_path_identifier_encoder_blocks_traversal_control_chars_and_encodes_query_hash_slashes() {
        assert_eq!(
            encode_url_path_identifier("10.1002/(SICI)1097<1>?a=1#frag", true).unwrap(),
            "10.1002/%28SICI%291097%3C1%3E%3Fa%3D1%23frag"
        );
        assert_eq!(
            encode_url_path_identifier("s2_id/extra?x=1#y", false).unwrap(),
            "s2_id%2Fextra%3Fx%3D1%23y"
        );
        assert!(encode_url_path_identifier("10.1000/../admin", true).is_err());
        assert!(encode_url_path_identifier("10.1000/%2e%2e/admin", true).is_err());
        assert!(encode_url_path_identifier("10.1000//empty", true).is_err());
        assert!(encode_url_path_identifier("s2_id\r\nX-Inject: 1", false).is_err());
        assert!(encode_url_path_identifier("10.1000/with space", true).is_err());
        assert!(encode_url_path_identifier("10.1000/%20space", true).is_err());
    }

    #[tokio::test]
    async fn search_cache_rehydrates_live_in_library_id_and_bypasses_has_errors() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Instant;
        use wiremock::Respond;

        let server = MockServer::start().await;

        let oa_hits = Arc::new(AtomicUsize::new(0));
        let s2_hits = Arc::new(AtomicUsize::new(0));

        Mock::given(method("GET"))
            .and(path("/openalex"))
            .respond_with({
                let oa_hits = Arc::clone(&oa_hits);
                move |_req: &wiremock::Request| {
                    oa_hits.fetch_add(1, Ordering::SeqCst);
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "results": [{
                            "id": "https://openalex.org/W991234",
                            "title": "Cached Paper Hydration Test",
                            "doi": "https://doi.org/10.1000/r2.search.hydrate",
                            "publication_year": 2025,
                            "cited_by_count": 77
                        }]
                    }))
                }
            })
            .mount(&server)
            .await;

        struct S2Seq(Arc<AtomicUsize>);
        impl Respond for S2Seq {
            fn respond(&self, _req: &wiremock::Request) -> ResponseTemplate {
                let n = self.0.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    // First call fails with 500 -> has_errors == true -> MUST NOT cache
                    ResponseTemplate::new(500)
                } else {
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({
                        "data": [{
                            "paperId": "s2_hyd_1",
                            "title": "Cached Paper Hydration Test",
                            "year": 2025,
                            "externalIds": { "DOI": "10.1000/r2.search.hydrate" }
                        }]
                    }))
                }
            }
        }
        Mock::given(method("GET"))
            .and(path("/s2/paper/search"))
            .respond_with(S2Seq(Arc::clone(&s2_hits)))
            .mount(&server)
            .await;

        let (state, _dir) = build_test_state();
        let endpoints = mock_extended_endpoints(&server);
        let input = PaperSearchInput {
            query: "Cached Paper Hydration Test".to_string(),
            providers: Some(vec![
                AcademicProviderId::Openalex,
                AcademicProviderId::SemanticScholar,
            ]),
            ..Default::default()
        };

        // 1. S2 returns 500 -> partial error (has_errors == true) -> NOT cached
        let r1 = search_papers_with_extended_endpoints(&state, input.clone(), &endpoints)
            .await
            .unwrap();
        assert!(r1.provider_statuses.iter().any(|s| !s.ok));
        assert_eq!(oa_hits.load(Ordering::SeqCst), 1);
        assert_eq!(s2_hits.load(Ordering::SeqCst), 1);
        assert_eq!(r1.results[0].in_library_paper_id, None);

        // 2. Retry succeeds cleanly -> caches response!
        let t_uncached = Instant::now();
        let r2 = search_papers_with_extended_endpoints(&state, input.clone(), &endpoints)
            .await
            .unwrap();
        let uncached_us = t_uncached.elapsed().as_micros();
        assert!(r2.provider_statuses.iter().all(|s| s.ok));
        assert_eq!(oa_hits.load(Ordering::SeqCst), 2);
        assert_eq!(s2_hits.load(Ordering::SeqCst), 2);
        assert_eq!(r2.results[0].in_library_paper_id, None);

        // Now import the paper locally in SQLite!
        let imported_id = {
            let conn = state.db.lock().unwrap();
            let (paper, _) = create_or_dedup_paper(
                &conn,
                PaperCreateInput {
                    title: "Cached Paper Hydration Test".to_string(),
                    doi: Some("10.1000/r2.search.hydrate".to_string()),
                    year: Some(2025),
                    ..Default::default()
                },
            )
            .unwrap();
            paper.id
        };

        // 3. Third search hits cache (0 HTTP calls!) AND returns fresh inLibraryPaperId from SQLite!
        let t_cached = Instant::now();
        let r3 = search_papers_with_extended_endpoints(&state, input, &endpoints)
            .await
            .unwrap();
        let cached_us = t_cached.elapsed().as_micros();
        assert_eq!(oa_hits.load(Ordering::SeqCst), 2);
        assert_eq!(s2_hits.load(Ordering::SeqCst), 2);
        assert_eq!(
            r3.results[0].in_library_paper_id.as_deref(),
            Some(imported_id.as_str())
        );

        // Also verify lookup_by_identifier_with_endpoints 24h cache + transient error bypass
        let lookup_hits = Arc::new(AtomicUsize::new(0));
        Mock::given(method("GET"))
            .and(path("/crossref/10.1000/r2.lookup.test"))
            .respond_with({
                let lookup_hits = Arc::clone(&lookup_hits);
                move |_req: &wiremock::Request| {
                    let n = lookup_hits.fetch_add(1, Ordering::SeqCst);
                    if n == 0 {
                        ResponseTemplate::new(500)
                    } else {
                        ResponseTemplate::new(200).set_body_json(serde_json::json!({
                            "message": {
                                "DOI": "10.1000/r2.lookup.test",
                                "title": ["Lookup Cache Paper"],
                                "issued": { "date-parts": [[2025]] }
                            }
                        }))
                    }
                }
            })
            .mount(&server)
            .await;

        let core_ep = ProviderEndpoints {
            arxiv_base_url: format!("{}/arxiv", server.uri()),
            openalex_base_url: format!("{}/openalex", server.uri()),
            s2_base_url: format!("{}/s2", server.uri()),
            crossref_base_url: format!("{}/crossref", server.uri()),
            max_retry_wait_ms: 1,
        };
        // 1st lookup fails (500 from crossref, 404 from oa/s2) -> NOT cached
        assert!(
            lookup_by_identifier_with_endpoints(&state, "10.1000/r2.lookup.test", &core_ep)
                .await
                .is_err()
        );
        assert_eq!(lookup_hits.load(Ordering::SeqCst), 1);

        // 2nd lookup succeeds and caches
        let lu_ok = lookup_by_identifier_with_endpoints(&state, "10.1000/r2.lookup.test", &core_ep)
            .await
            .unwrap();
        assert_eq!(lu_ok.title, "Lookup Cache Paper");
        assert_eq!(lookup_hits.load(Ordering::SeqCst), 2);

        // 3rd lookup with URL form hits normalized cache (still 2 HTTP calls)
        let lu_cached = lookup_by_identifier_with_endpoints(
            &state,
            "https://doi.org/10.1000/R2.LOOKUP.TEST",
            &core_ep,
        )
        .await
        .unwrap();
        assert_eq!(lu_cached.title, "Lookup Cache Paper");
        assert_eq!(lookup_hits.load(Ordering::SeqCst), 2);

        eprintln!(
            "[R2 Providers Bench] search uncached={}us cached={}us",
            uncached_us, cached_us
        );
    }

    #[tokio::test]
    async fn concurrent_identical_searches_coalesce_to_single_upstream_flight() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let server = MockServer::start().await;
        let oa_calls = Arc::new(AtomicUsize::new(0));
        let oa_counter = Arc::clone(&oa_calls);

        Mock::given(method("GET"))
            .and(path("/openalex"))
            .respond_with(move |_req: &wiremock::Request| {
                oa_counter.fetch_add(1, Ordering::SeqCst);
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(60))
                    .set_body_json(serde_json::json!({
                        "results": [{
                            "id": "https://openalex.org/W999888777",
                            "display_name": "Coalesced Single-Flight Attention",
                            "publication_year": 2026,
                            "doi": "https://doi.org/10.1000/coalesce.2026",
                            "cited_by_count": 42,
                            "authorships": [{ "author": { "display_name": "Ada Lovelace" } }],
                            "open_access": { "is_oa": true, "oa_url": "https://example.org/p.pdf" }
                        }]
                    }))
            })
            .mount(&server)
            .await;

        let (state, _dir) = build_test_state();
        let ep = mock_extended_endpoints(&server);

        let mut handles = Vec::new();
        for _ in 0..5 {
            let st = Arc::clone(&state);
            let ep_clone = ep.clone();
            handles.push(tokio::spawn(async move {
                search_papers_with_extended_endpoints(
                    &st,
                    PaperSearchInput {
                        query: "coalesced single flight unique query".to_string(),
                        providers: Some(vec![AcademicProviderId::Openalex]),
                        limit: Some(10),
                        year_from: None,
                        year_to: None,
                        open_access_only: None,
                        sort_by: None,
                    },
                    &ep_clone,
                )
                .await
                .unwrap()
            }));
        }

        for h in handles {
            let res = h.await.unwrap();
            assert_eq!(res.results.len(), 1);
            assert_eq!(res.results[0].title, "Coalesced Single-Flight Attention");
        }

        assert_eq!(
            oa_calls.load(Ordering::SeqCst),
            1,
            "5 simultaneous identical searches must share a single upstream HTTP request"
        );
        assert!(
            !inflight_searches()
                .lock()
                .unwrap()
                .keys()
                .any(|k| k.query.contains("coalesced single flight unique query")),
            "RAII guard must clean up INFLIGHT_SEARCHES map after completion"
        );
    }
}
