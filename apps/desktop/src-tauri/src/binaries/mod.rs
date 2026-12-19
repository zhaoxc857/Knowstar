//! Neutral binary & offline model download manager (`{data_dir}/binaries/` and `{data_dir}/models/`).
//!
//! Populated by Phase 2 Slice A (streaming HTTP Range resume, SHA-256 verification,
//! Zip-Slip-safe archive extraction for Pandoc & Typst, and pure-Rust `bge-m3` downloader).
