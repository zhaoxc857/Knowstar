use super::{events, exports, goals, growth, profile, report, sessions, settings, stats, types::*};
use crate::{
    db::now_millis,
    error::{AppError, AppResult},
    state::AppState,
};
use rusqlite::Connection;
use std::sync::Arc;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, FilePath};

async fn worker<T: Send + 'static>(
    f: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| AppError::new("study_failed", "Study operation interrupted"))?
}

async fn query<T: Send + 'static>(
    state: State<'_, Arc<AppState>>,
    read: impl FnOnce(&Connection, u64) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let state = Arc::clone(state.inner());
    let lease = state.begin_workspace_lease()?;
    worker(move || {
        let conn = state.db_read()?;
        let tx = conn.unchecked_transaction()?;
        let result = read(&tx, lease.generation())?;
        tx.commit()?;
        Ok(result)
    })
    .await
}

async fn modify<T: Send + 'static>(
    state: State<'_, Arc<AppState>>,
    generation: u64,
    write: impl FnOnce(&Connection) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let state = Arc::clone(state.inner());
    let lease = state.begin_workspace_lease()?;
    if lease.generation() != generation {
        return Err(AppError::new("study_stale", "Workspace changed"));
    }
    worker(move || {
        let mut conn = state.db_write_in_generation(lease.generation())?;
        let tx = conn.transaction()?;
        let value = write(&tx)?;
        tx.commit()?;
        Ok(value)
    })
    .await
}

#[tauri::command]
pub async fn profile_get(state: State<'_, Arc<AppState>>) -> AppResult<LocalProfile> {
    query(state, |c, _| profile::get(c)).await
}

#[tauri::command]
pub async fn profile_update(
    state: State<'_, Arc<AppState>>,
    input: ProfileInput,
) -> AppResult<LocalProfile> {
    modify(state, input.generation, move |c| {
        profile::save(c, &input, now_millis())
    })
    .await
}

#[tauri::command]
pub async fn profile_avatar_prepare(avatar: String) -> AppResult<String> {
    worker(move || profile::prepare(&avatar)).await
}

#[tauri::command]
pub async fn study_capture_settings_get(
    state: State<'_, Arc<AppState>>,
) -> AppResult<StudySettings> {
    query(state, settings::get).await
}

#[tauri::command]
pub async fn study_capture_settings_update(
    state: State<'_, Arc<AppState>>,
    input: StudySettings,
) -> AppResult<StudySettings> {
    modify(state, input.generation, move |c| {
        settings::update(c, &input, now_millis())
    })
    .await
}

#[tauri::command]
pub async fn study_session_pulse(
    window: WebviewWindow,
    state: State<'_, Arc<AppState>>,
    mut input: StudyPulse,
) -> AppResult<bool> {
    let owner = window.label().to_owned();
    #[cfg(windows)]
    if desktop_locked() {
        return modify(state, input.generation, |c| {
            sessions::interrupt(c)?;
            Ok(false)
        })
        .await;
    }
    if matches!(input.action.as_str(), "start" | "beat" | "complete")
        && (!window.is_focused().unwrap_or(false)
            || !window.is_visible().unwrap_or(false)
            || window.is_minimized().unwrap_or(true))
    {
        if input.action == "start" {
            return Ok(false);
        }
        input.action = "pause".into();
        input.active = false;
    }
    let now = now_millis();
    let ticks = sessions::ticks();
    modify(state, input.generation, move |c| {
        sessions::pulse(c, &input, &owner, now, ticks)
    })
    .await
}

#[tauri::command]
pub async fn study_activity_summary(
    state: State<'_, Arc<AppState>>,
    filter: StudyFilter,
) -> AppResult<StudySummary> {
    query(state, move |c, _| stats::summary(c, &filter, now_millis())).await
}

#[tauri::command]
pub async fn study_activity_records(
    state: State<'_, Arc<AppState>>,
    filter: StudyFilter,
    offset: i64,
    limit: i64,
) -> AppResult<Vec<StudyRecord>> {
    if !(1..=100).contains(&limit) {
        return Err(AppError::invalid_input("Invalid page size"));
    }
    query(state, move |c, _| {
        stats::records(c, &filter, offset, limit, now_millis())
    })
    .await
}

#[tauri::command]
pub async fn study_manual_preview(
    state: State<'_, Arc<AppState>>,
    input: ManualInput,
) -> AppResult<ManualPreview> {
    query(state, move |c, _| stats::preview(c, &input, now_millis())).await
}

#[tauri::command]
pub async fn study_manual_save(
    state: State<'_, Arc<AppState>>,
    input: ManualInput,
    generation: u64,
) -> AppResult<String> {
    modify(state, generation, move |c| {
        stats::save(c, &input, now_millis())
    })
    .await
}

#[tauri::command]
pub async fn study_record_delete(
    state: State<'_, Arc<AppState>>,
    input: DeleteInput,
    generation: u64,
) -> AppResult<()> {
    modify(state, generation, move |c| {
        stats::delete(c, &input, now_millis())
    })
    .await
}

#[tauri::command]
pub async fn study_records_clear(
    state: State<'_, Arc<AppState>>,
    filter: StudyFilter,
    generation: u64,
) -> AppResult<i64> {
    modify(state, generation, move |c| {
        sessions::interrupt(c)?;
        stats::clear(c, &filter, now_millis())
    })
    .await
}

#[tauri::command]
pub async fn study_history_import(
    state: State<'_, Arc<AppState>>,
    generation: u64,
) -> AppResult<i64> {
    modify(state, generation, events::import_history).await
}

#[tauri::command]
pub async fn study_activity_export(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    filter: StudyFilter,
    format: String,
    include_notes: bool,
    generation: u64,
) -> AppResult<bool> {
    if !matches!(format.as_str(), "csv" | "json") {
        return Err(AppError::invalid_input("Unknown study export format"));
    }
    export_to_file(app, state, generation, format, move |c, root, path, ext| {
        exports::write(c, root, path, &filter, ext, include_notes, now_millis())
    })
    .await
}

async fn export_to_file(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    generation: u64,
    format: String,
    write: impl FnOnce(&Connection, &std::path::Path, &std::path::Path, &str) -> AppResult<()>
    + Send
    + 'static,
) -> AppResult<bool> {
    let state = Arc::clone(state.inner());
    worker(move || {
        let selected = app
            .dialog()
            .file()
            .add_filter("KnowStar", &[&format])
            .set_file_name(format!("study.{format}"))
            .blocking_save_file();
        let mut path = match selected {
            None => return Ok(false),
            Some(FilePath::Path(path)) => path,
            _ => return Err(AppError::invalid_input("Choose a local file")),
        };
        if path.extension().is_none() {
            path.set_extension(&format);
            if path.try_exists()? {
                return Err(AppError::invalid_input(
                    "Select the existing file to confirm replacement",
                ));
            }
        }
        let lease = state.begin_workspace_lease()?;
        if generation != lease.generation() {
            return Err(AppError::new("study_stale", "Workspace changed"));
        }
        let c = state.db_read()?;
        let tx = c.unchecked_transaction()?;
        write(&tx, &state.data_dir, &path, &format)?;
        tx.commit()?;
        Ok(true)
    })
    .await
}

// WebView focus alone can remain true behind the Windows lock screen. Only
// inspect the current connection state. No desktop or input data is recorded.
#[cfg(windows)]
fn desktop_locked() -> bool {
    use windows_sys::Win32::System::RemoteDesktop::*;
    let mut buffer = std::ptr::null_mut();
    let mut bytes = 0;
    // SAFETY: WTS allocates a WTSINFOEXW for WTSSessionInfoEx. Check the
    // returned size and level, then release the allocation exactly once.
    unsafe {
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buffer,
            &mut bytes,
        ) == 0
            || buffer.is_null()
        {
            return false;
        }
        let locked = if bytes as usize >= std::mem::size_of::<WTSINFOEXW>() {
            let info = &*buffer.cast::<WTSINFOEXW>();
            info.Level == 1
                && (info.Data.WTSInfoExLevel1.SessionState != WTSActive
                    || info.Data.WTSInfoExLevel1.SessionFlags == WTS_SESSIONSTATE_LOCK as i32)
        } else {
            false
        };
        WTSFreeMemory(buffer.cast());
        locked
    }
}

#[tauri::command]
pub async fn study_growth(
    state: State<'_, Arc<AppState>>,
    filter: StudyFilter,
) -> AppResult<Vec<GrowthRow>> {
    query(state, move |c, _| growth::growth(c, &filter, now_millis())).await
}

#[tauri::command]
pub async fn study_goals_get(state: State<'_, Arc<AppState>>) -> AppResult<GoalSettings> {
    query(state, |c, _| goals::get(c)).await
}

#[tauri::command]
pub async fn study_goals_save(
    state: State<'_, Arc<AppState>>,
    input: GoalSettings,
    generation: u64,
) -> AppResult<GoalSettings> {
    modify(state, generation, move |c| {
        goals::save(c, &input, now_millis())
    })
    .await
}

#[tauri::command]
pub async fn study_goal_progress(
    state: State<'_, Arc<AppState>>,
    filter: StudyFilter,
) -> AppResult<GoalProgress> {
    query(state, move |c, _| goals::progress(c, &filter, now_millis())).await
}

#[tauri::command]
pub async fn study_report_export(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    filter: StudyFilter,
    format: String,
    language: String,
    generation: u64,
    png: Option<String>,
) -> AppResult<bool> {
    if !matches!(format.as_str(), "png" | "html") || (format == "png") != png.is_some() {
        return Err(AppError::invalid_input("Invalid report format"));
    }
    export_to_file(app, state, generation, format, move |c, root, path, ext| {
        report::write(
            c,
            root,
            path,
            &filter,
            ext,
            &language,
            png.as_deref(),
            now_millis(),
        )
    })
    .await
}
