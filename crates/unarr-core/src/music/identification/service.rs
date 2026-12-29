//! Lidarr's `IdentificationService`: each group of files matched against
//! its candidate releases, the files assigned to tracks by Munkres on the
//! track distance, the release with the smallest distance kept, and the
//! fingerprints asked for when the match is poor.

use super::calculator::{album_release_distance, total_track_number, track_distance};
use super::candidates::{
    db_candidates_from_fingerprint, db_candidates_from_tags, remote_candidates, Library, Overrides,
    RemoteAlbums,
};
use super::grouping::group_tracks;
use super::model::{CandidateRelease, LocalAlbumRelease, LocalTrack, TrackInfo, TrackMapping};
use super::munkres::Munkres;
use crate::music::fingerprint::AllowFingerprinting;

/// `ImportDecisionMakerConfig`, the parts identification reads.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    pub new_download: bool,
    pub single_release: bool,
    pub include_existing: bool,
    pub add_new_artists: bool,
    pub allow_fingerprinting: AllowFingerprinting,
}

/// What fingerprinting gives a file: `Lookup(tracks, threshold)` sets the
/// AcoustID recording ids of the files it could fingerprint.
pub trait Fingerprints {
    fn lookup(&self, tracks: &mut [LocalTrack], threshold: f64);
}

/// No fingerprinting at all (`fpcalc` missing).
pub struct NoFingerprints;

impl Fingerprints for NoFingerprints {
    fn lookup(&self, _: &mut [LocalTrack], _: f64) {}
}

/// `IAugmentingService.Augment`: what the aggregators add to a group or a
/// file before it is identified (the file name's tags, for one).
pub trait Augment {
    fn augment_release(&self, _release: &mut LocalAlbumRelease) {}
    fn augment_track(&self, _track: &mut LocalTrack, _other_files: bool) {}
}

/// No aggregation.
pub struct NoAugment;
impl Augment for NoAugment {}

/// What identification reads from outside: the library, the metadata
/// server, fingerprints, the file tags of the library's own files and the
/// aggregators.
pub struct Sources<'a> {
    pub library: &'a dyn Library,
    pub remote: &'a dyn RemoteAlbums,
    pub fingerprints: &'a dyn Fingerprints,
    pub augment: &'a dyn Augment,
    /// `ReadTags` of a library file a candidate brings along.
    pub read_tags: &'a dyn Fn(&str) -> crate::music::tags::ParsedTrackInfo,
}

fn fingerprinting_allowed(config: &Config) -> bool {
    !(config.allow_fingerprinting == AllowFingerprinting::Never
        || (config.allow_fingerprinting == AllowFingerprinting::NewFiles && !config.new_download))
}

/// `ShouldFingerprint`.
fn should_fingerprint(release: &LocalAlbumRelease) -> bool {
    let worst = release
        .track_mapping
        .mapping
        .iter()
        .map(|(_, _, d)| d.normalized_distance())
        .fold(None, |acc: Option<f64>, d| Some(acc.map_or(d, |a| a.max(d))))
        .unwrap_or(1.0);
    release.distance.normalized_distance() > 0.15
        || !release.track_mapping.local_extra.is_empty()
        || !release.track_mapping.mb_extra.is_empty()
        || worst > 0.40
}

/// The files, and the tracks, of one identification at most: the matching
/// holds a square matrix of them. A box set of 225 discs, 15 tracks each,
/// has 3,375. Not in the original.
pub const MAX_FILES: usize = 5000;

/// `MapReleaseTracks`.
pub fn map_release_tracks(local: &[LocalTrack], tracks: &[TrackInfo]) -> TrackMapping {
    let mut costs = vec![vec![0.0; tracks.len()]; local.len()];
    let totals: Vec<i32> = tracks.iter().map(|t| total_track_number(t, tracks)).collect();
    // Only the costs are kept: the few distances the result needs are
    // computed again.
    let distance = |row: usize, col: usize| track_distance(&local[row], &tracks[col], totals[col], false);
    for (row, costs) in costs.iter_mut().enumerate() {
        for (col, cost) in costs.iter_mut().enumerate() {
            *cost = distance(row, col).normalized_distance();
        }
    }
    let mut m = Munkres::new(costs);
    m.run();
    let mut result = TrackMapping::default();
    for (row, col) in m.solution() {
        result
            .mapping
            .push((local[row].path.clone(), col, distance(row, col)));
    }
    result.local_extra = local
        .iter()
        .filter(|l| !result.mapping.iter().any(|(p, _, _)| *p == l.path))
        .map(|l| l.path.clone())
        .collect();
    result.mb_extra = (0..tracks.len())
        .filter(|i| !result.mapping.iter().any(|(_, c, _)| c == i))
        .collect();
    result
}

/// `ToLocalTrack`: the library files of the candidates as local tracks,
/// those already among the files taken from there.
fn to_local_tracks(
    sources: &Sources<'_>,
    files: &[super::model::ExistingFile],
    release: &LocalAlbumRelease,
) -> Vec<LocalTrack> {
    let mut out: Vec<LocalTrack> = Vec::new();
    for f in files {
        if let Some(t) = release.local_tracks.iter().find(|t| t.path == f.path) {
            out.push(t.clone());
        }
    }
    for f in files {
        if release.local_tracks.iter().any(|t| t.path == f.path) || out.iter().any(|t| t.path == f.path) {
            continue;
        }
        out.push(LocalTrack {
            path: f.path.clone(),
            size: f.size,
            file_track_info: (sources.read_tags)(&f.path),
            existing_file: true,
            additional_file: true,
            ..Default::default()
        });
    }
    for t in &mut out {
        sources.augment.augment_track(t, true);
    }
    out
}

fn distinct_files(candidates: &[CandidateRelease]) -> Vec<super::model::ExistingFile> {
    let mut out: Vec<super::model::ExistingFile> = Vec::new();
    for f in candidates.iter().flat_map(|c| &c.existing_tracks) {
        if !out.iter().any(|o| o.path == f.path) {
            out.push(f.clone());
        }
    }
    out
}

/// `GetBestRelease`.
fn best_release(
    local: &mut LocalAlbumRelease,
    candidates: &[CandidateRelease],
    extra_on_disk: &[LocalTrack],
) {
    let mut best = 1.0;
    for candidate in candidates {
        let extra: Vec<LocalTrack> = extra_on_disk
            .iter()
            .filter(|t| candidate.existing_tracks.iter().any(|e| e.path == t.path))
            .cloned()
            .collect();
        let mut all: Vec<LocalTrack> = local.local_tracks.clone();
        for e in &extra {
            if !all.iter().any(|t| t.path == e.path) {
                all.push(e.clone());
            }
        }
        let tracks = candidate.release.tracks.len();
        if all.len().max(tracks) > MAX_FILES {
            tracing::warn!(
                "Release {} is not compared: {} files and {tracks} tracks, over the limit of {MAX_FILES}",
                candidate.release.foreign_release_id,
                all.len()
            );
            continue;
        }
        let mapping = map_release_tracks(&all, &candidate.release.tracks);
        let distance = album_release_distance(&all, &candidate.release, &mapping);
        let current = distance.normalized_distance();
        tracing::debug!(
            "Release {} [{} tracks] has distance {current} vs best distance {best}",
            candidate.release.foreign_release_id,
            candidate.release.track_count
        );
        if current < best {
            best = current;
            local.distance = distance;
            local.album_release = Some(candidate.release.clone());
            local.existing_tracks = extra;
            local.track_mapping = mapping;
            if current == 0.0 {
                break;
            }
        }
    }
}

/// `IdentifyRelease`.
fn identify_release(
    sources: &Sources<'_>,
    local: &mut LocalAlbumRelease,
    overrides: &Overrides,
    config: &Config,
) {
    if local.track_count() > MAX_FILES {
        let first = local.local_tracks.first().map_or("", |t| t.path.as_str());
        tracing::warn!(
            "{} files taken for one album are not identified, over the limit of {MAX_FILES}: {first} and the others",
            local.track_count()
        );
        return;
    }
    let library = sources.library;
    let mut fingerprinted = false;
    let mut candidates = db_candidates_from_tags(library, local, overrides, config.include_existing);
    if candidates.is_empty() && config.add_new_artists {
        candidates = remote_candidates(sources.remote, local);
    }
    if candidates.is_empty() && fingerprinting_allowed(config) {
        sources.fingerprints.lookup(&mut local.local_tracks, 0.5);
        fingerprinted = true;
        candidates = db_candidates_from_fingerprint(library, local, overrides, config.include_existing);
        if candidates.is_empty() && config.add_new_artists {
            candidates = remote_candidates(sources.remote, local);
        }
    }
    if candidates.is_empty() {
        // The overrides, as the original sets them, are the caller's.
        return;
    }
    let mut all_local = to_local_tracks(sources, &distinct_files(&candidates), local);
    best_release(local, &candidates, &all_local);

    if !fingerprinted && fingerprinting_allowed(config) && should_fingerprint(local) {
        sources.fingerprints.lookup(&mut local.local_tracks, 0.5);
        if overrides.album.is_none() && overrides.release.is_none() {
            let db = db_candidates_from_fingerprint(library, local, overrides, config.include_existing);
            let remote = if config.add_new_artists {
                remote_candidates(sources.remote, local)
            } else {
                Vec::new()
            };
            // `ExceptBy(release id)`: a remote release (id 0) once at most.
            let mut new_candidates: Vec<CandidateRelease> = Vec::new();
            for c in db.into_iter().chain(remote) {
                if !candidates.iter().any(|x| x.release.id == c.release.id)
                    && !new_candidates.iter().any(|x| x.release.id == c.release.id)
                {
                    new_candidates.push(c);
                }
            }
            // The original adds the new candidates' library files with
            // `ExceptBy(..., allLocalTracks, ...)` after `AddRange`: the
            // extension is lazy, and by then every candidate is among those
            // excepted, so no file is added. Their files are not scored.
            candidates.extend(new_candidates);
        }
        sources.fingerprints.lookup(&mut all_local, 0.5);
        best_release(local, &candidates, &all_local);
    }
    local.populate_match();
}

/// `Identify`: the files grouped (or taken as one release), augmented and
/// identified.
pub fn identify(
    sources: &Sources<'_>,
    tracks: Vec<LocalTrack>,
    overrides: &Overrides,
    config: &Config,
) -> Vec<LocalAlbumRelease> {
    let mut releases = if config.single_release {
        vec![LocalAlbumRelease::new(tracks)]
    } else {
        group_tracks(&tracks)
    };
    for r in &mut releases {
        sources.augment.augment_release(r);
    }
    let count = releases.len();
    for (i, r) in releases.iter_mut().enumerate() {
        tracing::info!("Identifying album {}/{count}", i + 1);
        identify_release(sources, r, overrides, config);
    }
    releases
}

/// The release a group was matched to, by its MusicBrainz id.
pub fn matched_release_ids(releases: &[LocalAlbumRelease]) -> Vec<String> {
    releases
        .iter()
        .filter_map(|r| r.album_release.as_ref().map(|a| a.foreign_release_id.clone()))
        .collect()
}
