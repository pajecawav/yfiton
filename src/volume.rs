//! PulseAudio/PipeWire volume widget backend. Uses the glib mainloop
//! binding so all callbacks run on the GTK main loop; changes are pushed
//! to the UI through a channel.

use std::cell::RefCell;
use std::rc::Rc;

use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::introspect::{ServerInfo, SinkInfo};
use libpulse_binding::context::subscribe::{Facility, InterestMaskSet, Operation};
use libpulse_binding::context::{Context, FlagSet};
use libpulse_binding::volume::{ChannelVolumes, Volume};
use libpulse_glib_binding::Mainloop;

#[derive(Debug, Clone, PartialEq)]
pub struct VolumeState {
    pub sink_name: String,
    pub description: String,
    pub percent: u32,
    pub muted: bool,
}

pub enum VolumeEvent {
    Update(VolumeState),
}

type SharedCtx = Rc<RefCell<Context>>;

/// Shared context handle for setters (slider / mute button).
#[derive(Clone)]
pub struct PulseHandle {
    ctx: SharedCtx,
}

impl PulseHandle {
    pub fn set_percent(&self, sink: &str, percent: u32) {
        let percent = percent.clamp(0, 100);
        let norm = u64::from(Volume::NORMAL.0);
        let vol = Volume((u64::from(percent) * norm / 100) as u32);
        let mut vols = ChannelVolumes::default();
        vols.set_len(1);
        vols.set(vols.len() - 1, vol);
        let _ = self
            .ctx
            .borrow_mut()
            .introspect()
            .set_sink_volume_by_name(sink, &vols, None);
    }

    pub fn set_muted(&self, sink: &str, muted: bool) {
        let _ = self
            .ctx
            .borrow_mut()
            .introspect()
            .set_sink_mute_by_name(sink, muted, None);
    }
}

/// Connect to the PulseAudio server and start watching the default sink.
/// Returns None (and skips the widget) when no server is reachable.
pub fn init(ui: async_channel::Sender<VolumeEvent>) -> Option<PulseHandle> {
    let mainloop = Mainloop::new(None)?;
    let mut raw = Context::new(&mainloop, "yfiton")?;
    raw.connect(None, FlagSet::NOFAIL, None).ok()?;

    let ctx: SharedCtx = Rc::new(RefCell::new(raw));

    // Everything starts once the connection reaches Ready state.
    {
        let ctx_state = Rc::clone(&ctx);
        let ui_state = ui.clone();
        ctx.borrow_mut().set_state_callback(Some(Box::new(move || {
            if ctx_state.borrow().get_state() != libpulse_binding::context::State::Ready {
                return;
            }
            {
                let ctx_cb = Rc::clone(&ctx_state);
                let ui_cb = ui_state.clone();
                ctx_state.borrow_mut().set_subscribe_callback(Some(Box::new(
                    move |facility: Option<Facility>, _op: Option<Operation>, _idx: u32| {
                        if matches!(facility, Some(Facility::Server) | Some(Facility::Sink)) {
                            query(&ctx_cb, &ui_cb);
                        }
                    },
                )));
            }
            let _ = ctx_state
                .borrow_mut()
                .subscribe(InterestMaskSet::SERVER | InterestMaskSet::SINK, |_| {});
            query(&ctx_state, &ui_state);
        })));
    }

    Some(PulseHandle { ctx })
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
                    let avg = sink.volume.avg();
                    let percent =
                        (u64::from(avg.0) * 100 / u64::from(Volume::NORMAL.0)).clamp(0, 100) as u32;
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
                        percent,
                        muted: sink.mute,
                    };
                    let _ = ui.send_blocking(VolumeEvent::Update(state));
                }
            },
        );
    });
}
