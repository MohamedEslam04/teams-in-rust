//! The transcripts database against real SQLite files in a temporary directory.

use super::*;

fn seg(idx: u32, text: &str, low: bool) -> StoredSegment {
    StoredSegment {
        idx,
        t0_ms: i64::from(idx) * 3000,
        t1_ms: i64::from(idx) * 3000 + 2500,
        text: text.into(),
        p: 0.875,
        no_speech: 0.0625,
        low,
    }
}

fn transcript(id: &str, status: Status, audio_ms: i64, wall_ms: i64) -> Stored {
    Stored {
        object_id: id.into(),
        status,
        model: "ggml-small-q8_0".into(),
        helper_version: "1.9.6-1".into(),
        created_ms: 1_700_000_000_000,
        audio_ms,
        speech_ms: audio_ms / 2,
        mean_p: 0.75,
        wall_ms,
        engine: ENGINE_WHISPER.into(),
        segments: vec![
            seg(0, "مرحبا بكم", false),
            seg(1, "ال deploy تأخر", true),
            seg(2, "ok", false),
        ],
    }
}

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

#[test]
fn a_stored_transcript_reads_back_unchanged() {
    let d = dir();
    let db = TranscriptDb::open_rw(&d.path().join("t.sqlite")).unwrap();
    let t = transcript("0-wus-d1-abc", Status::Done, 30_000, 12_000);
    db.put(&t).unwrap();
    assert_eq!(db.get("0-wus-d1-abc").unwrap(), Some(t));
    assert_eq!(db.get("other").unwrap(), None);
}

#[test]
fn a_no_speech_transcript_has_no_segments() {
    let d = dir();
    let db = TranscriptDb::open_rw(&d.path().join("t.sqlite")).unwrap();
    let mut t = transcript("quiet", Status::NoSpeech, 4000, 900);
    t.segments.clear();
    db.put(&t).unwrap();
    assert_eq!(db.get("quiet").unwrap(), Some(t));
}

#[test]
fn put_replaces_the_transcript_and_all_its_segments() {
    let d = dir();
    let db = TranscriptDb::open_rw(&d.path().join("t.sqlite")).unwrap();
    db.put(&transcript("a", Status::Done, 30_000, 12_000))
        .unwrap();
    db.put(&transcript("b", Status::Done, 10_000, 4000))
        .unwrap();

    let mut second = transcript("a", Status::NoSpeech, 30_000, 8000);
    second.model = "other-model".into();
    second.segments = vec![seg(0, "only one", false)];
    db.put(&second).unwrap();

    assert_eq!(db.get("a").unwrap(), Some(second));
    let segments: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM segment WHERE object_id = 'a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(segments, 1, "the old segments are gone");
    assert_eq!(
        db.get("b").unwrap().unwrap().segments.len(),
        3,
        "another transcript is untouched"
    );
}

#[test]
fn a_failed_put_keeps_the_old_transcript() {
    let d = dir();
    let db = TranscriptDb::open_rw(&d.path().join("t.sqlite")).unwrap();
    let old = transcript("a", Status::Done, 30_000, 12_000);
    db.put(&old).unwrap();

    // Two segments with one idx break the primary key half way through the insert.
    let mut bad = transcript("a", Status::Done, 30_000, 1);
    bad.segments = vec![seg(0, "x", false), seg(0, "y", false)];
    assert!(db.put(&bad).is_err());

    assert_eq!(
        db.get("a").unwrap(),
        Some(old),
        "the transaction rolled back"
    );
}

#[test]
fn a_new_file_is_wal_with_foreign_keys_and_version_2() {
    let d = dir();
    let db = TranscriptDb::open_rw(&d.path().join("t.sqlite")).unwrap();
    let mode: String = db
        .conn
        .query_row("PRAGMA journal_mode", [], |r| r.get(0))
        .unwrap();
    let fk: i64 = db
        .conn
        .query_row("PRAGMA foreign_keys", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    assert_eq!(fk, 1);
    assert_eq!(user_version(&db.conn).unwrap(), 2);
}

#[test]
fn deleting_a_transcript_cascades_to_its_segments() {
    let d = dir();
    let db = TranscriptDb::open_rw(&d.path().join("t.sqlite")).unwrap();
    db.put(&transcript("a", Status::Done, 30_000, 12_000))
        .unwrap();
    db.conn
        .execute("DELETE FROM transcript WHERE object_id = 'a'", [])
        .unwrap();
    let n: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM segment", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 0);
}

#[test]
fn the_status_column_rejects_anything_but_done_and_no_speech() {
    let d = dir();
    let db = TranscriptDb::open_rw(&d.path().join("t.sqlite")).unwrap();
    let r = db.conn.execute(
        "INSERT INTO transcript VALUES('x', 'failed', 'm', 'h', 0, 0, 0, 0.0, 0)",
        [],
    );
    assert!(r.is_err());
}

#[test]
fn reopening_keeps_the_data() {
    let d = dir();
    let path = d.path().join("t.sqlite");
    let t = transcript("a", Status::Done, 30_000, 12_000);
    TranscriptDb::open_rw(&path).unwrap().put(&t).unwrap();
    let again = TranscriptDb::open_rw(&path).unwrap();
    assert_eq!(again.get("a").unwrap(), Some(t));
}

#[test]
fn a_writer_and_a_read_only_reader_share_one_wal_file() {
    let d = dir();
    let path = d.path().join("t.sqlite");
    let writer = TranscriptDb::open_rw(&path).unwrap();
    let reader = TranscriptDb::open_ro(&path).unwrap().expect("file exists");
    assert_eq!(reader.get("a").unwrap(), None);

    // The reader is already open when the writer stores; its next read sees it.
    let t = transcript("a", Status::Done, 30_000, 12_000);
    writer.put(&t).unwrap();
    assert_eq!(reader.get("a").unwrap(), Some(t));
    assert_eq!(reader.count_by_status().unwrap(), (1, 0));
}

#[test]
fn a_read_only_connection_cannot_write() {
    let d = dir();
    let path = d.path().join("t.sqlite");
    TranscriptDb::open_rw(&path).unwrap();
    let reader = TranscriptDb::open_ro(&path).unwrap().unwrap();
    assert!(
        reader
            .put(&transcript("a", Status::Done, 30_000, 12_000))
            .is_err()
    );
}

#[test]
fn open_ro_on_a_missing_file_gives_none_and_creates_nothing() {
    let d = dir();
    let path = d.path().join("none.sqlite");
    assert!(TranscriptDb::open_ro(&path).unwrap().is_none());
    assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0);
}

#[test]
fn open_ro_on_a_file_without_a_schema_gives_none() {
    let d = dir();
    let path = d.path().join("empty.sqlite");
    std::fs::write(&path, b"").unwrap();
    assert!(TranscriptDb::open_ro(&path).unwrap().is_none());
}

#[test]
fn a_newer_user_version_is_newer_for_the_writer_and_none_for_the_reader() {
    let d = dir();
    let path = d.path().join("t.sqlite");
    let t = transcript("a", Status::Done, 30_000, 12_000);
    {
        let db = TranscriptDb::open_rw(&path).unwrap();
        db.put(&t).unwrap();
        db.conn.pragma_update(None, "user_version", 3).unwrap();
    }
    match TranscriptDb::open_rw(&path) {
        Err(DbError::Newer(3)) => {}
        other => panic!("expected Newer(3), got {other:?}"),
    }
    assert!(TranscriptDb::open_ro(&path).unwrap().is_none());

    // The file was not touched: back at version 2 the data is all there.
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 2).unwrap();
    drop(conn);
    assert_eq!(
        TranscriptDb::open_rw(&path).unwrap().get("a").unwrap(),
        Some(t)
    );
}

/// The schema of release 1: no `engine` column, `user_version` 1, with two stored transcripts.
fn write_v1_file(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE transcript(
            object_id TEXT PRIMARY KEY,
            status TEXT NOT NULL CHECK(status IN ('done','no_speech')),
            model TEXT NOT NULL,
            helper_version TEXT NOT NULL,
            created_ms INTEGER NOT NULL,
            audio_ms INTEGER NOT NULL,
            speech_ms INTEGER NOT NULL,
            mean_p REAL NOT NULL,
            wall_ms INTEGER NOT NULL
        );
        CREATE TABLE segment(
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
        INSERT INTO transcript VALUES('a', 'done', 'ggml-small-q8_0', '1.9.6-1',
                                      1700000000000, 30000, 15000, 0.75, 12000);
        INSERT INTO transcript VALUES('b', 'no_speech', 'ggml-small-q8_0', '1.9.6-1',
                                      1700000000000, 4000, 0, 0.0, 900);
        INSERT INTO segment VALUES('a', 0, 0, 2500, 'مرحبا بكم', 0.875, 0.0625, 0);
        INSERT INTO segment VALUES('a', 1, 3000, 5500, 'ال deploy تأخر', 0.875, 0.0625, 1);
        PRAGMA user_version = 1;",
    )
    .unwrap();
}

#[test]
fn a_version_1_file_is_upgraded_in_place_and_keeps_its_rows_as_whisper() {
    let d = dir();
    let path = d.path().join("t.sqlite");
    write_v1_file(&path);

    let db = TranscriptDb::open_rw(&path).unwrap();
    assert_eq!(user_version(&db.conn).unwrap(), 2);
    let a = db.get("a").unwrap().unwrap();
    assert_eq!(a.engine, ENGINE_WHISPER);
    assert_eq!(a.segments.len(), 2);
    assert!(a.segments[1].low);
    assert_eq!(db.get("b").unwrap().unwrap().engine, ENGINE_WHISPER);
    assert_eq!(db.count_by_engine().unwrap(), vec![("whisper".into(), 2)]);

    // New rows of either engine are stored next to the old ones.
    let mut cloud = transcript("c", Status::Done, 30_000, 2000);
    cloud.engine = ENGINE_ELEVENLABS.into();
    db.put(&cloud).unwrap();
    assert_eq!(db.get("c").unwrap(), Some(cloud));
}

#[test]
fn open_ro_reads_a_version_1_file_as_whisper_without_changing_it() {
    let d = dir();
    let path = d.path().join("t.sqlite");
    write_v1_file(&path);

    let db = TranscriptDb::open_ro(&path)
        .unwrap()
        .expect("v1 is readable");
    assert_eq!(db.get("a").unwrap().unwrap().engine, ENGINE_WHISPER);
    assert_eq!(db.get("b").unwrap().unwrap().status, Status::NoSpeech);
    assert_eq!(db.count_by_engine().unwrap(), vec![("whisper".into(), 2)]);
    assert_eq!(db.count_by_status().unwrap(), (1, 1));
    drop(db);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), 1, "a reader never upgrades");
}

#[test]
fn a_version_2_round_trip_keeps_the_engine() {
    let d = dir();
    let path = d.path().join("t.sqlite");
    let mut cloud = transcript("a", Status::Done, 30_000, 2000);
    cloud.engine = ENGINE_ELEVENLABS.into();
    cloud.model = "scribe_v3".into();
    let local = transcript("b", Status::Done, 30_000, 12_000);
    {
        let db = TranscriptDb::open_rw(&path).unwrap();
        db.put(&cloud).unwrap();
        db.put(&local).unwrap();
    }
    let reader = TranscriptDb::open_ro(&path)
        .unwrap()
        .expect("v2 is readable");
    assert_eq!(reader.get("a").unwrap(), Some(cloud));
    assert_eq!(reader.get("b").unwrap(), Some(local));
    assert_eq!(
        reader.count_by_engine().unwrap(),
        vec![("elevenlabs".into(), 1), ("whisper".into(), 1)]
    );
}

#[test]
fn a_failed_upgrade_leaves_the_file_at_version_1() {
    let d = dir();
    let path = d.path().join("t.sqlite");
    write_v1_file(&path);
    // A column of that name is already there, so the ALTER fails.
    Connection::open(&path)
        .unwrap()
        .execute_batch("ALTER TABLE transcript ADD COLUMN engine TEXT")
        .unwrap();

    assert!(TranscriptDb::open_rw(&path).is_err());
    let conn = Connection::open(&path).unwrap();
    assert_eq!(user_version(&conn).unwrap(), 1);
    let n: i64 = conn
        .query_row("SELECT COUNT(*) FROM transcript", [], |r| r.get(0))
        .unwrap();
    assert_eq!(n, 2, "no row was lost");
}

#[test]
fn only_whisper_gets_the_whisper_rules() {
    assert!(whisper_rules(ENGINE_WHISPER));
    assert!(!whisper_rules(ENGINE_ELEVENLABS));
    assert!(!whisper_rules(""));
}

#[test]
fn counts_by_status() {
    let d = dir();
    let db = TranscriptDb::open_rw(&d.path().join("t.sqlite")).unwrap();
    assert_eq!(db.count_by_status().unwrap(), (0, 0));
    db.put(&transcript("a", Status::Done, 30_000, 1)).unwrap();
    db.put(&transcript("b", Status::Done, 30_000, 1)).unwrap();
    db.put(&transcript("c", Status::NoSpeech, 30_000, 1))
        .unwrap();
    assert_eq!(db.count_by_status().unwrap(), (2, 1));
}

#[test]
fn the_median_wall_time_is_per_30_seconds_of_audio() {
    let d = dir();
    let db = TranscriptDb::open_rw(&d.path().join("t.sqlite")).unwrap();
    assert_eq!(db.median_wall_per_30s().unwrap(), None);

    // 30 s in 6 s, 60 s in 24 s (12 s per 30 s), 15 s in 9 s (18 s per 30 s).
    db.put(&transcript("a", Status::Done, 30_000, 6000))
        .unwrap();
    assert_eq!(db.median_wall_per_30s().unwrap(), Some(6000.0));
    db.put(&transcript("b", Status::Done, 60_000, 24_000))
        .unwrap();
    assert_eq!(
        db.median_wall_per_30s().unwrap(),
        Some(9000.0),
        "an even count averages the middle two"
    );
    db.put(&transcript("c", Status::Done, 15_000, 9000))
        .unwrap();
    assert_eq!(db.median_wall_per_30s().unwrap(), Some(12_000.0));

    // No audio length: not counted (and no division by zero).
    db.put(&transcript("d", Status::NoSpeech, 0, 500)).unwrap();
    assert_eq!(db.median_wall_per_30s().unwrap(), Some(12_000.0));
}
