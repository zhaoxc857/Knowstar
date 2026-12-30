mod agent;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::Connection;
use serde_json::json;
use std::fs;
use std::io::{Cursor, Read};
use std::path::Path;
use tempfile::tempdir;
use uuid::Uuid;

use super::*;
use crate::backup::tests::make_file_backed_state;
use crate::backup::{self, crypto, snapshot};
use crate::db::{LATEST_SCHEMA_VERSION, open_db, open_db_at_schema_version};

fn seed(db: &Connection, dir: &Path) {
    fs::create_dir_all(dir.join("materials")).unwrap();
    fs::write(dir.join("materials/lecture.pdf"), b"%PDF-1.4 fixture").unwrap();
    db.execute_batch(
        "INSERT INTO course (id, title, created_at, updated_at) VALUES ('c', '电路', 1, 1);
         INSERT INTO material (id, course_id, kind, title, file_path, sha256, page_count, parse_status, created_at, updated_at)
         VALUES ('m', 'c', 'pdf', '课件', 'materials/lecture.pdf', 'sha', 20, 'ready', 1, 1),
                ('m2', 'c', 'pdf', '另一份', 'materials/lecture.pdf', 'sha', 5, 'ready', 1, 1);"
    ).unwrap();
}

fn input(revision: i64, body: &str, refs: serde_json::Value) -> QuickNoteSaveInput {
    serde_json::from_value(json!({
        "materialId":"m", "expectedRevision":revision, "title":"学习笔记", "bodyMarkdown": body, "refs":refs
    })).unwrap()
}

fn png() -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(3, 2)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

fn image_ref(id: &str) -> serde_json::Value {
    json!({"id":id, "kind":"image", "pageStart":16, "sourceMaterialId":"m",
        "rect":{"x":0.2,"y":0.1,"width":0.5,"height":0.7},"pngBase64":STANDARD.encode(png())})
}

fn uid() -> String {
    Uuid::new_v4().to_string()
}

#[test]
fn changed_human_edits_only_count_once_and_failed_revisions_do_not_count() {
    let dir = tempdir().unwrap();
    let mut db = crate::db::open_memory().unwrap();
    seed(&db, dir.path());
    let save = |db: &mut Connection, rev, body: &str, edit: &str| {
        let mut update = input(rev, body, json!([]));
        update.edit_id = Some(edit.to_owned());
        repo::save(db, dir.path(), update)
    };
    let first = uid();
    let second = uid();
    save(&mut db, 0, "draft", &first).unwrap();
    save(&mut db, 1, "draft v2", &first).unwrap();
    save(&mut db, 2, "draft v2", &second).unwrap();
    assert!(save(&mut db, 2, "conflict", &second).is_err());
    let count = |db: &Connection| {
        db.query_row(
            "SELECT count(*) FROM study_event WHERE kind='note'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
    };
    assert_eq!(count(&db), 1);
    save(&mut db, 3, "draft v3", &second).unwrap();
    assert_eq!(count(&db), 2);
}

#[test]
fn independent_notes_survive_reopening_search_conflicts_and_trash() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.join("knowstar.db");
    let mut db = open_db(&path).unwrap();
    seed(&db, root);
    assert!(repo::get(&db, "m").unwrap().is_none());
    assert!(repo::list(&db, Default::default()).unwrap().is_empty());
    assert!(repo::save(&mut db, root, input(0, "  ", json!([]))).is_err());
    let id = uid();
    let refs =
        json!([{"id":id, "kind":"quote", "pageStart":16,"pageEnd":17, "quoteSnapshot":"跨页摘录"}]);
    let body = format!("正文 $I=V/R$ [16](ks-note-ref:{id})");
    let initial = repo::save(&mut db, root, input(0, &body, refs)).unwrap();
    assert_eq!(initial.meta.revision, 1);
    let mut other = input(0, "Another file", json!([]));
    other.material_id = "m2".into();
    repo::save(&mut db, root, other).unwrap();
    drop(db);
    let mut db = open_db(&path).unwrap();
    let current = repo::get(&db, "m").unwrap().unwrap();
    assert_eq!(current.body_markdown, body);
    assert_eq!(current.refs[0].page_end, Some(17));
    assert_eq!(current.meta.course_title, "电路");
    let page = |course: &str, offset| {
        repo::list(
            &db,
            QuickNoteListInput {
                course_id: Some(course.into()),
                limit: Some(1),
                offset: Some(offset),
                ..Default::default()
            },
        )
        .unwrap()
    };
    let first = page("c", 0);
    assert_eq!(first.len(), 1);
    let second = page("c", 1);
    assert_eq!(second.len(), 1);
    assert_ne!(first[0].meta.id, second[0].meta.id);
    assert!(page("other", 0).is_empty());
    for query in ["学习笔记", "正文", "跨页摘录"] {
        let items = repo::list(
            &db,
            QuickNoteListInput {
                query: Some(query.into()),
                material_id: Some("m".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].meta.id, current.meta.id);
    }
    let mut second_window = open_db(&path).unwrap();
    let next = repo::save(&mut db, root, input(1, "新正文", json!([]))).unwrap();
    assert_eq!(next.refs.len(), 1);
    for rev in [0, 1] {
        assert_eq!(
            repo::save(&mut second_window, root, input(rev, "过期", json!([])))
                .unwrap_err()
                .code,
            "conflict"
        );
    }
    assert_eq!(
        repo::get(&db, "m").unwrap().unwrap().body_markdown,
        "新正文"
    );
    let deleted = repo::set_deleted(&mut db, &current.meta.id, 2, true).unwrap();
    assert!(deleted.meta.deleted_at.is_some());
    assert_eq!(repo::list(&db, Default::default()).unwrap().len(), 1);
    assert_eq!(
        repo::list(
            &db,
            QuickNoteListInput {
                deleted: true,
                ..Default::default()
            }
        )
        .unwrap()
        .len(),
        1
    );
    assert_eq!(
        repo::save(&mut db, root, input(3, "覆写", json!([])))
            .unwrap_err()
            .code,
        "conflict"
    );
    assert!(repo::set_deleted(&mut db, &current.meta.id, 2, false).is_err());
    let restored = repo::set_deleted(&mut db, &current.meta.id, 3, false).unwrap();
    assert_eq!(restored.meta.revision, 4);
    assert_eq!(restored.refs[0].id, id);
    assert_eq!(
        repo::get(&db, "m2").unwrap().unwrap().body_markdown,
        "Another file"
    );
}

#[test]
fn immutable_sources_detect_page_changes_deletion_and_tutor_snapshots() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let mut db = open_db(&root.join("knowstar.db")).unwrap();
    seed(&db, root);
    db.execute("UPDATE material SET page_count=0 WHERE id='m'", [])
        .unwrap();
    let id = uid();
    let tutor = uid();
    let refs = json!([
        {"id":id,"kind":"page","pageStart":16},
        {"id":tutor,"kind":"tutor","conversationId":"s","messageId":"a","quoteSnapshot":"回答","citationsJson":"[{\"page\":20}]"}
    ]);
    let created = repo::save(&mut db, root, input(0, "snapshots", refs)).unwrap();
    assert_eq!(created.refs[0].page_start, Some(16));
    assert_eq!(
        created.refs[0].source_status,
        Some(QuickNoteSourceStatus::Available)
    );
    assert_eq!(created.refs[1].page_start, None);
    assert_eq!(
        created.refs[1].citations_json.as_deref(),
        Some("[{\"page\":20}]")
    );
    let duplicate = serde_json::to_value(&created.refs).unwrap();
    assert_eq!(
        repo::save(&mut db, root, input(1, "resend", duplicate))
            .unwrap()
            .refs
            .len(),
        2
    );
    db.execute("UPDATE material SET page_count=15 WHERE id='m'", [])
        .unwrap();
    assert_eq!(
        repo::get(&db, "m").unwrap().unwrap().refs[0].source_status,
        Some(QuickNoteSourceStatus::Changed)
    );
    db.execute(
        "UPDATE material SET sha256='new',page_count=20 WHERE id='m'",
        [],
    )
    .unwrap();
    assert_eq!(
        repo::get(&db, "m").unwrap().unwrap().meta.source_status,
        QuickNoteSourceStatus::Changed
    );
    db.execute("DELETE FROM material WHERE id='m'", []).unwrap();
    let edited = repo::save(&mut db, root, input(2, "离线修改", json!([]))).unwrap();
    assert_eq!(edited.meta.source_status, QuickNoteSourceStatus::Missing);
    assert_eq!(
        edited.refs[0].source_status,
        Some(QuickNoteSourceStatus::Missing)
    );
    assert_eq!(
        edited.refs[0].source_title_snapshot.as_deref(),
        Some("课件")
    );
    assert!(
        repo::save(
            &mut db,
            root,
            input(3, "bad", json!([{"id":uid(),"kind":"page","pageStart":1}]))
        )
        .is_err()
    );
}

#[test]
fn broken_refs_and_png_writes_roll_back_together() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let mut db = open_db(&root.join("knowstar.db")).unwrap();
    seed(&db, root);
    for invalid in [
        json!({"id":"../bad","kind":"page","pageStart":1}),
        json!({"id":uid(),"kind":"page","pageStart":0}),
        json!({"id":uid(),"kind":"page","pageStart":16,"pageEnd":15}),
        json!({"id":uid(),"kind":"page","pageStart":21}),
        json!({"id":uid(),"kind":"quote","pageStart":1,"quoteSnapshot":"  "}),
        json!({"id":uid(),"kind":"tutor","pageStart":20,"conversationId":"s","messageId":"a","quoteSnapshot":"回答"}),
        json!({"id":uid(),"kind":"tutor","citationsJson":"bad","conversationId":"s","messageId":"a","quoteSnapshot":"x"}),
        json!({"id":uid(),"kind":"image","pageStart":1,"pngBase64":"AAAA","rect":{"x":0,"y":0,"width":1,"height":1}}),
        json!({"id":uid(),"kind":"image","pageStart":1,"pngBase64":STANDARD.encode(png()),"rect":{"x":0,"y":0.9,"width":1,"height":1}}),
    ] {
        let good = uid();
        assert!(
            repo::save(
                &mut db,
                root,
                input(0, "fail", json!([image_ref(&good), invalid]))
            )
            .is_err()
        );
        assert!(repo::get(&db, "m").unwrap().is_none());
        assert!(
            !root
                .join(format!("materials/quick-notes/{good}.png"))
                .exists()
        );
    }
    let mut large = input(0, "too big", json!([]));
    large.body_markdown = "a".repeat(1_000_001);
    assert!(repo::save(&mut db, root, large).is_err());
    assert!(assets::decode_upload(&"a".repeat(7_000_000)).is_err());
    let mut bomb = png();
    bomb[16..20].copy_from_slice(&100_000_u32.to_be_bytes());
    assert!(assets::decode_upload(&STANDARD.encode(bomb)).is_err());
    let id = uid();
    let note = repo::save(&mut db, root, input(0, "image", json!([image_ref(&id)]))).unwrap();
    assert!(
        serde_json::to_value(&note).unwrap()["refs"][0]
            .get("pngBase64")
            .is_none()
    );
    let mut other = input(0, "bad", json!([image_ref(&id)]));
    other.material_id = "m2".into();
    assert!(repo::save(&mut db, root, other).is_err());
    assert!(assets::read(&db, root, &uid(), &id).is_err());
    assert!(assets::read(&db, root, &note.meta.id, "../m").is_err());
    fs::write(
        root.join(format!("materials/quick-notes/{id}.png")),
        b"tampered",
    )
    .unwrap();
    assert!(assets::read(&db, root, &note.meta.id, &id).is_err());
}

#[test]
fn exports_readable_markdown_and_only_referenced_images() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("workspace");
    let mut db = open_db(&root.join("knowstar.db")).unwrap();
    seed(&db, &root);
    let page = uid();
    let image = uid();
    let body = format!(
        "内容 [来自原文](ks-note-ref:{page})\n\n![截图](ks-note-ref:{image})\n\n![unsafe](https://example.test/x)\n\n<script>bad</script>"
    );
    let note = repo::save(
        &mut db,
        &root,
        input(
            0,
            &body,
            json!([{"id":page,"kind":"page","pageStart":16},image_ref(&image),image_ref(&uid())]),
        ),
    )
    .unwrap();
    let plan = export::prepare(&note);
    assert_eq!(plan.extension(), "zip");
    let path = dir.path().join("notes.zip");
    assert!(plan.write(&db, &root, &root.join("wrong.zip")).is_err());
    assert!(
        plan.write(&db, &root, &dir.path().join("wrong.exe"))
            .is_err()
    );
    plan.write(&db, &root, &path).unwrap();
    let mut archive = zip::ZipArchive::new(fs::File::open(path).unwrap()).unwrap();
    assert_eq!(archive.len(), 2);
    let mut text = String::new();
    archive
        .by_name("note.md")
        .unwrap()
        .read_to_string(&mut text)
        .unwrap();
    assert!(text.contains("课件") && text.contains("16"));
    assert!(
        !text.contains("ks-note-ref:") && !text.contains("https:") && !text.contains("<script>")
    );
    assert!(text.contains(&format!("assets/{image}.png")));
    let mut data = Vec::new();
    archive
        .by_name(&format!("assets/{image}.png"))
        .unwrap()
        .read_to_end(&mut data)
        .unwrap();
    assert_eq!(data, png());
    let existing = dir.path().join("existing.zip");
    fs::write(&existing, b"prior contents").unwrap();
    fs::remove_file(root.join(format!("materials/quick-notes/{image}.png"))).unwrap();
    assert_eq!(
        plan.write(&db, &root, &existing).unwrap_err().code,
        "attachment_unavailable"
    );
    assert_eq!(fs::read(&existing).unwrap(), b"prior contents");
    let plain = repo::save(&mut db, &root, input(1, "# 无图", json!([]))).unwrap();
    assert_eq!(
        plan.write(&db, &root, &existing).unwrap_err().code,
        "conflict"
    );
    let path = dir.path().join("note.md");
    export::prepare(&plain).write(&db, &root, &path).unwrap();
    assert!(fs::read_to_string(path).unwrap().contains("# 无图"));
}

#[test]
fn v17_file_copy_upgrades_preserve_legacy_learning_research_and_annotation_rows() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let path = root.join("legacy.db");
    let original = open_db_at_schema_version(&path, 17).unwrap();
    seed(&original, root);
    original.execute_batch(
        "INSERT INTO material_annotation(id,material_id,page,kind,created_at,updated_at)
         VALUES ('a','m',5,'bookmark',1,1),('b','m',3,'highlight',1,1);
         INSERT INTO research_project(id,title,created_at,updated_at) VALUES ('p','legacy',1,1);
         INSERT INTO flashcard(id,course_id,material_id,front,back,created_at,updated_at)
         VALUES ('f','c','m','Q','A',1,1);
         INSERT INTO tutor_session(id,title,scope_type,created_at,updated_at) VALUES ('s','legacy','material','1','1');
         INSERT INTO tutor_message(id,session_id,role,content,created_at) VALUES ('msg','s','assistant','message','1');"
    ).unwrap();
    let copy = root.join("knowstar.db");
    snapshot::backup_sqlite_to_file(&original, &copy).unwrap();
    let migrated = open_db(&copy).unwrap();
    assert_eq!(
        original
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        17
    );
    assert_eq!(
        migrated
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
            .unwrap(),
        LATEST_SCHEMA_VERSION
    );
    let preserved: bool = migrated.query_row(
        "SELECT EXISTS(SELECT 1 FROM research_project p, flashcard f, tutor_message t
         WHERE p.title='legacy' AND f.material_id='m' AND t.content='message' AND t.target_page IS NULL
         AND t.finish_reason IS NULL AND (SELECT COUNT(*) FROM material_annotation WHERE material_id='m')=2)",
        [],
        |r| r.get(0),
    ).unwrap();
    assert!(preserved);
    let errors: i64 = migrated
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(errors, 0);
    assert!(
        repo::list(&migrated, Default::default())
            .unwrap()
            .is_empty()
    );
}

pub(crate) struct BackupNote {
    id: String,
    attachment: String,
    body: String,
}

impl BackupNote {
    pub(crate) fn seed(state: &AppState) -> Self {
        let attachment = uid();
        let body = format!("备份 ![图](ks-note-ref:{attachment})");
        let mut db = state.db_write().unwrap();
        seed(&db, &state.data_dir);
        let note = repo::save(
            &mut db,
            &state.data_dir,
            input(0, &body, json!([image_ref(&attachment)])),
        )
        .unwrap();
        Self {
            id: note.meta.id,
            attachment,
            body,
        }
    }

    pub(crate) fn assert_restored(&self, state: &AppState) {
        let db = state.db_read().unwrap();
        let restored = repo::get(&db, "m").unwrap().unwrap();
        assert_eq!(restored.body_markdown, self.body);
        assert_eq!(restored.meta.id, self.id);
        assert_eq!(
            restored.refs[0].attachment_id.as_deref(),
            Some(self.attachment.as_str())
        );
        assert_eq!(
            assets::read(&db, &state.data_dir, &restored.meta.id, &self.attachment).unwrap(),
            png()
        );
    }
}

#[test]
fn encrypted_v1_and_v2_snapshots_restore_notes_and_png_into_empty_workspaces() {
    let dir = tempdir().unwrap();
    let root = dir.path().join("source");
    let state = make_file_backed_state(&root);
    let note = BackupNote::seed(&state);
    let password = "testing-quick-notes";
    let v2 = dir.path().join("local.ksbackup");
    let manifest = backup::export_snapshot_blocking(&state, &v2, password, false)
        .unwrap()
        .manifest;
    assert!(
        manifest
            .files
            .iter()
            .any(|f| f.rel_path == format!("materials/quick-notes/{}.png", note.attachment))
    );
    let v1 = dir.path().join("remote-format.ksbackup");
    let (zip, _) =
        snapshot::build_workspace_snapshot_zip(&state.db_write().unwrap(), &root, "0.8.1", false)
            .unwrap();
    fs::write(&v1, crypto::encrypt_bytes(&zip, password).unwrap()).unwrap();
    drop(state);
    for (path, version) in [(v1, 1), (v2, 2)] {
        assert_eq!(
            &fs::read(&path).unwrap()[..6],
            &[b'K', b'S', b'B', b'K', 0, version]
        );
        let dest = dir.path().join(format!("dest-{version}"));
        let target = make_file_backed_state(&dest);
        backup::restore_snapshot_blocking(&target, &path, password).unwrap();
        note.assert_restored(&target);
    }
}
