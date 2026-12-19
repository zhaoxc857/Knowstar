pub mod agents_runner;
pub mod bibtex;
pub mod citations;
pub mod download;
pub use crate::epistemic;
pub mod export;
pub mod library;
pub mod linter;
pub mod providers;
pub mod types;
pub mod workbench;
pub mod workbench_commands;
pub mod zotero;

pub use agents_runner::{
    ApproveScoutCheckpointInput, ApproveScoutCheckpointResult, ClaimAuditorRunResult,
    DatasetArchitectRunResult, ExperimentAnalystRunResult, ExtractedManuscriptClaim,
    LiteratureScoutRunResult, RunClaimAuditorInput, RunDatasetArchitectInput,
    RunExperimentAnalystInput, RunLiteratureScoutInput, approve_literature_scout_checkpoint,
    extract_manuscript_claims, run_claim_citation_auditor, run_claim_citation_auditor_with_tools,
    run_dataset_architect, run_dataset_architect_with_tools, run_experiment_analyst,
    run_experiment_analyst_with_tools, run_literature_scout, run_literature_scout_with_tools,
};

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
pub use epistemic::{
    EpistemicMode, EpistemicValidateInput, EpistemicValidationReport, EpistemicViolation,
    build_epistemic_contract_block, extract_explicit_dois, validate_epistemic_output,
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
pub use linter::{LintIssue, LintSeverity, ManuscriptLintReport, run_manuscript_linters};
pub use providers::{
    ProviderEndpoints, import_by_identifier_with_endpoints, research_paper_import_by_identifier,
    research_paper_search, search_papers_with_endpoints,
};
pub use types::*;
pub use workbench::{
    CharterStatus, ClaimAudit, ClaimAuditStatus, ClaimAuditUpsertInput, DatasetRole,
    DatasetSpecStatus, ExperimentPlanStatus, ManuscriptSection, ManuscriptSectionStatus,
    ManuscriptSectionUpsertInput, PaperEvidence, PaperEvidenceUpsertInput, ResearchCharter,
    ResearchCharterUpsertInput, ResearchDatasetSpec, ResearchDatasetSpecUpsertInput,
    ResearchExperimentPlan, ResearchExperimentPlanUpsertInput, ResearchScreening,
    ResearchScreeningUpsertInput, ResultFact, ResultFactImportReport, ResultFactStatus,
    ResultFactUpsertInput, ScreeningDecisionItem, ScreeningStage, batch_decide_screening,
    delete_dataset_spec, delete_experiment_plan, find_existing_dataset_spec, get_charter,
    import_result_facts_from_csv, import_result_facts_from_file, import_result_facts_from_json,
    list_claim_audits, list_dataset_specs, list_experiment_plans, list_manuscript_sections,
    list_paper_evidence, list_result_facts, list_screening, upsert_charter, upsert_claim_audit,
    upsert_dataset_spec, upsert_experiment_plan, upsert_manuscript_section,
    upsert_paper_evidence, upsert_result_fact, upsert_screening,
};
pub use workbench_commands::{
    CompileManuscriptInput, compile_manuscript_to_artifact, delete_manuscript_section,
};
pub use zotero::{
    detect_default_zotero_dir, research_paper_import_bib, research_zotero_inspect,
    research_zotero_push_papers, research_zotero_scan_import,
};
