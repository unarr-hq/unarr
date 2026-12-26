//! End-to-end checks of the native PostgreSQL stores, run by
//! `python3 scripts/test-postgres.py` on a fresh cluster.
#![cfg(feature = "postgres")]

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Utc};
use unarr_core::model::Tag;
use unarr_core::sql::Connection;
use unarr_core::store::{
    catalog, config, history, paging::Paging, prowlarr, sequence, series, stats, update_history,
};
use unarr_core::{defaults, movies, music, pg_connect, Db, Personality};

const DATE: &str = "2026-01-01T00:00:00Z";

fn bootstrap(conn: &Connection, p: Personality) -> Result<()> {
    match p {
        Personality::Sonarr => defaults::ensure(conn)?,
        Personality::Radarr => defaults::ensure_movies(conn)?,
        Personality::Lidarr => music::defaults::ensure(conn)?,
        Personality::Prowlarr => return prowlarr::ensure_default_app_sync_profile(conn),
    }
    let profiles = catalog::list_quality_profiles(conn)?;
    assert_eq!(profiles.len(), if p == Personality::Lidarr { 3 } else { 6 });
    assert!(!catalog::list_quality_definitions(conn)?.is_empty());
    Ok(())
}

// The same logical tables belong to separate personalities in one database.
// Verify changes independently over the wire, then reopen the actual worker.
fn exercise(p: Personality, check: fn(&Connection) -> Result<()>) -> Result<()> {
    let dsn = std::env::var("UNARR_TEST_POSTGRES_BACKEND")?;
    let mut observer = pg_connect::connect(&dsn)?;
    let schema = format!("unarr_{}", p.app_name().to_ascii_lowercase());
    ensure!(
        !observer
            .query_one(
                "SELECT EXISTS (SELECT FROM pg_namespace WHERE nspname = $1)",
                &[&schema]
            )?
            .get::<_, bool>(0),
        "test requires a fresh database from scripts/test-postgres.py"
    );
    let db = Db::open_postgres(&dsn, p)?;
    assert!(db.postgres_version().is_some());
    let watch = db.watch(&["config"]);
    assert!(watch.take().all);
    db.call_blocking(move |c| {
        assert!(c.is_postgres() && c.as_sqlite_mut().is_none());
        bootstrap(c, p).context("first start")?;
        let tx = c.transaction()?;
        config::set_config(&tx, "test", "old")?;
        config::set_config(&tx, "Test", p.app_name())?;
        update_history::record_start(&tx, "1.0", DATE.parse()?)?;
        tx.commit()?;
        Ok(())
    })?;
    let read_watch = watch.clone();
    db.call_blocking(move |c| {
        // Read the watcher inside the worker, after accounting for the
        // previous call. A read alone must not invalidate the cache.
        assert!(!read_watch.take().is_empty());
        assert_eq!(config::config(c, "test")?.as_deref(), Some(p.app_name()));
        Ok(())
    })?;
    db.call_blocking(move |c| {
        assert!(watch.take().is_empty());
        {
            let tx = c.transaction()?;
            config::set_config(&tx, "test", "drop me")?;
        }
        assert_eq!(config::config(c, "test")?.as_deref(), Some(p.app_name()));
        let tx = c.transaction()?;
        let tag = Tag {
            id: 7,
            label: "uncommitted".into(),
        };
        catalog::insert_tag(&tx, &tag)?;
        tx.execute_batch("SAVEPOINT import_row")?;
        let error = catalog::insert_tag(&tx, &tag).unwrap_err();
        assert!(unarr_core::sql::is_constraint(error.downcast_ref().unwrap()));
        assert!(!format!("{error:#}").contains(&tag.label));
        tx.execute_batch("ROLLBACK TO import_row; RELEASE import_row")?;
        assert!(!tx.is_autocommit());
        assert_eq!(catalog::list_tags(&tx)?.len(), 1);
        // PostgreSQL silently rolls back COMMIT after a statement error.
        assert!(catalog::insert_tag(&tx, &tag).is_err());
        assert!(tx.commit().is_err());
        assert!(catalog::list_tags(c)?.is_empty());
        check(c)
    })?;
    let server: String = observer
        .query_one(
            &format!("SELECT value FROM {schema}.config WHERE key='test'"),
            &[],
        )?
        .get(0);
    assert_eq!(server, p.app_name());
    db.close();
    let reopened = Db::open_postgres(&dsn, p)?;
    reopened.call_blocking(move |c| {
        bootstrap(c, p).context("restart")?;
        assert_eq!(config::config(c, "test")?.as_deref(), Some(p.app_name()));
        assert_eq!(update_history::last_installed(c)?.as_deref(), Some("1.0"));
        Ok(())
    })?;
    reopened.close();
    Ok(())
}

#[test]
#[ignore = "requires a disposable PostgreSQL database; see scripts/test-postgres.py"]
fn sonarr() -> Result<()> {
    exercise(Personality::Sonarr, |c| {
        c.execute(
            "INSERT INTO series (id, tvdb_id, title, title_slug, clean_title, status, path, quality_profile_id, added)
             VALUES (1,101,'Example','example','example','continuing','/tv/Example',1,?1)",
            [DATE],
        )?;
        let mut second = series::get(c, 1)?.unwrap();
        second.id = 2;
        second.tvdb_id = 102;
        second.path = "/tv/Second".into();
        second.ratings.value = 8.5;
        series::insert(c, &second)?;
        assert!(series::path_exists(c, "/TV/SECOND/")?);
        assert_eq!(series::get_many(c, &[1, 2])?[1].ratings.value, 8.5);
        assert_eq!(series::find_by_clean_title_inexact(c, "anexample")?.len(), 2);

        c.execute(
            "INSERT INTO episode_files (id,series_id,season_number,relative_path,size,date_added,release_group)
             VALUES (1,1,1,'test.mkv',9000000000,?1,'group')",
            [DATE],
        )?;
        c.execute(
            "INSERT INTO episodes (id,series_id,season_number,episode_number,episode_file_id) VALUES (1,1,1,1,1)", [],
        )?;
        let counts = stats::season_statistics(c, Some(1), DATE.parse()?)?;
        let season = &counts[&1][0];
        assert_eq!(season.size_on_disk, 9_000_000_000);
        assert_eq!(season.release_groups, ["group"]);
        let download = "test's ?1 :param";
        c.execute(
            "INSERT INTO history(id, series_id, episode_id, date, event_type, languages, download_id)
             VALUES (1,1,1,?1,'grabbed','[2,3]',?2)",
            [DATE, download],
        )?;
        let paging = Paging::resolve(None, None, None, None, &[], "date");
        let filter = history::HistoryFilter {
            languages: vec![2],
            download_id: Some(download.to_string()),
            ..Default::default()
        };
        let (rows, total) = history::paged(c, &paging, &filter)?;
        assert_eq!((rows.len(), total), (1, 1));
        for (size, expected) in [(-2, 1), (-1, 1), (0, 0), (1, 0)] {
            let page = Paging::resolve(Some(2), Some(size), None, None, &[], "date");
            let (rows, total) = history::paged(c, &page, &filter)?;
            assert_eq!((rows.len(), total), (expected, 1), "page size {size}");
        }
        series::delete_cascade(c, &[1])?;
        assert!(stats::season_statistics(c, None, DATE.parse()?)?.is_empty());
        Ok(())
    })
}

#[test]
#[ignore = "requires a disposable PostgreSQL database; see scripts/test-postgres.py"]
fn radarr() -> Result<()> {
    use movies::store;
    exercise(Personality::Radarr, |c| {
        c.execute(
            "INSERT INTO movie_metadata (id,tmdb_id,title,clean_title,status,year)
             VALUES (1,101,'First','first','released',2001)",
            [],
        )?;
        c.execute(
            "INSERT INTO movies (id,movie_metadata_id,path,quality_profile_id) VALUES (1,1,'/movies/First',1)", [],
        )?;
        let mut second = store::get_movie(c, 1)?.unwrap();
        second.id = sequence::next_id(c, "movies")?;
        second.path = "/movies/Été".into();
        second.metadata.id = 2;
        second.metadata.tmdb_id = 102;
        second.metadata.title = "Été".into();
        second.metadata.clean_title = Some("ete".into());
        second.metadata.popularity = 3.75;
        second.tags = vec![1, 3];
        second.monitored = false;
        store::insert_metadata(c, &second.metadata)?;
        store::insert_movie(c, &second)?;
        assert_eq!(store::get_movie(c, 2)?, Some(second));
        assert_eq!(store::movies_by_clean_titles(c, &["ete".into()])?.len(), 1);
        assert_eq!(store::wanted_rows(c, true, false)?[0].id, 1);
        assert_eq!(store::wanted_rows(c, false, false)?[0].id, 2);
        let all = Paging::resolve(Some(2), Some(-2), None, None, &[], "date");
        assert_eq!(
            store::history_page(c, &all, &store::HistoryFilter::default())?.1,
            0
        );
        assert_eq!(store::blocklist_page(c, &all, &[], None)?.1, 0);
        Ok(())
    })
}

#[test]
#[ignore = "requires a disposable PostgreSQL database; see scripts/test-postgres.py"]
fn prowlarr() -> Result<()> {
    exercise(Personality::Prowlarr, |c| {
        let mut profile = prowlarr::get_app_sync_profile(c, 1)?.unwrap();
        profile.name = "Second".into();
        assert_eq!(prowlarr::add_app_sync_profile(c, &profile)?, 2);
        assert_eq!(prowlarr::add_indexer_mapping(c, 1, 7, 30, None)?, 1);
        let now: DateTime<Utc> = DATE.parse()?;
        let mut row = prowlarr::HistoryRow {
            id: 0,
            indexer_id: 1,
            date: prowlarr::history_date(now),
            data: Default::default(),
            event_type: Some(2),
            download_id: None,
            successful: true,
        };
        assert_eq!(prowlarr::append_history(c, &row)?, 1);
        row.data.insert("cached".into(), "1".into());
        assert_eq!(prowlarr::append_history(c, &row)?, 2);
        assert_eq!(prowlarr::count_history_since(c, 1, now, &[2])?, 1);
        assert_eq!(prowlarr::first_history_since(c, 1, now, &[2], 0)?.unwrap().id, 1);
        let filter = prowlarr::HistoryFilter {
            event_types: vec![1, 2],
            successful: Some(true),
            indexer_ids: vec![1],
            download_id: None,
        };
        let (rows, total) = prowlarr::history_page(c, &filter, true, 0, 1)?;
        assert_eq!((rows[0].id, total), (2, 2));
        prowlarr::set_solver_user_agents(c, 1, "{}")?;
        prowlarr::set_indexer_cookies(c, 1, Some("test"), Some(now))?;
        assert_eq!(prowlarr::solver_user_agents(c, 1)?.agents.as_deref(), Some("{}"));
        prowlarr::set_indexer_cookies(c, 1, None, None)?;
        assert!(prowlarr::solver_user_agents(c, 1)?.agents.is_none());
        Ok(())
    })
}

#[test]
#[ignore = "requires a disposable PostgreSQL database; see scripts/test-postgres.py"]
fn lidarr() -> Result<()> {
    use music::store;
    exercise(Personality::Lidarr, |c| {
        let mut profile = store::list_metadata_profiles(c)?.remove(0);
        profile.name = "Edited".into();
        store::save_metadata_profile(c, &profile)?;
        assert_eq!(
            store::get_metadata_profile(c, profile.id)?.unwrap().name,
            "Edited"
        );
        c.execute(
            "INSERT INTO artist_metadata (id, foreign_artist_id, name, old_foreign_artist_ids)
             VALUES (1,'artist','Artist','[\"former\"]')",
            [],
        )?;
        c.execute(
            "INSERT INTO artists (id, artist_metadata_id, clean_name, path, quality_profile_id, metadata_profile_id)
             VALUES (1,1,'artist','/music/Artist',1,1)", [],
        )?;
        c.execute(
            "INSERT INTO albums (id,foreign_album_id,artist_metadata_id,title,clean_title,album_type,release_date)
             VALUES (1,'album',1,'Album','album','Album',?1)", [DATE],
        )?;
        c.execute(
            "INSERT INTO album_releases (id,foreign_release_id,album_id,title,status,monitored)
             VALUES (1,'release',1,'Release','Official',1)",
            [],
        )?;
        c.execute(
            "INSERT INTO tracks (id,foreign_track_id,foreign_recording_id,album_release_id,artist_metadata_id)
             VALUES (1,'track','recording',1,1)", [],
        )?;
        assert_eq!(store::find_artist(c, "former")?.unwrap().id, 1);
        assert_eq!(store::artists_by_ids(c, &[1, 2])?.len(), 1);
        let all = store::album_statistics(c, None, DATE)?;
        assert_eq!(all[0].2.track_count, 1);
        assert_eq!(store::album_statistics_of(c, &[1], DATE)?, all);
        Ok(())
    })
}
