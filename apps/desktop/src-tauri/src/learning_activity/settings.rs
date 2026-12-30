use super::types::StudySettings;
use crate::error::{AppError, AppResult};
use chrono_tz::Tz;
use rusqlite::{Connection, params};

pub fn timezone(conn: &Connection) -> AppResult<Tz> {
    let zone: String =
        conn.query_row("SELECT timezone FROM study_settings WHERE id=1", [], |r| {
            r.get(0)
        })?;
    zone.parse()
        .map_err(|_| AppError::new("study_invalid", "Unknown study time zone"))
}

pub fn get(conn: &Connection, generation: u64) -> AppResult<StudySettings> {
    Ok(conn.query_row(
        "SELECT enabled,timezone,started_at,idle_seconds FROM study_settings WHERE id=1",
        [],
        |row| {
            Ok(StudySettings {
                enabled: row.get(0)?,
                timezone: row.get(1)?,
                started_at: row.get(2)?,
                idle_seconds: row.get(3)?,
                generation,
            })
        },
    )?)
}

pub fn update(c: &Connection, p: &StudySettings, now: i64) -> AppResult<StudySettings> {
    let before = get(c, p.generation)?;
    if !(60..=900).contains(&p.idle_seconds) || p.timezone.parse::<Tz>().is_err() {
        return Err(AppError::new(
            "study_invalid",
            "Invalid study capture preferences",
        ));
    }
    if before.enabled != p.enabled {
        if p.enabled {
            c.execute(
                "INSERT INTO study_coverage(start_ms) VALUES(?1)
                ON CONFLICT(start_ms) DO UPDATE SET end_ms=NULL",
                [now],
            )?;
        } else {
            c.execute(
                "UPDATE study_coverage SET end_ms=MAX(start_ms,?1) WHERE end_ms IS NULL",
                [now],
            )?;
            super::sessions::interrupt(c)?;
        }
    }
    c.execute(
        "UPDATE study_settings SET enabled=?1,timezone=?2,idle_seconds=?3 WHERE id=1",
        params![p.enabled, p.timezone, p.idle_seconds],
    )?;
    get(c, p.generation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disable_records_gap_and_rejects_invalid_zones_and_caps() {
        let db = crate::db::open_memory().unwrap();
        let mut settings = get(&db, 3).unwrap();
        let start = settings.started_at;
        settings.enabled = false;
        update(&db, &settings, start + 1000).unwrap();
        assert!(!get(&db, 3).unwrap().enabled);
        settings.enabled = true;
        settings.timezone = "America/New_York".into();
        update(&db, &settings, start + 5000).unwrap();
        update(&db, &settings, start + 7000).unwrap();
        let coverage = db
            .prepare("SELECT start_ms,end_ms FROM study_coverage ORDER BY 1")
            .unwrap()
            .query_map([], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))
            })
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            coverage,
            vec![(start, Some(start + 1000)), (start + 5000, None)]
        );
        settings.timezone = "bad".into();
        assert!(update(&db, &settings, start + 8000).is_err());
        settings.timezone = "UTC".into();
        settings.idle_seconds = 901;
        assert!(update(&db, &settings, start + 9000).is_err());
        assert_eq!(timezone(&db).unwrap(), chrono_tz::America::New_York);
    }
}
