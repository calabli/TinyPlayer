use super::tests::setup;
use super::*;
use crate::test_dir::TestDir;

fn expired(name: &str) -> (TestDir, Library, Entry) {
    let (dir, lib) = setup(name);
    let file = dir.join("media/a.mp4");
    std::fs::write(&file, b"real").unwrap();
    let entry = lib.move_to_bin(&file, 0.0).unwrap();
    lib.db.execute("UPDATE trash SET deleted_at=0", []).unwrap();
    (dir, lib, entry)
}

#[test]
fn late_staging_is_excluded_even_after_the_startup_check() {
    let (_dir, lib, entry) = expired("late-stage");
    assert!(lib.recover_bin().unwrap());
    lib.stage_purge(entry.id).unwrap();
    assert_eq!(lib.purge_expired(7), 0);
    assert!(lib.recover_bin().unwrap());
    assert_eq!(lib.purge_expired(7), 0);
    assert_eq!(lib.bin_entries().unwrap()[0].deleted_at, 0);
    assert_eq!(std::fs::read(entry.stored).unwrap(), b"real");
}

#[test]
fn unresolved_rename_does_not_change_history_or_block_other_expiry() {
    let (dir, lib, entry) = expired("unrelated-expiry");
    let file = dir.join("media/b.mp4");
    std::fs::write(&file, b"other").unwrap();
    let pending = lib.move_to_bin(&file, 0.0).unwrap();
    lib.db.execute("UPDATE trash SET deleted_at=0", []).unwrap();
    let stored = Path::new(&pending.stored);
    RenameLog::open(&lib)
        .unwrap()
        .prepare(stored, &file, &crate::file_identity::file(stored).unwrap(), true)
        .unwrap();
    std::fs::write(stored, b"changed").unwrap();
    assert!(!lib.recover_bin().unwrap());
    assert_eq!(lib.purge_expired(7), 1);
    assert!(!Path::new(&entry.stored).exists());
    assert_eq!(lib.bin_entries().unwrap()[0].deleted_at, 0);
    assert_eq!(std::fs::read(stored).unwrap(), b"changed");
}

#[test]
fn mixed_version_logs_deduplicate_and_quarantine_conflicts() {
    let (dir, lib, entry) = expired("mixed-versions");
    let stored = Path::new(&entry.stored);
    RenameLog::open(&lib).unwrap().prepare(stored, Path::new(&entry.original), "id", true).unwrap();
    let db = rusqlite::Connection::open(dir.join("t.bin-renames.db")).unwrap();
    for conflict in [false, true] {
        db.execute_batch(
            "CREATE TABLE renames(stored TEXT PRIMARY KEY, original TEXT, identity TEXT, restoring INTEGER);
            INSERT INTO renames SELECT stored,original,identity,restoring FROM operations",
        )
        .unwrap();
        if conflict {
            db.execute("UPDATE renames SET original='different'", []).unwrap();
        }
        RenameLog::open(&lib).unwrap();
        let count: i64 = db.query_row("SELECT COUNT(*) FROM conflicts", [], |r| r.get(0)).unwrap();
        assert_eq!(count, i64::from(conflict));
    }
    let b = dir.join("media/b.mp4");
    std::fs::write(&b, b"unrelated").unwrap();
    lib.move_to_bin(&b, 0.0).unwrap();
    assert!(!lib.recover_bin().unwrap());
    assert_eq!(lib.purge_expired(7), 0);
}

#[cfg(unix)]
#[test]
fn recovery_removes_only_a_registered_staging_directory() {
    let (_dir, lib, entry) = expired("registered-dir");
    lib.stage_purge(entry.id).unwrap();
    lib.reserve_payload(entry.id).unwrap();
    let stage = Library::purge_stage(&entry);
    let private = stage.with_extension("private");
    std::fs::rename(&stage, private.join("payload")).unwrap();
    assert!(lib.recover_bin().unwrap());
    assert!(!private.exists());
    assert_eq!(std::fs::read(entry.stored).unwrap(), b"real");
}

#[test]
fn scanner_honors_a_new_never_policy_while_waiting_for_recovery() {
    // Isolate the real scanner and its default data directory from parallel tests.
    const CHILD: &str = "TP_RETENTION_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let (dir, _) = setup("scanner-child");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "library::trash::recovery_tests::scanner_honors_a_new_never_policy_while_waiting_for_recovery",
            ])
            .env(CHILD, "1")
            .env("TINYPLAYER_DATA_DIR", dir.as_os_str())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let db = Library::db_path();
    let store = crate::history::Store::open(&db).unwrap();
    let lib = Library::open(&db).unwrap();
    let file = db.with_file_name("a.mp4");
    std::fs::write(&file, b"test").unwrap();
    let entry = lib.move_to_bin(&file, 0.0).unwrap();
    lib.db.execute("UPDATE trash SET deleted_at=0", []).unwrap();
    let mut settings = store.load_settings();
    let mut scanner = crate::scanner::Scanner::spawn(eframe::egui::Context::default(), Some(settings.trash_days));
    let guard = lib.purge_lock().unwrap();
    scanner.scan();
    settings.trash_days = 0;
    assert!(store.save_settings(&settings, std::time::Duration::from_secs(1)));
    drop(guard);
    loop {
        if let crate::scanner::Msg::Maintenance { recovery_pending, cleanup_failed } =
            scanner.rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap()
        {
            assert!(!recovery_pending && !cleanup_failed);
            break;
        }
    }
    scanner.quit();
    assert_eq!(std::fs::read(entry.stored).unwrap(), b"test");
}

#[test]
fn interrupted_transaction_unwinds_before_recovery() {
    let (dir, lib, entry) = expired("panic-stage");
    let db = dir.join("t.db");
    let worker = std::thread::spawn(move || {
        let lib = Library::open(&db).unwrap();
        let _guard = lib.purge_lock().unwrap();
        lib.stage_purge(entry.id).unwrap();
        let tx = lib.write_transaction(BUSY_TIMEOUT).unwrap();
        tx.execute("DELETE FROM trash", []).unwrap();
        panic!("injected worker failure");
    });
    assert!(worker.join().is_err());
    assert!(lib.recover_bin().unwrap());
    assert_eq!(lib.bin_count(), 1);
    assert_eq!(std::fs::read(entry.stored).unwrap(), b"real");
}

#[test]
fn an_entry_survives_its_disk_getting_another_device_number() {
    for restore in [true, false] {
        let (dir, lib, entry) = expired(&format!("remount-{restore}"));
        let saved: String = lib.db.query_row("SELECT identity FROM trash_identity", [], |r| r.get(0)).unwrap();
        let moved = format!("999999:{}", saved.split_once(':').unwrap().1);
        lib.db.execute("UPDATE trash_identity SET identity=?1", [&moved]).unwrap();
        if restore {
            // Interrupted first: the journal has the old number too.
            let (stored, file) = (Path::new(&entry.stored), dir.join("media/a.mp4"));
            RenameLog::open(&lib).unwrap().prepare(stored, &file, &moved, true).unwrap();
            std::fs::rename(stored, &file).unwrap();
            assert!(lib.recover_bin().unwrap());
            assert_eq!(lib.restore_from_bin(entry.id).unwrap(), file);
        } else {
            assert_eq!(lib.purge_one(entry.id).unwrap(), PurgeOutcome::Deleted);
        }
        assert_eq!(lib.bin_count(), 0);
    }
}

#[test]
fn an_entry_whose_file_is_gone_can_be_purged_or_expire() {
    for expire in [true, false] {
        let (_dir, lib, entry) = expired(&format!("gone-{expire}"));
        std::fs::remove_file(&entry.stored).unwrap();
        assert!(entry.gone());
        if expire {
            assert_eq!(lib.expire_bin(&7.into()).unwrap(), (1, 0));
        } else {
            lib.db.execute("DELETE FROM trash_identity", []).unwrap();
            assert_eq!(lib.purge_one(entry.id).unwrap(), PurgeOutcome::Deleted);
        }
        assert_eq!(lib.bin_count(), 0);
    }
}

#[test]
fn a_missing_file_is_kept_while_an_interrupted_restore_may_have_it() {
    let (dir, lib, entry) = expired("gone-pending");
    let stored = Path::new(&entry.stored);
    let identity = crate::file_identity::file(stored).unwrap();
    RenameLog::open(&lib).unwrap().prepare(stored, &dir.join("media/a.mp4"), &identity, true).unwrap();
    std::fs::remove_file(stored).unwrap();
    assert!(lib.purge_one(entry.id).is_err());
    assert_eq!(lib.bin_count(), 1);
}

#[test]
fn expiry_waits_without_failing_while_the_disk_is_away() {
    let (_dir, lib, entry) = expired("unplugged");
    let bin = Path::new(&entry.stored).parent().unwrap();
    let away = bin.with_file_name("away");
    std::fs::rename(bin, &away).unwrap();
    assert!(!entry.gone());
    assert_eq!(lib.expire_bin(&7.into()).unwrap(), (0, 0));
    assert!(lib.purge_one(entry.id).is_err());
    assert_eq!(lib.bin_count(), 1);
    std::fs::rename(&away, bin).unwrap();
    assert_eq!(lib.expire_bin(&7.into()).unwrap(), (1, 0));
}

#[test]
fn a_video_marked_missing_comes_back_under_its_name_with_its_row() {
    let (dir, lib) = setup("marked-missing");
    let media = dir.join("media");
    let file = media.join("a.mp4");
    std::fs::write(&file, b"real").unwrap();
    let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
    lib.upsert_file(folder, &file, 4, 1).unwrap();
    let id = lib.videos()[0].id;
    lib.db.execute("UPDATE videos SET missing=1", []).unwrap();
    let entry = lib.move_to_bin(&file, 0.0).unwrap();
    assert_eq!(lib.restore_from_bin(entry.id).unwrap(), file);
    assert_eq!(lib.videos()[0].id, id);
}

#[test]
fn a_path_typed_in_another_case_still_finds_its_row() {
    let (dir, lib) = setup("letter-case");
    let media = dir.join("media");
    let file = media.join("Movie.mp4");
    std::fs::write(&file, b"real").unwrap();
    let typed = media.join("movie.mp4");
    if !typed.exists() {
        return; // The disk tells them apart.
    }
    let folder = lib.add_folder(media.to_str().unwrap()).unwrap();
    lib.upsert_file(folder, &file, 4, 1).unwrap();
    let entry = lib.move_to_bin(&typed, 0.0).unwrap();
    assert_eq!(entry.original, display_path(&file));
    assert!(lib.videos().is_empty());
    assert_eq!(lib.restore_from_bin(entry.id).unwrap(), file);
    assert_eq!(lib.videos().len(), 1);
}
