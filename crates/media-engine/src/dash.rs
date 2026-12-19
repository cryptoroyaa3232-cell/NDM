//! MPEG-DASH (static MPD) parsing: representations and segment URL expansion.
//!
//! Supported addressing: single `BaseURL` files and `SegmentTemplate` (with or
//! without `SegmentTimeline`). `SegmentList`, live (`dynamic`) manifests and
//! `ContentProtection` are reported as errors rather than guessed at.

use crate::error::MediaError;
use serde::Deserialize;
use url::Url;

#[derive(Debug, Deserialize)]
struct Mpd {
    #[serde(rename = "@type")]
    kind: Option<String>,
    #[serde(rename = "@mediaPresentationDuration")]
    duration: Option<String>,
    #[serde(rename = "BaseURL", default)]
    base_url: Vec<String>,
    #[serde(rename = "Period", default)]
    periods: Vec<Period>,
}

#[derive(Debug, Deserialize)]
struct Period {
    #[serde(rename = "@duration")]
    duration: Option<String>,
    #[serde(rename = "BaseURL", default)]
    base_url: Vec<String>,
    #[serde(rename = "AdaptationSet", default)]
    sets: Vec<AdaptationSet>,
}

#[derive(Debug, Deserialize)]
struct AdaptationSet {
    #[serde(rename = "@mimeType")]
    mime: Option<String>,
    #[serde(rename = "@contentType")]
    content_type: Option<String>,
    #[serde(rename = "@lang")]
    lang: Option<String>,
    #[serde(rename = "@codecs")]
    codecs: Option<String>,
    #[serde(rename = "@frameRate")]
    frame_rate: Option<String>,
    #[serde(rename = "BaseURL", default)]
    base_url: Vec<String>,
    #[serde(rename = "ContentProtection", default)]
    protection: Vec<serde::de::IgnoredAny>,
    #[serde(rename = "SegmentTemplate")]
    template: Option<SegmentTemplate>,
    #[serde(rename = "SegmentList")]
    list: Option<serde::de::IgnoredAny>,
    #[serde(rename = "Representation", default)]
    representations: Vec<Representation>,
}

#[derive(Debug, Deserialize)]
struct Representation {
    #[serde(rename = "@id")]
    id: String,
    #[serde(rename = "@bandwidth")]
    bandwidth: Option<u64>,
    #[serde(rename = "@width")]
    width: Option<u32>,
    #[serde(rename = "@height")]
    height: Option<u32>,
    #[serde(rename = "@codecs")]
    codecs: Option<String>,
    #[serde(rename = "@mimeType")]
    mime: Option<String>,
    #[serde(rename = "@frameRate")]
    frame_rate: Option<String>,
    #[serde(rename = "BaseURL", default)]
    base_url: Vec<String>,
    #[serde(rename = "ContentProtection", default)]
    protection: Vec<serde::de::IgnoredAny>,
    #[serde(rename = "SegmentTemplate")]
    template: Option<SegmentTemplate>,
    #[serde(rename = "SegmentList")]
    list: Option<serde::de::IgnoredAny>,
}

#[derive(Debug, Clone, Deserialize)]
struct SegmentTemplate {
    #[serde(rename = "@media")]
    media: Option<String>,
    #[serde(rename = "@initialization")]
    init: Option<String>,
    #[serde(rename = "@startNumber")]
    start_number: Option<u64>,
    #[serde(rename = "@timescale")]
    timescale: Option<u64>,
    #[serde(rename = "@duration")]
    duration: Option<u64>,
    #[serde(rename = "SegmentTimeline")]
    timeline: Option<Timeline>,
}

#[derive(Debug, Clone, Deserialize)]
struct Timeline {
    #[serde(rename = "S", default)]
    s: Vec<TimelineS>,
}

#[derive(Debug, Clone, Deserialize)]
struct TimelineS {
    #[serde(rename = "@t")]
    t: Option<u64>,
    #[serde(rename = "@d")]
    d: u64,
    #[serde(rename = "@r")]
    r: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashTrackKind {
    Video,
    Audio,
}

/// A downloadable track with resolved URLs.
#[derive(Debug, Clone, PartialEq)]
pub struct DashTrack {
    pub kind: DashTrackKind,
    pub id: String,
    pub bandwidth: Option<u64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
    pub codecs: Option<String>,
    pub lang: Option<String>,
    pub init: Option<Url>,
    pub segments: Vec<Url>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DashManifest {
    pub duration: Option<f64>,
    pub tracks: Vec<DashTrack>,
}

/// ISO-8601 duration subset: `PT1H2M3.5S`, `P1DT2H`.
pub fn parse_iso_duration(s: &str) -> Option<f64> {
    let rest = s.strip_prefix('P')?;
    let (date, time) = rest.split_once('T').unwrap_or((rest, ""));
    let mut total = 0f64;
    let mut num = String::new();
    for c in date.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
        } else {
            let v: f64 = num.parse().ok()?;
            num.clear();
            total += match c {
                'D' => v * 86400.0,
                'W' => v * 604800.0,
                _ => return None, // years/months are ambiguous
            };
        }
    }
    for c in time.chars() {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
        } else {
            let v: f64 = num.parse().ok()?;
            num.clear();
            total += match c {
                'H' => v * 3600.0,
                'M' => v * 60.0,
                'S' => v,
                _ => return None,
            };
        }
    }
    num.is_empty().then_some(total)
}

fn parse_frame_rate(s: &str) -> Option<f64> {
    match s.split_once('/') {
        Some((a, b)) => Some(a.parse::<f64>().ok()? / b.parse::<f64>().ok().filter(|d| *d != 0.0)?),
        None => s.parse().ok(),
    }
}

/// Expands `$RepresentationID$`, `$Number$`, `$Bandwidth$`, `$Time$` with
/// optional printf width such as `$Number%05d$`.
pub fn expand_template(tpl: &str, id: &str, bandwidth: u64, number: u64, time: u64) -> String {
    let mut out = String::new();
    let mut parts = tpl.split('$');
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    let mut in_var = true;
    for part in parts {
        if in_var {
            let (name, fmt) = part.split_once('%').unwrap_or((part, ""));
            let width = fmt.strip_suffix('d').and_then(|w| w.trim_start_matches('0').parse::<usize>().ok());
            let pad = |v: u64| match width {
                Some(w) => format!("{v:0w$}"),
                None => v.to_string(),
            };
            match name {
                "" => out.push('$'),
                "RepresentationID" => out.push_str(id),
                "Bandwidth" => out.push_str(&pad(bandwidth)),
                "Number" => out.push_str(&pad(number)),
                "Time" => out.push_str(&pad(time)),
                other => {
                    out.push('$');
                    out.push_str(other);
                    out.push('$');
                }
            }
        } else {
            out.push_str(part);
        }
        in_var = !in_var;
    }
    out
}

fn base_chain(base: &Url, bases: &[&[String]]) -> Result<Url, MediaError> {
    let mut cur = base.clone();
    for level in bases {
        if let Some(b) = level.first() {
            cur = cur.join(b.trim()).map_err(|e| MediaError::BadManifest(format!("bad BaseURL: {e}")))?;
        }
    }
    Ok(cur)
}

fn template_segments(
    tpl: &SegmentTemplate,
    base: &Url,
    id: &str,
    bandwidth: u64,
    period_secs: Option<f64>,
) -> Result<(Option<Url>, Vec<Url>), MediaError> {
    let media = tpl.media.as_deref().ok_or_else(|| MediaError::BadManifest("SegmentTemplate without media".into()))?;
    let join = |s: String| base.join(&s).map_err(|e| MediaError::BadManifest(format!("bad segment URL: {e}")));
    let init = tpl.init.as_deref().map(|i| join(expand_template(i, id, bandwidth, 0, 0))).transpose()?;
    let start = tpl.start_number.unwrap_or(1);
    let timescale = tpl.timescale.unwrap_or(1).max(1);
    let mut urls = Vec::new();
    if let Some(tl) = &tpl.timeline {
        let (mut number, mut time) = (start, 0u64);
        for s in &tl.s {
            if let Some(t) = s.t {
                time = t;
            }
            let repeats = s.r.unwrap_or(0);
            if repeats < 0 {
                return Err(MediaError::BadManifest("open-ended SegmentTimeline repeat".into()));
            }
            for _ in 0..=repeats {
                urls.push(join(expand_template(media, id, bandwidth, number, time))?);
                number += 1;
                time += s.d;
            }
        }
    } else {
        let d =
            tpl.duration.ok_or_else(|| MediaError::BadManifest("SegmentTemplate needs duration or timeline".into()))?;
        let secs = period_secs.ok_or_else(|| MediaError::BadManifest("unknown presentation duration".into()))?;
        let count = (secs * timescale as f64 / d as f64).ceil() as u64;
        if count == 0 || count > 200_000 {
            return Err(MediaError::BadManifest(format!("implausible segment count {count}")));
        }
        for i in 0..count {
            urls.push(join(expand_template(media, id, bandwidth, start + i, i * d))?);
        }
    }
    Ok((init, urls))
}

pub fn parse(base: &Url, xml: &str) -> Result<DashManifest, MediaError> {
    let mpd: Mpd = quick_xml::de::from_str(xml).map_err(|e| MediaError::BadManifest(format!("invalid MPD: {e}")))?;
    if mpd.kind.as_deref() == Some("dynamic") {
        return Err(MediaError::LiveStream);
    }
    let total = mpd.duration.as_deref().and_then(parse_iso_duration);
    // Only the first period is used; multi-period manifests are rare for VOD downloads.
    let period = mpd.periods.first().ok_or_else(|| MediaError::BadManifest("MPD has no Period".into()))?;
    if mpd.periods.len() > 1 {
        return Err(MediaError::BadManifest("multi-period manifests are not supported yet".into()));
    }
    let period_secs = period.duration.as_deref().and_then(parse_iso_duration).or(total);

    let mut tracks = Vec::new();
    for set in &period.sets {
        let mime = set.mime.clone().unwrap_or_default();
        for rep in &set.representations {
            if !set.protection.is_empty() || !rep.protection.is_empty() {
                return Err(MediaError::Drm);
            }
            if set.list.is_some() || rep.list.is_some() {
                return Err(MediaError::BadManifest("SegmentList addressing is not supported yet".into()));
            }
            let rep_mime = rep.mime.clone().unwrap_or_else(|| mime.clone());
            let kind = match set.content_type.as_deref() {
                Some("video") => DashTrackKind::Video,
                Some("audio") => DashTrackKind::Audio,
                _ if rep_mime.starts_with("video/") => DashTrackKind::Video,
                _ if rep_mime.starts_with("audio/") => DashTrackKind::Audio,
                _ => continue, // subtitles/images are ignored here
            };
            let rep_base = base_chain(base, &[&mpd.base_url, &period.base_url, &set.base_url, &rep.base_url])?;
            let bandwidth = rep.bandwidth.unwrap_or(0);
            let tpl = rep.template.as_ref().or(set.template.as_ref());
            let (init, segments) = match tpl {
                Some(t) => template_segments(t, &rep_base, &rep.id, bandwidth, period_secs)?,
                // A bare BaseURL pointing at one file.
                None if !rep.base_url.is_empty() => (None, vec![rep_base.clone()]),
                None => {
                    return Err(MediaError::BadManifest(format!(
                        "representation {} has no segment addressing",
                        rep.id
                    )));
                }
            };
            tracks.push(DashTrack {
                kind,
                id: rep.id.clone(),
                bandwidth: rep.bandwidth,
                width: rep.width,
                height: rep.height,
                fps: rep.frame_rate.as_deref().or(set.frame_rate.as_deref()).and_then(parse_frame_rate),
                codecs: rep.codecs.clone().or_else(|| set.codecs.clone()),
                lang: set.lang.clone(),
                init,
                segments,
            });
        }
    }
    if tracks.is_empty() {
        return Err(MediaError::BadManifest("no audio or video representations found".into()));
    }
    Ok(DashManifest { duration: period_secs, tracks })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Url {
        Url::parse("https://cdn.test/v/manifest.mpd").unwrap()
    }

    const MPD: &str = r#"<?xml version="1.0"?>
<MPD xmlns="urn:mpeg:dash:schema:mpd:2011" type="static" mediaPresentationDuration="PT0H0M10S">
 <Period>
  <AdaptationSet contentType="video" mimeType="video/mp4" frameRate="30000/1001">
   <SegmentTemplate timescale="1000" duration="4000" initialization="$RepresentationID$/init.mp4" media="$RepresentationID$/seg-$Number%03d$.m4s" startNumber="1"/>
   <Representation id="v720" bandwidth="2500000" width="1280" height="720" codecs="avc1.64001f"/>
   <Representation id="v360" bandwidth="800000" width="640" height="360" codecs="avc1.4d401e"/>
  </AdaptationSet>
  <AdaptationSet contentType="audio" mimeType="audio/mp4" lang="fa">
   <Representation id="a1" bandwidth="128000" codecs="mp4a.40.2">
    <SegmentTemplate timescale="48000" initialization="a/init.mp4" media="a/$Time$.m4s">
     <SegmentTimeline><S t="0" d="96000" r="2"/></SegmentTimeline>
    </SegmentTemplate>
   </Representation>
  </AdaptationSet>
 </Period>
</MPD>"#;

    #[test]
    fn duration_based_template_counts_segments() {
        let m = parse(&base(), MPD).unwrap();
        assert_eq!(m.duration, Some(10.0));
        let v = m.tracks.iter().find(|t| t.id == "v720").unwrap();
        assert_eq!(v.kind, DashTrackKind::Video);
        assert_eq!(v.segments.len(), 3); // ceil(10 / 4)
        assert_eq!(v.init.as_ref().unwrap().as_str(), "https://cdn.test/v/v720/init.mp4");
        assert_eq!(v.segments[0].as_str(), "https://cdn.test/v/v720/seg-001.m4s");
        assert!((v.fps.unwrap() - 29.97).abs() < 0.01);
    }

    #[test]
    fn timeline_expands_repeats_and_times() {
        let m = parse(&base(), MPD).unwrap();
        let a = m.tracks.iter().find(|t| t.id == "a1").unwrap();
        assert_eq!(a.kind, DashTrackKind::Audio);
        assert_eq!(a.lang.as_deref(), Some("fa"));
        let urls: Vec<_> = a.segments.iter().map(|u| u.path().to_string()).collect();
        assert_eq!(urls, ["/v/a/0.m4s", "/v/a/96000.m4s", "/v/a/192000.m4s"]);
    }

    #[test]
    fn live_and_garbage_manifests_are_rejected() {
        let live = MPD.replace("type=\"static\"", "type=\"dynamic\"");
        assert!(matches!(parse(&base(), &live), Err(MediaError::LiveStream)));
        assert!(matches!(parse(&base(), "<nope/>"), Err(MediaError::BadManifest(_))));
        assert!(matches!(parse(&base(), ""), Err(MediaError::BadManifest(_))));
    }

    #[test]
    fn content_protection_is_treated_as_drm() {
        let xml = r#"<MPD type="static" mediaPresentationDuration="PT4S"><Period><AdaptationSet contentType="video" mimeType="video/mp4">
          <ContentProtection schemeIdUri="urn:uuid:edef8ba9-79d6-4ace-a3c8-27dcd51d21ed"/>
          <Representation id="1" bandwidth="1"><BaseURL>a.mp4</BaseURL></Representation></AdaptationSet></Period></MPD>"#;
        assert!(matches!(parse(&base(), xml), Err(MediaError::Drm)));
    }

    #[test]
    fn single_base_url_file_is_supported() {
        let xml = r#"<MPD type="static" mediaPresentationDuration="PT4S"><Period><AdaptationSet contentType="audio" mimeType="audio/mp4">
          <Representation id="1" bandwidth="64000"><BaseURL>audio.m4a</BaseURL></Representation></AdaptationSet></Period></MPD>"#;
        let m = parse(&base(), xml).unwrap();
        assert_eq!(m.tracks[0].segments[0].as_str(), "https://cdn.test/v/audio.m4a");
    }

    #[test]
    fn iso_durations() {
        assert_eq!(parse_iso_duration("PT1H2M3.5S"), Some(3723.5));
        assert_eq!(parse_iso_duration("PT0S"), Some(0.0));
        assert_eq!(parse_iso_duration("P1DT1H"), Some(90000.0));
        assert_eq!(parse_iso_duration("garbage"), None);
    }

    #[test]
    fn template_expansion_handles_padding_and_escapes() {
        assert_eq!(expand_template("$RepresentationID$/s-$Number%05d$.m4s", "v1", 5, 42, 0), "v1/s-00042.m4s");
        assert_eq!(expand_template("a$$b/$Bandwidth$", "x", 99, 1, 0), "a$b/99");
    }
}
