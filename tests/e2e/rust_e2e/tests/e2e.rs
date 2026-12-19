//! Unified Rust E2E integration test crate (`e2e`).
//!
//! All 14 historical milestone suites are compiled into a single integration test binary
//! to avoid 14x static linking and PDB duplication while keeping every test module path
//! (`<suite>::<test_fn>`) filterable via `cargo test -p knowstar_e2e --test e2e <suite>::`.

mod cross_layer_e2e;
mod cross_layer_m2_m3_e2e;
mod m0_e2e;
mod m1_e2e;
mod m2_export_e2e;
mod m2_gateway_e2e;
mod m2_tasks_skills_e2e;
mod m3_preview_practice_e2e;
mod m3_review_export_e2e;
mod m4_tutor_e2e;
mod m5_skills_e2e;
mod m6_release_e2e;
mod r2_backend_opt_e2e;
mod research_e2e;
mod slimming_r1_r4_e2e;
