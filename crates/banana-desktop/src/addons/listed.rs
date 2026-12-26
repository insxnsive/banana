//! The tracks of an add-on's answer once they are checked, each with what the page gets beside it.

use super::FoundSong;
use super::covers::{Size, Wanted};
use banana_addon::{AddonTrack, ProviderCredit, ProviderDate, to_credits, to_date, to_track_meta};
use banana_core::track::TrackMeta;
use banana_ipc::Outbound;

/// A track that passed every check, its credited artists, its day, and the picture address the add-on gave for it.
pub(super) struct Listed {
    track: TrackMeta,
    credits: Vec<ProviderCredit>,
    date: Option<ProviderDate>,
    pub(super) picture: Option<String>,
    /// The code of its recording, and whether the service verified its uploader. Both for Listen together only.
    isrc: Option<String>,
    verified: bool,
}

impl Listed {
    /// The track as Listen together compares it with the host's.
    pub(super) fn into_found(self) -> FoundSong {
        FoundSong {
            track: self.track,
            isrc: self.isrc,
            verified: self.verified,
        }
    }
}

/// The tracks of an answer that can be shown, in order.
pub(super) fn from_addon(source: &str, tracks: &[AddonTrack], plays: bool) -> Vec<Listed> {
    tracks
        .iter()
        .filter_map(|track| {
            Some(Listed {
                track: to_track_meta(source, track, plays)?,
                credits: to_credits(source, &track.artists),
                date: to_date(track),
                picture: track.artwork_url.clone(),
                isrc: track.checked_isrc().map(str::to_owned),
                verified: track.uploader_verified,
            })
        })
        .collect()
}

/// The lists a page message carries: the tracks, and the credits and the day of each in the same order.
pub(super) struct ForPage {
    pub(super) tracks: Vec<TrackMeta>,
    pub(super) credits: Vec<Vec<ProviderCredit>>,
    pub(super) dates: Vec<Option<ProviderDate>>,
}

pub(super) fn for_page(tracks: &[Listed]) -> ForPage {
    ForPage {
        tracks: tracks.iter().map(|one| one.track.clone()).collect(),
        credits: tracks.iter().map(|one| one.credits.clone()).collect(),
        dates: tracks.iter().map(|one| one.date.clone()).collect(),
    }
}

/// The pictures of an artist or release page, numbered as `providerBrowseArt` counts: the page's own picture, then each
/// track's, then each release's, then an artist's wide one. The page's own and the releases are drawn large. They are counted over what `page`
/// holds, which a long answer may have been cut to.
pub(super) fn page_pictures(
    page: &Outbound,
    own: Option<String>,
    tracks: &[Listed],
    releases: Vec<Option<String>>,
    banner: Option<String>,
) -> Vec<Wanted> {
    let (track_count, release_count) = match page {
        Outbound::ProviderArtist {
            artist: Some(_),
            tracks,
            collections,
            ..
        } => (tracks.len(), collections.len()),
        Outbound::ProviderCollection {
            collection: Some(_),
            tracks,
            ..
        } => (tracks.len(), 0),
        Outbound::ProviderArtistTracks { tracks, .. }
        | Outbound::ProviderRelated { tracks, .. } => (tracks.len(), 0),
        _ => return Vec::new(),
    };
    let tracks = tracks.iter().take(track_count);
    let releases = releases.into_iter().take(release_count);
    let mut wanted: Vec<_> = std::iter::once((own, Size::Large))
        .chain(tracks.map(|one| (one.picture.clone(), Size::Row)))
        .chain(releases.map(|address| (address, Size::Large)))
        .chain(std::iter::once((banner, Size::Banner)))
        .zip(0..)
        .filter_map(|((address, size), index)| {
            Some(Wanted {
                index,
                address: address?,
                size,
            })
        })
        .collect();
    // It fills the top of the page, so it downloads first.
    wanted.sort_by_key(|one| one.size != Size::Banner);
    wanted
}
