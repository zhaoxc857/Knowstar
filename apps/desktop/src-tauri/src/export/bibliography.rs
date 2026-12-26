//! Offline reference formatting for Markdown, HTML and document conversion.
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, Default)]
pub struct BibEntryRecord {
    pub material_id: Option<String>,
    pub citekey: String,
    pub bibtex_entry: String,
}

#[derive(Debug, Clone, Default)]
pub struct AcademicBibliography {
    pub entries: Vec<BibEntryRecord>,
    pub bibtex_content: String,
    pub material_to_citekey: HashMap<String, String>,
    pub alias_to_citekey: HashMap<String, String>,
    pub citekeys: HashSet<String>,
}

impl AcademicBibliography {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn resolve_key(&self, raw: &str) -> Option<&str> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(exact) = self.citekeys.get(trimmed) {
            return Some(exact.as_str());
        }
        if let Some(mapped) = self.alias_to_citekey.get(trimmed) {
            return Some(mapped.as_str());
        }
        let lower = trimmed.to_ascii_lowercase();
        self.alias_to_citekey.get(&lower).map(String::as_str)
    }

    pub fn filter_to_keys(&self, used_keys: &[String]) -> String {
        if used_keys.is_empty() {
            return self.bibtex_content.clone();
        }
        let wanted: HashSet<&str> = used_keys.iter().map(String::as_str).collect();
        let selected: Vec<&str> = self
            .entries
            .iter()
            .filter(|e| wanted.contains(e.citekey.as_str()))
            .map(|e| e.bibtex_entry.as_str())
            .collect();
        if selected.is_empty() {
            self.bibtex_content.clone()
        } else {
            let mut joined = selected.join("\n\n");
            joined.push('\n');
            joined
        }
    }
}
