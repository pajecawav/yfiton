//! PulseAudio/PipeWire volume widget backend. Uses the glib mainloop
//! binding so all callbacks run on the GTK main loop; changes are pushed
//! to the UI through a channel.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::introspect::{ServerInfo, SinkInfo, SinkInputInfo};
use libpulse_binding::context::subscribe::{Facility, InterestMaskSet, Operation};
use libpulse_binding::context::{Context, FlagSet, State};
use libpulse_binding::proplist::properties::{APPLICATION_ID, APPLICATION_NAME, MEDIA_NAME};
use libpulse_binding::volume::{ChannelVolumes, Volume};
use libpulse_glib_binding::Mainloop;

#[derive(Debug, Clone, PartialEq)]
pub struct VolumeState {
    pub sink_name: String,
    pub description: String,
    pub percent: u32,
    pub muted: bool,
    channels: ChannelVolumes,
}

pub enum VolumeEvent {
    Update(VolumeState),
    Applications(Vec<AppVolume>),
}

#[derive(Clone)]
struct PlaybackStream {
    index: u32,
    volume: Option<ChannelVolumes>,
    writable: bool,
    muted: bool,
}

#[derive(Clone)]
pub struct AppVolume {
    pub key: String,
    pub name: String,
    streams: Vec<PlaybackStream>,
}

impl AppVolume {
    pub fn muted(&self) -> bool {
        self.streams.iter().all(|stream| stream.muted)
    }

    pub fn volume_writable(&self) -> bool {
        self.streams.iter().any(|stream| stream.writable)
    }

    pub fn percent(&self) -> Option<u32> {
        let writable = self.volume_writable();
        self.streams
            .iter()
            .filter(|stream| !writable || stream.writable)
            .filter_map(|stream| stream.volume.map(|channels| volume_percent(channels.max())))
            .max()
    }
}

type SharedCtx = Rc<RefCell<Context>>;

/// Shared context handle for setters (slider / mute button).
#[derive(Clone)]
pub struct PulseHandle {
    ctx: SharedCtx,
    _mainloop: Rc<Mainloop>,
}

impl PulseHandle {
    pub fn set_percent(&self, state: &VolumeState, percent: u32) {
        let mut channels = state.channels;
        if channels.is_valid() && channels.scale(volume_at_percent(percent)).is_some() {
            let _ = self.ctx.borrow_mut().introspect().set_sink_volume_by_name(
                &state.sink_name,
                &channels,
                None,
            );
        }
    }

    pub fn set_muted(&self, sink: &str, muted: bool) {
        let _ = self
            .ctx
            .borrow_mut()
            .introspect()
            .set_sink_mute_by_name(sink, muted, None);
    }

    pub fn set_app_percent(&self, app: &AppVolume, percent: u32) {
        let mut introspect = self.ctx.borrow().introspect();
        let volume = volume_at_percent(percent);
        for stream in &app.streams {
            if let Some(mut channels) = stream.volume
                && stream.writable
                && channels.scale(volume).is_some()
            {
                let _ = introspect.set_sink_input_volume(stream.index, &channels, None);
            }
        }
    }

    pub fn set_app_muted(&self, app: &AppVolume, muted: bool) {
        let mut introspect = self.ctx.borrow().introspect();
        for stream in &app.streams {
            let _ = introspect.set_sink_input_mute(stream.index, muted, None);
        }
    }
}

fn volume_at_percent(percent: u32) -> Volume {
    Volume((u64::from(percent.min(100)) * u64::from(Volume::NORMAL.0) / 100) as u32)
}

fn volume_percent(volume: Volume) -> u32 {
    let normal = u64::from(Volume::NORMAL.0);
    ((u64::from(volume.0) * 100 + normal / 2) / normal).min(100) as u32
}

/// Connect to the PulseAudio server and start watching the default sink.
/// Returns None (and skips the widget) when no server is reachable.
pub fn init(ui: async_channel::Sender<VolumeEvent>) -> Option<PulseHandle> {
    let mainloop = Rc::new(Mainloop::new(None)?);
    let mut raw = Context::new(mainloop.as_ref(), "yfiton")?;
    raw.connect(None, FlagSet::NOFAIL, None).ok()?;

    let ctx: SharedCtx = Rc::new(RefCell::new(raw));

    // Everything starts once the connection reaches Ready state.
    {
        let ctx_state = Rc::downgrade(&ctx);
        let ui_state = ui.clone();
        ctx.borrow_mut().set_state_callback(Some(Box::new(move || {
            let Some(ctx_state) = ctx_state.upgrade() else {
                return;
            };
            let state = ctx_state.borrow().get_state();
            if matches!(state, State::Failed | State::Terminated) {
                let _ = ui_state.send_blocking(VolumeEvent::Applications(Vec::new()));
            }
            if state != State::Ready {
                return;
            }
            {
                let ctx_cb = Rc::downgrade(&ctx_state);
                let ui_cb = ui_state.clone();
                ctx_state.borrow_mut().set_subscribe_callback(Some(Box::new(
                    move |facility: Option<Facility>, _op: Option<Operation>, _idx: u32| {
                        let Some(ctx_cb) = ctx_cb.upgrade() else {
                            return;
                        };
                        match facility {
                            Some(Facility::Server | Facility::Sink) => query(&ctx_cb, &ui_cb),
                            Some(Facility::SinkInput) => query_applications(&ctx_cb, &ui_cb),
                            _ => {}
                        }
                    },
                )));
            }
            let _ = ctx_state.borrow_mut().subscribe(
                InterestMaskSet::SERVER | InterestMaskSet::SINK | InterestMaskSet::SINK_INPUT,
                |_| {},
            );
            query(&ctx_state, &ui_state);
            query_applications(&ctx_state, &ui_state);
        })));
    }

    Some(PulseHandle {
        ctx,
        _mainloop: mainloop,
    })
}

fn query_applications(ctx: &SharedCtx, ui: &async_channel::Sender<VolumeEvent>) {
    let ui = ui.clone();
    let mut apps = BTreeMap::new();
    let _ = ctx.borrow().introspect().get_sink_input_info_list(
        move |result: ListResult<&SinkInputInfo<'_>>| match result {
            ListResult::Item(stream) => {
                let app_name = stream.proplist.get_str(APPLICATION_NAME);
                let key = stream
                    .proplist
                    .get_str(APPLICATION_ID)
                    .map(|id| format!("id:{id}"))
                    .or_else(|| app_name.as_ref().map(|name| format!("name:{name}")))
                    .unwrap_or_else(|| format!("stream:{}", stream.index));
                let app = apps.entry(key.clone()).or_insert_with(|| AppVolume {
                    key,
                    name: app_name
                        .or_else(|| stream.proplist.get_str(MEDIA_NAME))
                        .or_else(|| stream.name.as_deref().map(str::to_owned))
                        .unwrap_or_else(|| "Playback stream".into()),
                    streams: Vec::new(),
                });
                let has_volume = stream.has_volume && stream.volume.is_valid();
                app.streams.push(PlaybackStream {
                    index: stream.index,
                    volume: has_volume.then_some(stream.volume),
                    writable: has_volume && stream.volume_writable,
                    muted: stream.mute,
                });
            }
            ListResult::End => {
                let mut apps: Vec<_> = std::mem::take(&mut apps).into_values().collect();
                apps.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.key.cmp(&b.key)));
                let _ = ui.send_blocking(VolumeEvent::Applications(apps));
            }
            ListResult::Error => {}
        },
    );
}

fn query(ctx: &SharedCtx, ui: &async_channel::Sender<VolumeEvent>) {
    let ctx = Rc::clone(ctx);
    let ui = ui.clone();
    let introspect = ctx.borrow().introspect();
    let _ = introspect.get_server_info(move |info: &ServerInfo<'_>| {
        let Some(default_sink) = info.default_sink_name.clone() else {
            return;
        };
        let ui = ui.clone();
        let _ = ctx.borrow().introspect().get_sink_info_by_name(
            &default_sink,
            move |sink: ListResult<&SinkInfo<'_>>| {
                if let ListResult::Item(sink) = sink {
                    let state = VolumeState {
                        sink_name: sink
                            .name
                            .as_ref()
                            .map(|n| n.to_string())
                            .unwrap_or_default(),
                        description: sink
                            .description
                            .as_ref()
                            .map(|d| d.to_string())
                            .unwrap_or_default(),
                        percent: volume_percent(sink.volume.max()),
                        muted: sink.mute,
                        channels: sink.volume,
                    };
                    let _ = ui.send_blocking(VolumeEvent::Update(state));
                }
            },
        );
    });
}
