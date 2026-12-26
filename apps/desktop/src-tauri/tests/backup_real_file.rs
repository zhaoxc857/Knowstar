//! Run with `cargo test --locked -p knowstar --test backup_real_file -- --ignored --nocapture`.
//! The bundled embedding model (or KNOWSTAR_BACKUP_FIXTURE) is read only.
//! This integration test links the application library without cfg(test), so
//! the archive must use production key derivation and the normal restore path.

use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use knowstar_lib::backup::{
    crypto, export_snapshot_blocking, inspect_snapshot_blocking, restore_snapshot_blocking,
    snapshot,
};
use knowstar_lib::db::{LATEST_SCHEMA_VERSION, open_db};
use knowstar_lib::llm::gateway::LlmGateway;
use knowstar_lib::secrets::MemoryStore;
use knowstar_lib::sidecar::SidecarManager;
use knowstar_lib::state::AppState;
use rusqlite::{Connection, OpenFlags, params};
use sha2::{Digest, Sha256};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn file_digest(path: &Path) -> io::Result<String> {
    let mut digest = Sha256::new();
    io::copy(&mut File::open(path)?, &mut digest)?;
    Ok(format!("{:x}", digest.finalize()))
}

fn workspace(root: &Path) -> Result<AppState> {
    let db = root.join("knowstar.db");
    let http = knowstar_lib::http_client();
    let state = AppState {
        db: Mutex::new(open_db(&db)?),
        secrets: Arc::new(MemoryStore::new()),
        llm: Arc::new(LlmGateway::new(http.clone())),
        http,
        streams: Default::default(),
        tasks: Default::default(),
        import_locks: Default::default(),
        sidecar: Arc::new(SidecarManager::new(None)),
        data_dir: root.to_owned(),
        resource_dir: None,
        app_version: env!("CARGO_PKG_VERSION").into(),
    };
    state.init_read_pool(&db)?;
    Ok(state)
}

fn check_material(db: &Connection, title: &str, path: &Path, digest: &str) -> Result<()> {
    let actual = db.query_row(
        "SELECT c.title, m.file_path, m.sha256 FROM material m
         JOIN course c ON m.course_id = c.id WHERE m.id = 'large-file'",
        [],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        },
    )?;
    assert_eq!(actual.0, title);
    assert_eq!(Path::new(&actual.1), path);
    assert_eq!(actual.2, digest);
    Ok(())
}

#[test]
#[ignore = "requires a real local model and temporary space for the archive and restored workspace"]
fn production_backup_round_trip() -> Result<()> {
    const PASSWORD: &str = "isolated archive verification";
    const MATERIAL: &str = "materials/fixture.bin";
    let start = Instant::now();
    let source = std::env::var_os("KNOWSTAR_BACKUP_FIXTURE")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../sidecar/models/bge-m3/model_int8.onnx")
        });
    let source_bytes = source.metadata()?.len();
    assert!((64 * 1024 * 1024..snapshot::MAX_TOTAL_UNCOMPRESSED_BYTES).contains(&source_bytes));
    let sandbox = tempfile::tempdir()?;
    let root = sandbox.path().join("workspace");
    let material = root.join(MATERIAL);
    let archive = sandbox.path().join("workspace.ksbackup");
    fs::create_dir_all(root.join("materials"))?;
    // Stream a copy instead of linking the fixture. Even the subsequent
    // destructive edits affect only the disposable workspace.
    assert_eq!(
        io::copy(&mut File::open(&source)?, &mut File::create(&material)?)?,
        source_bytes
    );
    let sha = file_digest(&source)?;
    let state = workspace(&root)?;
    {
        let db = state.db_write()?;
        db.execute_batch(
            "INSERT INTO course (id, title, created_at, updated_at) VALUES ('test', 'original', 1, 1);",
        )?;
        db.execute(
            "INSERT INTO material (id, course_id, kind, title, file_path, sha256,
             parse_status, created_at, updated_at)
             VALUES ('large-file', 'test', 'file', 'fixture', ?1, ?2, 'done', 1, 1)",
            params![material.to_string_lossy(), &sha],
        )?;
    }
    println!(
        "version={} source_bytes={source_bytes} sha256={sha}",
        state.app_version
    );
    let phase = Instant::now();
    let exported = export_snapshot_blocking(&state, &archive, PASSWORD, false)?;
    let export_time = phase.elapsed();
    let mut prefix = [0u8; crypto::MIN_ENCRYPTED_LEN];
    File::open(&archive)?.read_exact(&mut prefix)?;
    let header = crypto::parse_header(&prefix)?;
    assert_eq!(header.version, 2);
    assert_eq!(header.iterations, 600_000);
    assert_eq!(archive.metadata()?.len(), exported.bytes_written);
    println!(
        "export={export_time:?} container=v{} iterations={} archive_bytes={} workspace_bytes={}",
        header.version, header.iterations, exported.bytes_written, exported.manifest.total_bytes
    );

    let phase = Instant::now();
    let inspected = inspect_snapshot_blocking(&archive, PASSWORD)?;
    let inspect_time = phase.elapsed();
    assert_eq!(inspected, exported.manifest);
    assert_eq!(inspected.app_version, state.app_version);
    assert_eq!(inspected.schema_version, LATEST_SCHEMA_VERSION);
    assert_eq!(inspected.files.len(), 2);
    let asset = inspected
        .files
        .iter()
        .find(|e| e.rel_path == MATERIAL)
        .unwrap();
    assert_eq!(asset.bytes, source_bytes);
    assert_eq!(asset.sha256, sha);
    println!(
        "inspect={inspect_time:?} schema={}",
        inspected.schema_version
    );

    fs::write(&material, b"mutated")?;
    let edited_sha = file_digest(&material)?;
    fs::write(root.join("materials/added.bin"), b"added after export")?;
    {
        let db = state.db_write()?;
        db.execute("UPDATE course SET title='edited' WHERE id='test'", [])?;
        db.execute(
            "UPDATE material SET sha256=?1 WHERE id='large-file'",
            [&edited_sha],
        )?;
        let reader = state.db_read()?;
        assert!(reader.is_pooled());
        check_material(&reader, "edited", &material, &edited_sha)?;
    }
    let phase = Instant::now();
    let restored = restore_snapshot_blocking(&state, &archive, PASSWORD)?;
    let restore_time = phase.elapsed();
    assert_eq!(restored.manifest, inspected);
    assert_eq!(restored.restored_files, 2);
    assert_eq!(material.metadata()?.len(), source_bytes);
    assert_eq!(file_digest(&material)?, sha);
    assert!(!root.join("materials/added.bin").try_exists()?);
    {
        let reader = state.db_read()?;
        assert!(reader.is_pooled());
        check_material(&reader, "original", &material, &sha)?;
        let check: String = reader.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
        assert_eq!(check, "ok");
        assert!(!reader.prepare("PRAGMA foreign_key_check")?.exists([])?);
    }
    check_material(&*state.db_write()?, "original", &material, &sha)?;
    let safety = Path::new(&restored.safety_backup_path);
    assert!(safety.starts_with(root.join(".restore-safety")));
    assert_eq!(fs::read(safety.join(MATERIAL))?, b"mutated");
    assert_eq!(
        fs::read(safety.join("materials/added.bin"))?,
        b"added after export"
    );
    let safety_db =
        Connection::open_with_flags(safety.join("knowstar.db"), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    check_material(&safety_db, "edited", &material, &edited_sha)?;
    drop(safety_db);
    drop(state);
    let reopened = open_db(&root.join("knowstar.db"))?;
    check_material(&reopened, "original", &material, &sha)?;
    drop(reopened);
    sandbox.close()?;
    println!(
        "restore={restore_time:?} total={:?} safety=ok reopened=ok",
        start.elapsed()
    );
    Ok(())
}
