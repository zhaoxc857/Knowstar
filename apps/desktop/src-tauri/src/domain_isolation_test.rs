//! A former combined workspace can retain legacy rows, never registered commands.
use std::path::Path;

#[test]
fn desktop_only_registers_learning_workflows() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let library = include_str!("lib.rs");
    let (_, handler) = library.split_once("tauri::generate_handler![").unwrap();
    for forbidden in ["research_", "workbench_commands", "zotero_"] {
        assert!(
            !handler.contains(forbidden),
            "unexpected command prefix: {forbidden}"
        );
    }
    assert!(handler.contains("commands::course_list"));
    assert!(handler.contains("agent_session_start"));
    assert!(!src.join("research").exists());
    assert!(!src.join("tools/research_tools.rs").exists());
}
