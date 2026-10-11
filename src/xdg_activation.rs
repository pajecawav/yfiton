//! xdg-activation-v1 support, porting the fork's patch: activation tokens
//! are blessed with the user input serial so that clicking a notification
//! lets the client focus its window.
//!
//! The connection shares GTK's wl_display (foreign display). There is no
//! permanent event loop integration: token requests do a blocking roundtrip
//! on the main thread, which first drains pending input events (so the
//! serial is fresh) and then waits for the compositor's `done` answer.
//! This mirrors the synchronous nature of a click handler.

use gtk4::glib::object::Cast;

use wayland_client::protocol::wl_pointer::{self, Event as PointerEvent};
use wayland_client::protocol::wl_registry::{self, Event as RegistryEvent};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_token_v1::{
    Event as TokenEvent, XdgActivationTokenV1,
};
use wayland_protocols::xdg::activation::v1::client::xdg_activation_v1::XdgActivationV1;

#[derive(Default)]
pub struct ActivationState {
    activation: Option<XdgActivationV1>,
    seat: Option<WlSeat>,
    /// Serial of the latest user input event seen on the seat.
    last_serial: u32,
    /// Token string captured from the last `done` event.
    token_result: Option<String>,
    /// Proxy id of the token we are currently waiting for.
    awaited: Option<wayland_client::backend::ObjectId>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for ActivationState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: RegistryEvent,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let RegistryEvent::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "xdg_activation_v1" if version > 0 => {
                    state.activation =
                        Some(registry.bind::<XdgActivationV1, _, _>(name, 1, qh, ()));
                }
                "wl_seat" if version > 0 => {
                    let seat = registry.bind::<WlSeat, _, _>(name, 1, qh, ());
                    // Track input serials through the pointer: a button
                    // press is what blesses a token (fork patch parity).
                    seat.get_pointer(qh, ());
                    state.seat = Some(seat);
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<WlSeat, ()> for ActivationState {
    fn event(
        _: &mut Self,
        _: &WlSeat,
        _: <WlSeat as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for ActivationState {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: PointerEvent,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let PointerEvent::Button { serial, .. } | PointerEvent::Enter { serial, .. } = event {
            state.last_serial = serial;
        }
    }
}

impl Dispatch<XdgActivationV1, ()> for ActivationState {
    fn event(
        _: &mut Self,
        _: &XdgActivationV1,
        _: <XdgActivationV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<XdgActivationTokenV1, ()> for ActivationState {
    fn event(
        state: &mut Self,
        token: &XdgActivationTokenV1,
        event: TokenEvent,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if state.awaited == Some(token.id())
            && let TokenEvent::Done { token: token_str } = event
        {
            state.token_result = Some(token_str);
        }
        token.destroy();
    }
}

pub struct XdgActivation {
    conn: Connection,
    queue: std::cell::RefCell<wayland_client::EventQueue<ActivationState>>,
    qh: QueueHandle<ActivationState>,
    state: std::cell::RefCell<ActivationState>,
}

impl XdgActivation {
    /// Attach to GTK's Wayland display. Returns None on non-Wayland backends
    /// or when the compositor lacks xdg-activation-v1.
    pub fn attach(display: &gtk4::gdk::Display) -> Option<std::rc::Rc<Self>> {
        // Separate connection to the same compositor as GTK: our own
        // globals, own seat and pointer events. Serials are per-connection
        // and only need to match the token request, which they do.
        display.downcast_ref::<gdk4_wayland::WaylandDisplay>()?;
        let conn = Connection::connect_to_env().ok()?;

        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        let mut state = ActivationState::default();
        conn.display().get_registry(&qh, ());
        queue.roundtrip(&mut state).ok()?;
        state.activation.as_ref()?;

        Some(std::rc::Rc::new(Self {
            conn,
            queue: std::cell::RefCell::new(queue),
            qh,
            state: std::cell::RefCell::new(state),
        }))
    }

    /// Request an activation token blessed with the latest user input
    /// serial. Blocking (two roundtrips); safe from a click handler on the
    /// main thread.
    pub fn request_token(&self) -> Option<String> {
        // 1) drain pending input events so the serial is up to date
        self.roundtrip();

        {
            let mut state = self.state.borrow_mut();
            let activation = state.activation.clone()?;
            let t = activation.get_activation_token(&self.qh, ());
            if state.last_serial > 0
                && let Some(seat) = state.seat.clone()
            {
                t.set_serial(state.last_serial, &seat);
            }
            t.commit();
            state.token_result = None;
            state.awaited = Some(t.id());
            t
        };

        // 2) wait for the compositor's done event
        self.roundtrip();

        let mut state = self.state.borrow_mut();
        state.awaited = None;
        state.token_result.take()
    }

    fn roundtrip(&self) {
        let mut queue = self.queue.borrow_mut();
        let mut state = self.state.borrow_mut();
        let _ = queue.roundtrip(&mut state);
        let _ = self.conn.flush();
    }
}
