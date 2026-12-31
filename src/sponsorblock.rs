//! SponsorBlock (sponsor.ajay.app): parts of songs and music videos the community marked
//! as not music (talking, skits, intros, outros, filler) or as sponsor and self-promotion
//! breaks, to skip during playback.

use egui::Color32;
use sha2::{Digest, Sha256};

const API: &str = "https://sponsor.ajay.app/api/skipSegments";
const CATEGORIES: &str = r#"["music_offtopic","intro","outro","sponsor","selfpromo","interaction","filler","preview"]"#;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    MusicOfftopic,
    Intro,
    Outro,
    Sponsor,
    Selfpromo,
    Interaction,
    Filler,
    Preview,
}

impl Category {
    pub const ALL: [Self; 8] = [
        Self::MusicOfftopic,
        Self::Intro,
        Self::Outro,
        Self::Sponsor,
        Self::Selfpromo,
        Self::Interaction,
        Self::Filler,
        Self::Preview,
    ];

    pub fn api_name(self) -> &'static str {
        match self {
            Self::MusicOfftopic => "music_offtopic",
            Self::Intro => "intro",
            Self::Outro => "outro",
            Self::Sponsor => "sponsor",
            Self::Selfpromo => "selfpromo",
            Self::Interaction => "interaction",
            Self::Filler => "filler",
            Self::Preview => "preview",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "music_offtopic" => Some(Self::MusicOfftopic),
            "intro" => Some(Self::Intro),
            "outro" => Some(Self::Outro),
            "sponsor" => Some(Self::Sponsor),
            "selfpromo" => Some(Self::Selfpromo),
            "interaction" => Some(Self::Interaction),
            "filler" => Some(Self::Filler),
            "preview" => Some(Self::Preview),
            _ => None,
        }
    }

    pub fn color(self) -> Color32 {
        match self {
            Self::MusicOfftopic => Color32::from_rgb(0xFF, 0x99, 0x00),
            Self::Intro => Color32::from_rgb(0x00, 0xE5, 0xFF),
            Self::Outro => Color32::from_rgb(0x4A, 0x6C, 0xFF),
            Self::Sponsor => Color32::from_rgb(0x00, 0xD4, 0x00),
            Self::Selfpromo => Color32::from_rgb(0xFF, 0xE6, 0x00),
            Self::Interaction => Color32::from_rgb(0xCC, 0x00, 0xFF),
            Self::Filler => Color32::from_rgb(0x8A, 0x4F, 0xFF),
            Self::Preview => Color32::from_rgb(0x00, 0x8F, 0xD6),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::MusicOfftopic => crate::tr!("settings-sponsorblock-cat-music-offtopic"),
            Self::Intro => crate::tr!("settings-sponsorblock-cat-intro"),
            Self::Outro => crate::tr!("settings-sponsorblock-cat-outro"),
            Self::Sponsor => crate::tr!("settings-sponsorblock-cat-sponsor"),
            Self::Selfpromo => crate::tr!("settings-sponsorblock-cat-selfpromo"),
            Self::Interaction => crate::tr!("settings-sponsorblock-cat-interaction"),
            Self::Filler => crate::tr!("settings-sponsorblock-cat-filler"),
            Self::Preview => crate::tr!("settings-sponsorblock-cat-preview"),
        }
    }

    fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

/// Bitmask of enabled SponsorBlock categories.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Categories(u16);

impl Default for Categories {
    fn default() -> Self {
        let mut mask = 0u16;
        for c in [
            Category::MusicOfftopic,
            Category::Intro,
            Category::Outro,
            Category::Sponsor,
            Category::Selfpromo,
            Category::Interaction,
            Category::Filler,
        ] {
            mask |= c.bit();
        }
        Self(mask)
    }
}

impl Categories {
    pub fn contains(self, c: Category) -> bool {
        self.0 & c.bit() != 0
    }

    pub fn set(&mut self, c: Category, on: bool) {
        if on {
            self.0 |= c.bit();
        } else {
            self.0 &= !c.bit();
        }
    }

    pub fn to_setting(self) -> String {
        Category::ALL
            .into_iter()
            .filter(|&c| self.contains(c))
            .map(Category::api_name)
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn from_setting(s: &str) -> Self {
        let mut out = Self(0);
        for part in s.split(',') {
            if let Some(c) = Category::parse(part.trim()) {
                out.set(c, true);
            }
        }
        out
    }
}

/// Seconds into the video.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    /// Length of the cut it was marked on, in seconds; 0 when unknown.
    pub video_duration: f64,
    pub category: Category,
}

impl Segment {
    /// Whether it was marked on a cut of this length (in seconds). One marked on a
    /// longer or shorter upload of the same video would skip the wrong part.
    pub fn fits(&self, duration: f64) -> bool {
        self.video_duration <= 0.0 || (self.video_duration - duration).abs() < 3.0
    }
}

/// End timestamp (seconds) after merging contiguous/overlapping active segments starting at `first`.
pub fn merge_end(segs: &[Segment], first: Segment, categories: Categories, duration: f64, ab_start: Option<f64>) -> f64 {
    let mut end = first.end;
    loop {
        let mut extended = false;
        for s in segs {
            if categories.contains(s.category)
                && s.fits(duration)
                && !ab_start.is_some_and(|a| a >= s.start && a < s.end)
                && s.start <= end + 0.3
                && s.end > end
            {
                end = s.end;
                extended = true;
            }
        }
        if !extended {
            break;
        }
    }
    end
}

#[derive(serde::Deserialize)]
struct Video {
    #[serde(rename = "videoID")]
    video_id: String,
    segments: Vec<Raw>,
}

#[derive(serde::Deserialize)]
struct Raw {
    segment: [f64; 2],
    #[serde(rename = "actionType")]
    action: String,
    /// Length of the video the segment was marked on; 0 when unknown.
    #[serde(rename = "videoDuration", default)]
    duration: f64,
    #[serde(default)]
    category: String,
}

/// The parts of a video to skip, in order. Asked for by the first four hex digits of
/// the ID's SHA-256, as the extension does, so the server never sees which song plays.
/// Each keeps the length of the cut it was marked on: check it with [`Segment::fits`]
/// against the stream's own length, not the song row's, which can be another cut's.
pub async fn segments(http: &reqwest::Client, video_id: &str) -> anyhow::Result<Vec<Segment>> {
    let hash = Sha256::digest(video_id.as_bytes());
    let url = url::Url::parse_with_params(&format!("{API}/{:02x}{:02x}", hash[0], hash[1]), [("categories", CATEGORIES), ("actionType", "skip")])?;
    let resp = http.get(url).send().await?;
    // No video with that prefix has any.
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    let videos: Vec<Video> = resp.error_for_status()?.json().await?;
    let mut out: Vec<Segment> = videos
        .into_iter()
        .filter(|v| v.video_id == video_id)
        .flat_map(|v| v.segments)
        .filter(|s| s.action == "skip" && s.segment[1] > s.segment[0] + 0.5)
        .map(|s| Segment {
            start: s.segment[0],
            end: s.segment[1],
            video_duration: s.duration,
            category: Category::parse(&s.category).unwrap_or(Category::MusicOfftopic),
        })
        .collect();
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn categories_default_and_round_trip() {
        let def = Categories::default();
        assert!(def.contains(Category::MusicOfftopic));
        assert!(def.contains(Category::Intro));
        assert!(def.contains(Category::Outro));
        assert!(def.contains(Category::Sponsor));
        assert!(def.contains(Category::Selfpromo));
        assert!(def.contains(Category::Interaction));
        assert!(def.contains(Category::Filler));
        assert!(!def.contains(Category::Preview));

        let saved = def.to_setting();
        assert_eq!(Categories::from_setting(&saved), def);
        assert_eq!(Categories::from_setting(""), Categories(0));
        assert_eq!(Categories::from_setting("unknown, preview , intro").to_setting(), "intro,preview");
    }

    #[test]
    fn merge_end_joins_touching_and_overlapping_active_segments() {
        let seg = |start, end, category, video_duration| Segment { start, end, video_duration, category };
        let cats = Categories::default();
        let first = seg(0.0, 10.0, Category::Intro, 180.0);
        let segs = [
            first,
            seg(10.2, 20.0, Category::MusicOfftopic, 180.0),
            seg(18.0, 25.0, Category::Preview, 180.0), // disabled by default
            seg(20.1, 24.0, Category::Sponsor, 120.0), // wrong duration
            seg(20.2, 26.0, Category::Filler, 180.0),  // joins after 20.0
            seg(30.0, 35.0, Category::Outro, 180.0),   // gap > 0.3 s
        ];
        assert_eq!(merge_end(&segs, first, cats, 180.0, None), 26.0);
        // An A-B loop starting inside the third segment prevents merging through it.
        assert_eq!(merge_end(&segs, first, cats, 180.0, Some(22.0)), 20.0);
    }
}
