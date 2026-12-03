//! The transcripts database: one SQLite file per account (docs/designs/speech-to-text.md,
//! section 8). The key is the AMS object id. Only finished transcripts (`Done`, `NoSpeech`) are
//! stored; a failed job lives in memory. Teams' own text is not stored here.
//!
//! The app opens the file read-write ([`TranscriptDb::open_rw`], which creates it); the MCP
//! server opens it read-only ([`TranscriptDb::open_ro`]), where a missing file means "no
//! transcripts".

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

/// The schema this build writes. A file with a larger `user_version` is left alone; a version 1
/// file (no `engine` column) is upgraded in place by [`TranscriptDb::open_rw`] and read as it is
/// by [`TranscriptDb::open_ro`].
pub const SCHEMA_VERSION: u32 = 2;

/// The engine of a transcript made by the local Whisper helper.
pub const ENGINE_WHISPER: &str = "whisper";
/// The engine of a transcript made by ElevenLabs (cloud).
pub const ENGINE_ELEVENLABS: &str = "elevenlabs";

/// Whether the Whisper confidence rules (`warn`, `rules::low`, the hallucination and speed
/// filters) apply to a transcript of this engine. Only Whisper has confidences; any other engine
/// stores neutral numbers (`mean_p` 1, every `p` 1), so those rules must not run on it. Every
/// reader (the app, the MCP server) asks here instead of comparing the string itself.
pub fn whisper_rules(engine: &str) -> bool {
    engine == ENGINE_WHISPER
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS transcript(
    object_id TEXT PRIMARY KEY,
    status TEXT NOT NULL CHECK(status IN ('done','no_speech')),
    model TEXT NOT NULL,
    helper_version TEXT NOT NULL,
    created_ms INTEGER NOT NULL,
    audio_ms INTEGER NOT NULL,
    speech_ms INTEGER NOT NULL,
    mean_p REAL NOT NULL,
    wall_ms INTEGER NOT NULL,
    engine TEXT NOT NULL DEFAULT 'whisper'
);
CREATE TABLE IF NOT EXISTS segment(
    object_id TEXT NOT NULL REFERENCES transcript(object_id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    t0_ms INTEGER NOT NULL,
    t1_ms INTEGER NOT NULL,
    text TEXT NOT NULL,
    p REAL NOT NULL,
    no_speech REAL NOT NULL,
    low INTEGER NOT NULL,
    PRIMARY KEY(object_id, idx)
);
";

/// How a stored transcript ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Done,
    NoSpeech,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Status::Done => "done",
            Status::NoSpeech => "no_speech",
        }
    }
}

/// One stored segment. `low` is the mark of `rules::low`, kept so a reader needs no rules.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredSegment {
    pub idx: u32,
    pub t0_ms: i64,
    pub t1_ms: i64,
    pub text: String,
    pub p: f32,
    pub no_speech: f32,
    pub low: bool,
}

/// A whole transcript: the job's facts and its segments in order. `engine` is [`ENGINE_WHISPER`],
/// [`ENGINE_ELEVENLABS`] or another free-text name; see [`whisper_rules`].
#[derive(Debug, Clone, PartialEq)]
pub struct Stored {
    pub object_id: String,
    pub status: Status,
    pub model: String,
    pub helper_version: String,
    pub created_ms: i64,
    pub audio_ms: i64,
    pub speech_ms: i64,
    pub mean_p: f32,
    pub wall_ms: i64,
    pub engine: String,
    pub segments: Vec<StoredSegment>,
}

#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("transcripts database: {0}")]
    Sqlite(#[from] rusqlite::Error),
    /// The file's `user_version` is newer than [`SCHEMA_VERSION`]: another, newer IronTeams wrote
    /// it. This build must not write to it.
    #[error("transcripts file has schema version {0}, newer than this build knows")]
    Newer(u32),
}

#[derive(Debug)]
pub struct TranscriptDb {
    conn: Connection,
    /// The file's `user_version` when opened (1 has no `engine` column).
    version: u32,
}

fn user_version(conn: &Connection) -> rusqlite::Result<u32> {
    conn.query_row("PRAGMA user_version", [], |r| r.get(0))
}

impl TranscriptDb {
    /// Opens the file for reading and writing, creating it and its schema when it does not
    /// exist. WAL mode, foreign keys on. A version 1 file gets its `engine` column (every old row
    /// is `whisper`) and version 2 in one transaction; if that fails the file stays at version 1.
    /// `Err(Newer)` for a file written by a newer schema.
    pub fn open_rw(path: &Path) -> Result<TranscriptDb, DbError> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let version = user_version(&conn)?;
        if version > SCHEMA_VERSION {
            tracing::warn!(
                version,
                "stt: the transcripts file is from a newer IronTeams, not writing it"
            );
            return Err(DbError::Newer(version));
        }
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        conn.pragma_update(None, "foreign_keys", true)?;
        if version < SCHEMA_VERSION {
            let tx = conn.unchecked_transaction()?;
            if version == 0 {
                tx.execute_batch(SCHEMA)?;
            } else {
                tx.execute_batch(
                    "ALTER TABLE transcript ADD COLUMN engine TEXT NOT NULL DEFAULT 'whisper'",
                )?;
            }
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.commit()?;
            tracing::info!(
                from = version,
                to = SCHEMA_VERSION,
                "stt: transcripts file schema updated"
            );
        }
        Ok(TranscriptDb {
            conn,
            version: SCHEMA_VERSION,
        })
    }

    /// Opens the file read-only and never creates it. Versions 1 and 2 are read (a version 1 row
    /// is engine `whisper`). `Ok(None)` when the file is missing, is from a newer schema, or has no schema yet (a writer is between creating the file and
    /// writing the tables): all three mean "no transcripts here". A reader of a WAL file needs
    /// the `-shm` file; it runs as the same user, who can create it.
    pub fn open_ro(path: &Path) -> Result<Option<TranscriptDb>, DbError> {
        if !path.exists() {
            return Ok(None);
        }
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        conn.busy_timeout(Duration::from_secs(5))?;
        let version = user_version(&conn)?;
        if version == 0 || version > SCHEMA_VERSION {
            tracing::debug!(
                version,
                "stt: transcripts file has no usable schema for reading"
            );
            return Ok(None);
        }
        Ok(Some(TranscriptDb { conn, version }))
    }

    /// The transcript stored under `object_id`, with its segments in order.
    pub fn get(&self, object_id: &str) -> Result<Option<Stored>, DbError> {
        // A version 1 file has no engine column; its rows are all Whisper's.
        let engine = if self.version >= 2 {
            "engine"
        } else {
            "'whisper'"
        };
        let head = self
            .conn
            .query_row(
                &format!(
                    "SELECT status, model, helper_version, created_ms, audio_ms, speech_ms,
                            mean_p, wall_ms, {engine}
                     FROM transcript WHERE object_id = ?1"
                ),
                [object_id],
                |r| {
                    let status: String = r.get(0)?;
                    let status = match status.as_str() {
                        "done" => Status::Done,
                        "no_speech" => Status::NoSpeech,
                        other => {
                            return Err(rusqlite::Error::FromSqlConversionFailure(
                                0,
                                rusqlite::types::Type::Text,
                                format!("unknown transcript status {other:?}").into(),
                            ));
                        }
                    };
                    Ok(Stored {
                        object_id: object_id.to_string(),
                        status,
                        model: r.get(1)?,
                        helper_version: r.get(2)?,
                        created_ms: r.get(3)?,
                        audio_ms: r.get(4)?,
                        speech_ms: r.get(5)?,
                        mean_p: r.get::<_, f64>(6)? as f32,
                        wall_ms: r.get(7)?,
                        engine: r.get(8)?,
                        segments: Vec::new(),
                    })
                },
            )
            .optional()?;
        let Some(mut t) = head else {
            return Ok(None);
        };
        let mut stmt = self.conn.prepare(
            "SELECT idx, t0_ms, t1_ms, text, p, no_speech, low
             FROM segment WHERE object_id = ?1 ORDER BY idx",
        )?;
        t.segments = stmt
            .query_map([object_id], |r| {
                Ok(StoredSegment {
                    idx: r.get(0)?,
                    t0_ms: r.get(1)?,
                    t1_ms: r.get(2)?,
                    text: r.get(3)?,
                    p: r.get::<_, f64>(4)? as f32,
                    no_speech: r.get::<_, f64>(5)? as f32,
                    low: r.get::<_, i64>(6)? != 0,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(Some(t))
    }

    /// Stores `t`, replacing any transcript under the same object id and its segments, in one
    /// transaction.
    pub fn put(&self, t: &Stored) -> Result<(), DbError> {
        let tx = self.conn.unchecked_transaction()?;
        tx.execute("DELETE FROM segment WHERE object_id = ?1", [&t.object_id])?;
        tx.execute(
            "DELETE FROM transcript WHERE object_id = ?1",
            [&t.object_id],
        )?;
        tx.execute(
            "INSERT INTO transcript(object_id, status, model, helper_version, created_ms,
                                    audio_ms, speech_ms, mean_p, wall_ms, engine)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                t.object_id,
                t.status.as_str(),
                t.model,
                t.helper_version,
                t.created_ms,
                t.audio_ms,
                t.speech_ms,
                f64::from(t.mean_p),
                t.wall_ms,
                t.engine,
            ],
        )?;
        let mut insert = tx.prepare(
            "INSERT INTO segment(object_id, idx, t0_ms, t1_ms, text, p, no_speech, low)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?;
        for s in &t.segments {
            insert.execute(params![
                t.object_id,
                i64::from(s.idx),
                s.t0_ms,
                s.t1_ms,
                s.text,
                f64::from(s.p),
                f64::from(s.no_speech),
                i64::from(s.low),
            ])?;
        }
        drop(insert);
        tx.commit()?;
        tracing::info!(
            engine = %t.engine,
            status = t.status.as_str(),
            audio_ms = t.audio_ms,
            wall_ms = t.wall_ms,
            segments = t.segments.len(),
            "stt: transcript stored"
        );
        Ok(())
    }

    /// How many transcripts are stored as (done, no speech).
    pub fn count_by_status(&self) -> Result<(u64, u64), DbError> {
        let mut stmt = self
            .conn
            .prepare("SELECT status, COUNT(*) FROM transcript GROUP BY status")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let (mut done, mut none) = (0, 0);
        for row in rows {
            let (status, n) = row?;
            match status.as_str() {
                "done" => done = n.max(0) as u64,
                "no_speech" => none = n.max(0) as u64,
                _ => {}
            }
        }
        Ok((done, none))
    }

    /// How many transcripts each engine made, as (engine, count) in engine order. A version 1
    /// file counts everything as `whisper`.
    pub fn count_by_engine(&self) -> Result<Vec<(String, u64)>, DbError> {
        let sql = if self.version >= 2 {
            "SELECT engine, COUNT(*) FROM transcript GROUP BY engine ORDER BY engine"
        } else {
            "SELECT 'whisper', COUNT(*) FROM transcript HAVING COUNT(*) > 0"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            let (engine, n) = row?;
            out.push((engine, n.max(0) as u64));
        }
        Ok(out)
    }

    /// The median wall-clock time of a job, in milliseconds per 30 s of audio. A transcript with
    /// no audio length is left out; `None` when none is left. An even count gives the mean of
    /// the two middle values.
    pub fn median_wall_per_30s(&self) -> Result<Option<f32>, DbError> {
        let mut stmt = self.conn.prepare(
            "SELECT wall_ms * 30000.0 / audio_ms FROM transcript
             WHERE audio_ms > 0 ORDER BY 1",
        )?;
        let v: Vec<f64> = stmt
            .query_map([], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        let n = v.len();
        Ok(match n {
            0 => None,
            _ if n % 2 == 1 => Some(v[n / 2] as f32),
            _ => Some(((v[n / 2 - 1] + v[n / 2]) / 2.0) as f32),
        })
    }
}

#[cfg(test)]
mod tests;
