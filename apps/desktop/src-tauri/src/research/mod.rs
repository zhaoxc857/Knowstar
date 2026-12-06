pub mod bibtex;
pub mod citations;
pub mod download;
pub mod export;
pub mod library;
pub mod providers;
pub mod types;
pub mod zotero;

pub use bibtex::{
    format_apa7, format_bibtex, format_gbt7714, format_ris, parse_bibliography,
    research_citations_export,
};
pub use citations::{
    fetch_citation_graph_with_endpoints, research_citation_graph_fetch,
    research_citation_graph_get,
};
pub use download::{
    DownloadPolicy, download_pdf_with_policy, ingest_local_pdf_into_library,
    research_paper_import_local_pdf, research_paper_ingest_pdf, verify_pdf_magic_bytes,
};
pub use export::research_compare_matrix_export_csv;
pub use library::{
    RESEARCH_LIBRARY_COURSE_ID, S2_API_KEY_SECRET_NAME, create_or_dedup_paper,
    ensure_research_library_course, extract_arxiv_id_from_url, find_existing_paper_id,
    normalize_arxiv_id, normalize_doi,
    research_note_delete, research_note_export_md, research_note_list, research_note_upsert,
    research_paper_create, research_paper_delete, research_paper_get,
    research_paper_get_by_material, research_paper_link_material, research_paper_list,
    research_paper_update, research_project_add_paper, research_project_delete,
    research_project_get, research_project_list, research_project_remove_paper,
    research_project_upsert, research_s2_key_set, research_s2_key_status,
};
pub use providers::{
    ProviderEndpoints, import_by_identifier_with_endpoints, research_paper_import_by_identifier,
    research_paper_search, search_papers_with_endpoints,
};
pub use types::*;
pub use zotero::{research_paper_import_bib, research_zotero_scan_import};
