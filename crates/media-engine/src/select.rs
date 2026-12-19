use crate::error::MediaError;
use crate::types::{MediaOption, OptionKind};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum QualityChoice {
    Best,
    Smallest,
    /// Highest option whose height is at most this value; errors if none exists.
    MaxHeight(u32),
    /// Exactly this height; errors when the source does not offer it.
    ExactHeight(u32),
    AudioOnly,
}

/// Picks an option from what the source really offers. A quality that does not
/// exist is an error, never silently substituted (except `Best`/`MaxHeight`,
/// which are defined as "best available").
pub fn select_option(options: &[MediaOption], choice: QualityChoice) -> Result<&MediaOption, MediaError> {
    let video = || options.iter().filter(|o| o.kind == OptionKind::Video);
    let height = |o: &&MediaOption| o.height.unwrap_or(0);
    let rank = |o: &&MediaOption| {
        (o.height.unwrap_or(0), o.fps.map_or(0, |f| f as u32), o.bitrate_kbps.map_or(0, |b| b as u64))
    };
    let found = match choice {
        QualityChoice::Best => {
            video().max_by_key(rank).or_else(|| options.iter().find(|o| o.kind == OptionKind::Image))
        }
        QualityChoice::Smallest => video().min_by_key(|o| (o.est_size.unwrap_or(u64::MAX), height(o))),
        QualityChoice::MaxHeight(h) => video().filter(|o| height(o) <= h).max_by_key(rank),
        QualityChoice::ExactHeight(h) => video().filter(|o| height(o) == h).max_by_key(rank),
        QualityChoice::AudioOnly => options
            .iter()
            .filter(|o| o.kind == OptionKind::Audio)
            .max_by_key(|o| o.bitrate_kbps.map_or(0, |b| b as u64)),
    };
    found.ok_or(MediaError::QualityUnavailable)
}
