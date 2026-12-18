//! Local recommendation filters: "Not interested" tracks and hidden artists.
//!
//! Marked tracks and artists are filtered out of Home, Related, Playlist suggestions,
//! and Radio / Smart Shuffle queues immediately. For signed-in accounts, "Not interested"
//! also sends the track's cached YouTube Music feedback token when available.

use std::collections::HashSet;
use std::sync::Arc;

use super::{Action, widgets};
use crate::model::{Card, Link, Target, Track};
use crate::theme::icon;

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct NotInterestedTrack {
    pub id: String,
    pub title: String,
    pub artist: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HiddenArtist {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
}

/// Immutable snapshot published to `egui::Context` temp data for song menus.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    not_interested: HashSet<String>,
    artist_ids: HashSet<String>,
    artist_names: HashSet<String>,
}

impl Snapshot {
    pub fn is_track_not_interested(&self, video_id: &str) -> bool {
        self.not_interested.contains(video_id)
    }

    pub fn is_artist_hidden(&self, artist: &Link) -> bool {
        if let Some(id) = artist.id.as_deref().filter(|id| !id.is_empty())
            && self.artist_ids.contains(id)
        {
            return true;
        }
        let n = norm(&artist.name);
        !n.is_empty() && self.artist_names.contains(&n)
    }

    pub fn has_hidden_artist(&self, track: &Track) -> bool {
        track.artists.iter().any(|a| self.is_artist_hidden(a))
    }
}

#[derive(Clone, Debug)]
pub struct Recommendations {
    pub tracks: Vec<NotInterestedTrack>,
    pub artists: Vec<HiddenArtist>,
    snapshot: Arc<Snapshot>,
}

impl Default for Recommendations {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            artists: Vec::new(),
            snapshot: Arc::new(Snapshot::default()),
        }
    }
}

impl Recommendations {
    pub fn load(tracks_json: Option<String>, artists_json: Option<String>) -> Self {
        let mut tracks: Vec<NotInterestedTrack> = tracks_json
            .as_deref()
            .and_then(|raw| {
                serde_json::from_str::<Vec<NotInterestedTrack>>(raw).ok().or_else(|| {
                    serde_json::from_str::<Vec<String>>(raw).ok().map(|ids| {
                        ids.into_iter()
                            .map(|id| NotInterestedTrack { id: id.clone(), title: id, artist: String::new() })
                            .collect()
                    })
                })
            })
            .unwrap_or_default();
        let mut seen_tracks = HashSet::new();
        tracks.retain(|t| !t.id.is_empty() && seen_tracks.insert(t.id.clone()));

        let mut artists: Vec<HiddenArtist> = artists_json
            .as_deref()
            .and_then(|raw| serde_json::from_str(raw).ok())
            .unwrap_or_default();
        let mut seen_ids = HashSet::new();
        let mut seen_names = HashSet::new();
        artists.retain(|a| {
            let n = norm(&a.name);
            let id_ok = a.id.as_deref().filter(|id| !id.is_empty()).is_none_or(|id| seen_ids.insert(id.to_owned()));
            let name_ok = n.is_empty() || seen_names.insert(n.clone());
            (!n.is_empty() || a.id.as_deref().is_some_and(|id| !id.is_empty())) && id_ok && name_ok
        });

        let mut me = Self { tracks, artists, snapshot: Arc::new(Snapshot::default()) };
        me.rebuild();
        me
    }

    pub fn tracks_json(&self) -> String {
        serde_json::to_string(&self.tracks).unwrap_or_default()
    }

    pub fn artists_json(&self) -> String {
        serde_json::to_string(&self.artists).unwrap_or_default()
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        Arc::clone(&self.snapshot)
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.artists.is_empty()
    }

    pub fn set_not_interested(&mut self, track: &Track, hide: bool) -> bool {
        let before = self.tracks.len();
        self.tracks.retain(|t| t.id != track.id);
        let mut changed = self.tracks.len() != before;
        if hide && !track.id.is_empty() {
            self.tracks.insert(
                0,
                NotInterestedTrack {
                    id: track.id.clone(),
                    title: track.title.clone(),
                    artist: track.artist_line(),
                },
            );
            changed = true;
        }
        if changed {
            self.rebuild();
        }
        changed
    }

    pub fn remove_not_interested_id(&mut self, video_id: &str) -> bool {
        let before = self.tracks.len();
        self.tracks.retain(|t| t.id != video_id);
        let changed = self.tracks.len() != before;
        if changed {
            self.rebuild();
        }
        changed
    }

    pub fn set_artist_hidden(&mut self, artist: &Link, hide: bool) -> bool {
        let target_id = artist.id.as_deref().filter(|id| !id.is_empty());
        let target_name = norm(&artist.name);
        if target_id.is_none() && target_name.is_empty() {
            return false;
        }
        let matches = |entry: &HiddenArtist| {
            let id_match = target_id.is_some() && entry.id.as_deref() == target_id;
            let name_match = !target_name.is_empty() && norm(&entry.name) == target_name;
            id_match || name_match
        };
        let before = self.artists.len();
        self.artists.retain(|entry| !matches(entry));
        let mut changed = self.artists.len() != before;
        if hide {
            self.artists.insert(
                0,
                HiddenArtist {
                    id: target_id.map(str::to_owned),
                    name: artist.name.trim().to_owned(),
                },
            );
            changed = true;
        }
        if changed {
            self.rebuild();
        }
        changed
    }

    pub fn remove_artist_at(&mut self, index: usize) {
        if index < self.artists.len() {
            self.artists.remove(index);
            self.rebuild();
        }
    }

    pub fn clear_all(&mut self) {
        if !self.is_empty() {
            self.tracks.clear();
            self.artists.clear();
            self.rebuild();
        }
    }

    pub fn hides_track(&self, track: &Track) -> bool {
        self.snapshot.is_track_not_interested(&track.id) || self.snapshot.has_hidden_artist(track)
    }

    pub fn hides_card(&self, card: &Card) -> bool {
        match &card.target {
            Target::Song(t) => self.hides_track(t),
            Target::Artist(id) => {
                self.snapshot.artist_ids.contains(id) || {
                    let n = norm(&card.title);
                    !n.is_empty() && self.snapshot.artist_names.contains(&n)
                }
            }
            Target::Album(_) | Target::Playlist(_) => card.links.iter().any(|l| self.snapshot.is_artist_hidden(l)),
        }
    }

    pub fn filter_tracks(&self, mut tracks: Vec<Track>) -> Vec<Track> {
        tracks.retain(|t| !self.hides_track(t));
        tracks
    }

    fn rebuild(&mut self) {
        let not_interested = self.tracks.iter().map(|t| t.id.clone()).collect();
        let artist_ids = self.artists.iter().filter_map(|a| a.id.clone()).collect();
        let artist_names = self
            .artists
            .iter()
            .map(|a| norm(&a.name))
            .filter(|n| !n.is_empty())
            .collect();
        self.snapshot = Arc::new(Snapshot { not_interested, artist_ids, artist_names });
    }
}

fn norm(name: &str) -> String {
    name.trim().to_lowercase()
}

fn ctx_id() -> egui::Id {
    egui::Id::unique("rec-filters")
}

pub fn publish(ctx: &egui::Context, snap: Arc<Snapshot>) {
    ctx.data_mut(|d| d.insert_temp(ctx_id(), snap));
}

pub fn from_ctx(ctx: &egui::Context) -> Option<Arc<Snapshot>> {
    ctx.data(|d| d.get_temp::<Arc<Snapshot>>(ctx_id()))
}

fn unique_artists(track: &Track) -> Vec<Link> {
    let mut out = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut seen_names = HashSet::new();
    for artist in &track.artists {
        let name = artist.name.trim();
        if name.is_empty() && artist.id.as_deref().is_none_or(str::is_empty) {
            continue;
        }
        let id_new = artist.id.as_deref().filter(|id| !id.is_empty()).is_none_or(|id| seen_ids.insert(id.to_owned()));
        let n = norm(name);
        let name_new = n.is_empty() || seen_names.insert(n);
        if id_new && name_new {
            out.push(Link { name: name.to_owned(), id: artist.id.clone() });
        }
    }
    out
}

/// Renders the recommendation menu entries ("Not interested" and "Hide recommendations with this artist")
/// inside a track's three-dots or right-click menu.
pub fn menu_items(ui: &mut egui::Ui, t: &Track, acts: &mut Vec<Action>) {
    let snap = from_ctx(ui.ctx());
    let not_interested = snap.as_deref().is_some_and(|s| s.is_track_not_interested(&t.id));
    let label = if not_interested {
        crate::tr!("ui-undo-not-interested")
    } else {
        crate::tr!("ui-not-interested")
    };
    if widgets::menu_action(ui, Some(icon::X), label) {
        acts.push(Action::NotInterested(t.clone(), !not_interested));
    }

    let artists = unique_artists(t);
    match artists.as_slice() {
        [] => {}
        [artist] => {
            let hidden = snap.as_deref().is_some_and(|s| s.is_artist_hidden(artist));
            let label = if hidden {
                crate::tr!("ui-show-artist-recs")
            } else {
                crate::tr!("ui-hide-artist-recs")
            };
            if widgets::menu_action(ui, Some(icon::USER), label) {
                acts.push(Action::HideArtistRecs(artist.clone(), !hidden));
            }
        }
        many => {
            artist_submenu(ui, icon::USERS, crate::tr!("ui-hide-artist-recs"), |ui| {
                widgets::menu_body(ui, 220.0);
                let mut unhidden = Vec::new();
                for artist in many {
                    let hidden = snap.as_deref().is_some_and(|s| s.is_artist_hidden(artist));
                    if !hidden {
                        unhidden.push(artist);
                    }
                    if widgets::menu_choice(ui, &artist.name, hidden) {
                        acts.push(Action::HideArtistRecs(artist.clone(), !hidden));
                    }
                }
                if !unhidden.is_empty() {
                    widgets::menu_divider(ui);
                    if widgets::menu_action(ui, Some(icon::USERS), crate::tr!("ui-hide-all-artists-recs")) {
                        for artist in unhidden {
                            acts.push(Action::HideArtistRecs(artist.clone(), true));
                        }
                    }
                }
            });
        }
    }
}

fn artist_submenu(ui: &mut egui::Ui, glyph: char, label: &str, contents: impl FnOnce(&mut egui::Ui)) {
    use egui::containers::menu::SubMenu;
    let m = crate::preset::active().app.menu_look;
    let text = ui.painter().layout_no_wrap(label.to_owned(), crate::theme::regular(14.0), crate::theme::text());
    let need = text.size().x + if m.icon_right { 52.0 } else { 56.0 } + 22.0;
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width().max(need), m.row_px.max(26.0)), egui::Sense::click());
    let response = widgets::named(response, label).on_hover_cursor(egui::CursorIcon::PointingHand);
    let sub_id = SubMenu::id_from_widget_id(response.id);
    let open = egui::containers::menu::MenuState::from_ui(ui, |state, _| state.open_item == Some(sub_id));
    let lit = response.hovered() || open;
    if lit {
        ui.painter().rect_filled(rect, crate::theme::menu_row_radius(), crate::theme::glass(m.hover));
    }
    let color = if lit { crate::theme::text() } else { crate::theme::text_dim() };
    let (icon_x, text_x) = if m.icon_right { (rect.right() - 19.0, rect.left() + 12.0) } else { (rect.left() + 19.0, rect.left() + 40.0) };
    widgets::icon_at(ui, egui::pos2(icon_x, rect.center().y), glyph, 16.0, color);
    ui.painter().galley(egui::pos2(text_x, rect.center().y - text.size().y / 2.0), text, crate::theme::text());
    widgets::icon_at(ui, egui::pos2(rect.right() - 18.0, rect.center().y), icon::CHEVRON_RIGHT, 14.0, color);
    SubMenu::new().show(ui, &response, contents);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, title: &str, artists: Vec<(&str, Option<&str>)>) -> Track {
        Track {
            id: id.to_owned(),
            title: title.to_owned(),
            artists: artists
                .into_iter()
                .map(|(name, id)| Link { name: name.to_owned(), id: id.map(str::to_owned) })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn not_interested_round_trip_and_filtering() {
        let mut recs = Recommendations::default();
        let t1 = track("v1", "Song One", vec![("Artist A", Some("UCa"))]);
        let t2 = track("v2", "Song Two", vec![("Artist B", Some("UCb"))]);

        assert!(recs.set_not_interested(&t1, true));
        assert!(!recs.hides_track(&t2));
        assert!(recs.hides_track(&t1));

        let loaded = Recommendations::load(Some(recs.tracks_json()), Some(recs.artists_json()));
        assert!(loaded.hides_track(&t1));
        assert!(!loaded.hides_track(&t2));
        assert_eq!(loaded.tracks[0].artist, "Artist A");

        let filtered = loaded.filter_tracks(vec![t1.clone(), t2.clone()]);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, "v2");

        assert!(recs.remove_not_interested_id("v1"));
        assert!(!recs.hides_track(&t1));
    }

    #[test]
    fn artist_hiding_matches_by_id_and_case_insensitive_name() {
        let mut recs = Recommendations::default();
        let artist = Link { name: "Daft Punk".into(), id: Some("UCdaft".into()) };
        assert!(recs.set_artist_hidden(&artist, true));

        let by_id = track("v1", "One More Time", vec![("Other Name", Some("UCdaft"))]);
        let by_name_no_id = track("v2", "Around the World", vec![("daft punk", None)]);
        let other = track("v3", "Unrelated", vec![("Justice", Some("UCjustice"))]);

        assert!(recs.hides_track(&by_id));
        assert!(recs.hides_track(&by_name_no_id));
        assert!(!recs.hides_track(&other));

        let artist_card = Card {
            title: "Daft Punk".into(),
            subtitle: String::new(),
            thumbs: vec![],
            target: Target::Artist("UCdaft".into()),
            round: true,
            links: vec![],
            album: None,
        };
        let album_card = Card {
            title: "Discovery".into(),
            subtitle: "Daft Punk".into(),
            thumbs: vec![],
            target: Target::Album("MPRE1".into()),
            round: false,
            links: vec![Link { name: "Daft Punk".into(), id: None }],
            album: None,
        };
        assert!(recs.hides_card(&artist_card));
        assert!(recs.hides_card(&album_card));

        assert!(recs.set_artist_hidden(&Link { name: "daft punk".into(), id: None }, false));
        assert!(!recs.hides_track(&by_id));
        assert!(!recs.hides_card(&album_card));
    }

    #[test]
    fn context_snapshot_reflects_published_filters() {
        let ctx = egui::Context::default();
        assert!(from_ctx(&ctx).is_none());

        let mut recs = Recommendations::default();
        let t = track("v9", "Track 9", vec![("Nine", Some("UC9"))]);
        recs.set_not_interested(&t, true);
        recs.set_artist_hidden(&Link { name: "Nine".into(), id: Some("UC9".into()) }, true);
        publish(&ctx, recs.snapshot());

        let snap = from_ctx(&ctx).unwrap();
        assert!(snap.is_track_not_interested("v9"));
        assert!(snap.is_artist_hidden(&Link { name: "nine".into(), id: None }));
    }
}
