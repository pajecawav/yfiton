use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::{glib, pango, prelude::*};
use gtk4 as gtk;

use crate::mpris::{self, PlayerInfo};
use crate::notification_window::icon_button;

pub struct MediaWidget {
    pub root: gtk::Box,
    art: gtk::Image,
    art_path: RefCell<Option<String>>,
    source: gtk::Label,
    title: gtk::Label,
    artist: gtk::Label,
    picker: gtk::MenuButton,
    previous: gtk::Button,
    play: gtk::Button,
    next: gtk::Button,
    timeline: gtk::Box,
    elapsed: gtk::Label,
    scale: gtk::Scale,
    duration: gtk::Label,
    players: RefCell<Vec<PlayerInfo>>,
    manual_player: RefCell<Option<String>>,
    active: RefCell<Option<PlayerInfo>>,
    pending_seek: RefCell<Option<glib::SourceId>>,
    defer_progress_until: Cell<Option<Instant>>,
    progress_tick: RefCell<Option<glib::SourceId>>,
}

impl MediaWidget {
    pub fn new() -> Rc<Self> {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.add_css_class("widget-mpris-player");
        root.set_visible(false);

        let source = media_label("media-source");
        source.set_hexpand(true);
        let picker = gtk::MenuButton::new();
        picker.set_icon_name("pan-down-symbolic");
        picker.add_css_class("media-picker");
        picker.set_tooltip_text(Some("Choose media player"));
        picker.update_property(&[gtk::accessible::Property::Label("Choose media player")]);
        let popup = gtk::Popover::new();
        popup.add_css_class("media-picker-menu");
        picker.set_popover(Some(&popup));

        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        heading.append(&source);
        heading.append(&picker);
        root.append(&heading);

        let art = gtk::Image::from_icon_name("audio-x-generic-symbolic");
        art.set_pixel_size(36);
        art.add_css_class("widget-mpris-album-art");
        let title = media_label("media-title");
        let artist = media_label("media-subtitle");
        let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);
        labels.set_hexpand(true);
        labels.set_valign(gtk::Align::Center);
        labels.append(&title);
        labels.append(&artist);
        let previous = icon_button("media-skip-backward-symbolic", "Previous track");
        let play = icon_button("media-playback-start-symbolic", "Play");
        let next = icon_button("media-skip-forward-symbolic", "Next track");

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        row.append(&art);
        row.append(&labels);
        row.append(&previous);
        row.append(&play);
        row.append(&next);
        root.append(&row);

        let timeline = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        timeline.add_css_class("media-timeline");
        let elapsed = gtk::Label::new(None);
        let duration = gtk::Label::new(None);
        let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 1.0);
        scale.set_hexpand(true);
        scale.update_property(&[gtk::accessible::Property::Label("Playback position")]);
        timeline.append(&elapsed);
        timeline.append(&scale);
        timeline.append(&duration);
        root.append(&timeline);

        let widget = Rc::new(Self {
            root,
            art,
            source,
            title,
            artist,
            picker,
            previous,
            play,
            next,
            timeline,
            elapsed,
            scale,
            duration,
            art_path: RefCell::default(),
            players: RefCell::default(),
            manual_player: RefCell::default(),
            active: RefCell::default(),
            pending_seek: RefCell::default(),
            defer_progress_until: Cell::new(None),
            progress_tick: RefCell::default(),
        });

        for (button, method) in [
            (&widget.previous, "Previous"),
            (&widget.play, "PlayPause"),
            (&widget.next, "Next"),
        ] {
            let widget = Rc::downgrade(&widget);
            button.connect_clicked(move |_| {
                if let Some(widget) = widget.upgrade()
                    && let Some(player) = widget.active.borrow().as_ref()
                {
                    let method = if method == "PlayPause" {
                        if player.playing { "Pause" } else { "Play" }
                    } else {
                        method
                    };
                    mpris::player_command(&player.bus, method);
                }
            });
        }

        popup.connect_show({
            let widget = Rc::downgrade(&widget);
            move |popup| {
                if let Some(widget) = widget.upgrade() {
                    widget.build_player_menu(popup);
                }
            }
        });
        widget.scale.connect_change_value({
            let widget = Rc::downgrade(&widget);
            move |_, _, seconds| {
                if let Some(widget) = widget.upgrade() {
                    widget.seek_after_drag(seconds);
                }
                glib::Propagation::Proceed
            }
        });
        widget.root.connect_map({
            let widget = Rc::downgrade(&widget);
            move |_| {
                if let Some(widget) = widget.upgrade() {
                    widget.refresh_position();
                    let weak = Rc::downgrade(&widget);
                    *widget.progress_tick.borrow_mut() = Some(glib::timeout_add_local(
                        Duration::from_millis(250),
                        move || {
                            let Some(widget) = weak.upgrade() else {
                                return glib::ControlFlow::Break;
                            };
                            widget.refresh_position();
                            glib::ControlFlow::Continue
                        },
                    ));
                }
            }
        });
        widget.root.connect_unmap({
            let widget = Rc::downgrade(&widget);
            move |_| {
                if let Some(widget) = widget.upgrade()
                    && let Some(tick) = widget.progress_tick.borrow_mut().take()
                {
                    tick.remove();
                }
            }
        });
        widget
    }

    pub fn update_players(&self, players: &[PlayerInfo]) {
        *self.players.borrow_mut() = players.to_vec();
        self.render();
    }

    fn render(&self) {
        let players = self.players.borrow();
        let mut manual = self.manual_player.borrow_mut();
        let preferred = manual
            .as_ref()
            .and_then(|bus| players.iter().find(|p| &p.bus == bus));
        if preferred.is_none() {
            *manual = None;
        }
        // Keep the current player when several are playing, but follow a
        // newly playing source if the current one is idle and not pinned.
        let current = self
            .active
            .borrow()
            .as_ref()
            .and_then(|active| players.iter().find(|candidate| candidate.bus == active.bus));
        let player = preferred
            .or(current.filter(|p| p.playing))
            .or_else(|| players.iter().find(|p| p.playing))
            .or(current)
            .or_else(|| players.first());

        let current_track = self
            .active
            .borrow()
            .as_ref()
            .and_then(track_key)
            .map(|(bus, track)| (bus.to_owned(), track.to_owned()));
        if current_track
            .as_ref()
            .map(|(bus, track)| (bus.as_str(), track.as_str()))
            != player.and_then(track_key)
        {
            if let Some(seek) = self.pending_seek.borrow_mut().take() {
                seek.remove();
            }
            self.defer_progress_until.set(None);
        }
        *self.active.borrow_mut() = player.cloned();
        self.root.set_visible(player.is_some());
        let Some(player) = player else { return };
        self.picker.set_visible(players.len() > 1);
        self.source.set_text(&player.identity);
        self.title.set_text(if player.title.is_empty() {
            "No track"
        } else {
            &player.title
        });
        self.artist.set_text(&player.artist);
        self.artist.set_visible(!player.artist.is_empty());
        if *self.art_path.borrow() != player.art_path {
            let texture = player.art_path.as_ref().and_then(|path| {
                gtk::gdk::Texture::from_file(&gtk::gio::File::for_path(path)).ok()
            });
            self.art.set_paintable(texture.as_ref());
            if texture.is_none() {
                self.art.set_icon_name(Some("audio-x-generic-symbolic"));
            }
            *self.art_path.borrow_mut() = player.art_path.clone();
        }
        self.previous.set_sensitive(player.can_prev);
        self.next.set_sensitive(player.can_next);
        self.play.set_sensitive(player.can_play_pause);
        let (icon, label) = if player.playing {
            ("media-playback-pause-symbolic", "Pause")
        } else {
            ("media-playback-start-symbolic", "Play")
        };
        self.play.set_icon_name(icon);
        self.play.set_tooltip_text(Some(label));
        self.play
            .update_property(&[gtk::accessible::Property::Label(label)]);
        self.timeline.set_visible(player.playback.is_some());
        if let Some(playback) = &player.playback {
            self.scale
                .set_range(0.0, playback.duration_us as f64 / 1_000_000.0);
            self.duration.set_text(&clock_label(playback.duration_us));
            self.refresh_position();
        }
    }

    fn build_player_menu(self: &Rc<Self>, popup: &gtk::Popover) {
        let choices = gtk::Box::new(gtk::Orientation::Vertical, 3);
        let follow = self.manual_player.borrow().is_none();
        let picked = self.active.borrow().as_ref().map(|p| p.bus.clone());
        let players = self.players.borrow();
        let options =
            std::iter::once(("Follow playback", None, follow)).chain(players.iter().map(|p| {
                (
                    &*p.identity,
                    Some(p.bus.clone()),
                    !follow && picked.as_ref() == Some(&p.bus),
                )
            }));
        for (name, bus, selected) in options {
            let button = gtk::Button::new();
            let label = media_label("media-picker-label");
            label.set_max_width_chars(28);
            label.set_text(name);
            button.set_child(Some(&label));
            button.set_tooltip_text(Some(name));
            if selected {
                button.add_css_class("selected");
            }
            button.connect_clicked({
                let widget = Rc::downgrade(self);
                let popup = popup.downgrade();
                move |_| {
                    if let Some(widget) = widget.upgrade() {
                        *widget.manual_player.borrow_mut() = bus.clone();
                        widget.render();
                    }
                    if let Some(popup) = popup.upgrade() {
                        popup.popdown();
                    }
                }
            });
            choices.append(&button);
        }
        popup.set_child(Some(&choices));
    }

    fn refresh_position(&self) {
        if self.pending_seek.borrow().is_some()
            || self
                .defer_progress_until
                .get()
                .is_some_and(|until| until > Instant::now())
        {
            return;
        }
        if let Some(playback) = self
            .active
            .borrow()
            .as_ref()
            .and_then(|player| player.playback.as_ref())
        {
            let position = playback.position_us();
            self.scale.set_value(position as f64 / 1_000_000.0);
            self.elapsed.set_text(&clock_label(position));
        }
    }

    fn seek_after_drag(self: &Rc<Self>, seconds: f64) {
        let active = self.active.borrow();
        let Some(player) = active.as_ref() else {
            return;
        };
        let Some(playback) = &player.playback else {
            return;
        };
        let position = ((seconds * 1_000_000.0) as i64).clamp(0, playback.duration_us);
        let bus = player.bus.clone();
        let track = playback.track.clone();
        self.elapsed.set_text(&clock_label(position));
        if let Some(seek) = self.pending_seek.borrow_mut().take() {
            seek.remove();
        }
        let widget = Rc::downgrade(self);
        *self.pending_seek.borrow_mut() = Some(glib::timeout_add_local_once(
            Duration::from_millis(150),
            move || {
                if let Some(widget) = widget.upgrade() {
                    widget.pending_seek.borrow_mut().take();
                    widget
                        .defer_progress_until
                        .set(Some(Instant::now() + Duration::from_millis(350)));
                    mpris::seek(bus, track, position);
                }
            },
        ));
    }
}

fn track_key(player: &PlayerInfo) -> Option<(&str, &str)> {
    Some((
        player.bus.as_str(),
        player.playback.as_ref()?.track.as_str(),
    ))
}

fn media_label(class: &str) -> gtk::Label {
    let label = gtk::Label::new(None);
    label.set_xalign(0.0);
    label.set_ellipsize(pango::EllipsizeMode::End);
    label.add_css_class(class);
    label
}

fn clock_label(us: i64) -> String {
    let seconds = us / 1_000_000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
