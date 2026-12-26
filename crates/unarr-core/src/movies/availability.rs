//! When a movie counts as available, as `Movie.IsAvailable` and
//! `MovieMetadata.GetReleaseDate` decide.

use chrono::{DateTime, Duration, Utc};

use super::model::{Movie, MovieStatus};

/// `GetReleaseDate`: the day the movie is released in the sense its
/// minimum availability asks for. For `released`, the earlier of the
/// digital and the physical release, else whichever there is, else ninety
/// days after the cinemas; for `inCinemas`, the cinema date; for `announced`
/// and `tba`, the first of the three dates there are (the movie itself is
/// available as soon as it is known).
pub fn release_date(movie: &Movie) -> Option<DateTime<Utc>> {
    let md = &movie.metadata;
    match movie.minimum_availability {
        // `GetReleaseDate`: the first of the three dates there are.
        MovieStatus::Tba | MovieStatus::Announced => [md.in_cinemas, md.digital_release, md.physical_release]
            .into_iter()
            .flatten()
            .min(),
        MovieStatus::InCinemas => md.in_cinemas.or_else(|| released_date(movie)),
        MovieStatus::Deleted | MovieStatus::Released => released_date(movie),
    }
}

fn released_date(movie: &Movie) -> Option<DateTime<Utc>> {
    let md = &movie.metadata;
    match (md.physical_release, md.digital_release) {
        (Some(physical), Some(digital)) => Some(physical.min(digital)),
        (Some(physical), None) => Some(physical),
        (None, Some(digital)) => Some(digital),
        (None, None) => md.in_cinemas.map(|c| c + Duration::days(90)),
    }
}

/// `IsAvailable(delay)`: whether `now` is past the release date, `delay`
/// days later when the settings ask for one.
pub fn is_available(movie: &Movie, now: DateTime<Utc>, delay_days: i64) -> bool {
    match movie.minimum_availability {
        MovieStatus::Tba | MovieStatus::Announced => true,
        MovieStatus::InCinemas | MovieStatus::Deleted | MovieStatus::Released => match release_date(movie) {
            Some(date) => now >= date + Duration::days(delay_days),
            None => false,
        },
    }
}

/// `Movie.IsAvailable` compares numbers: `Deleted` is none of those that are
/// available at once.
#[test]
fn a_minimum_availability_of_deleted_waits_for_the_release() {
    let now = Utc::now();
    let mut movie = super::decision::testing::movie(1, "Movie", 2020);
    movie.minimum_availability = MovieStatus::Deleted;
    for (released, available) in [(None, false), (Some(1), false), (Some(-1), true)] {
        movie.metadata.digital_release = released.map(|days| now + Duration::days(days));
        assert_eq!(is_available(&movie, now, 0), available, "{released:?}");
    }
}
