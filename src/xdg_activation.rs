//! Track input on GTK's Wayland connection so the compositor can verify
//! the seat, serial and surface behind a notification action.

use std::cell::RefCell;
use std::rc::Rc;

use gdk4_wayland::prelude::*;
use gtk4::prelude::*;
use wayland_client::protocol::{
    wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_surface, wl_touch,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::activation::v1::client::{
    xdg_activation_token_v1 as token, xdg_activation_v1 as activation,
};

#[derive(Default)]
struct State {
    activation: Option<activation::XdgActivationV1>,
    last_press: Option<(wl_surface::WlSurface, wl_seat::WlSeat, u32)>,
    token: Option<String>,
}

#[derive(Default)]
struct SeatDevices {
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    touch: Option<wl_touch::WlTouch>,
}

struct Input {
    seat: wl_seat::WlSeat,
    surface: Option<wl_surface::WlSurface>,
}

impl Input {
    fn new(seat: &wl_seat::WlSeat) -> Self {
        Self {
            seat: seat.clone(),
            surface: None,
        }
    }

    fn press(&self, state: &mut State, serial: u32) {
        if let Some(surface) = &self.surface {
            state.last_press = Some((surface.clone(), self.seat.clone(), serial));
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "xdg_activation_v1" => state.activation = Some(registry.bind(name, 1, queue, ())),
                "wl_seat" => {
                    registry.bind::<wl_seat::WlSeat, _, _>(
                        name,
                        version.min(5),
                        queue,
                        std::sync::Mutex::new(SeatDevices::default()),
                    );
                }
                _ => {}
            }
        }
    }
}

// Wayland object data is shared by the client backend. The only reader and
// writer of this data is our event queue, dispatched on the GTK thread.
type Devices = std::sync::Mutex<SeatDevices>;
type InputData = std::sync::Mutex<Input>;

impl Dispatch<wl_seat::WlSeat, Devices> for State {
    fn event(
        _: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        data: &Devices,
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        else {
            return;
        };
        let mut devices = data.lock().unwrap();
        macro_rules! update_device {
            ($field:ident, $cap:ident, $get:ident) => {
                if caps.contains(wl_seat::Capability::$cap) {
                    devices
                        .$field
                        .get_or_insert_with(|| seat.$get(queue, InputData::new(Input::new(seat))));
                } else if let Some(device) = devices.$field.take()
                    && device.version() >= 3
                {
                    device.release();
                }
            };
        }
        update_device!(pointer, Pointer, get_pointer);
        update_device!(keyboard, Keyboard, get_keyboard);
        update_device!(touch, Touch, get_touch);
    }
}

impl Dispatch<wl_pointer::WlPointer, InputData> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        data: &InputData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut input = data.lock().unwrap();
        match event {
            wl_pointer::Event::Enter { surface, .. } => input.surface = Some(surface),
            wl_pointer::Event::Leave { .. } => input.surface = None,
            wl_pointer::Event::Button {
                serial,
                state: WEnum::Value(wl_pointer::ButtonState::Pressed),
                ..
            } => {
                input.press(state, serial);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, InputData> for State {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        data: &InputData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let mut input = data.lock().unwrap();
        match event {
            wl_keyboard::Event::Enter { surface, .. } => input.surface = Some(surface),
            wl_keyboard::Event::Leave { .. } => input.surface = None,
            wl_keyboard::Event::Key {
                serial,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => {
                input.press(state, serial);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_touch::WlTouch, InputData> for State {
    fn event(
        state: &mut Self,
        _: &wl_touch::WlTouch,
        event: wl_touch::Event,
        data: &InputData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_touch::Event::Down {
            surface, serial, ..
        } = event
        {
            state.last_press = Some((surface, data.lock().unwrap().seat.clone(), serial));
        }
    }
}

wayland_client::delegate_noop!(State: ignore activation::XdgActivationV1);

impl Dispatch<token::XdgActivationTokenV1, ()> for State {
    fn event(
        state: &mut Self,
        proxy: &token::XdgActivationTokenV1,
        event: token::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let token::Event::Done { token } = event {
            state.token = Some(token);
            proxy.destroy();
        }
    }
}

pub struct XdgActivation {
    queue: RefCell<EventQueue<State>>,
    state: RefCell<State>,
}

impl XdgActivation {
    pub fn attach(display: &gtk4::gdk::Display) -> Option<Rc<Self>> {
        let display = display
            .downcast_ref::<gdk4_wayland::WaylandDisplay>()?
            .wl_display()?;
        let conn = Connection::from_backend(display.backend().upgrade()?);
        let mut queue = conn.new_event_queue();
        let mut state = State::default();
        display.get_registry(&queue.handle(), ());
        queue.roundtrip(&mut state).ok()?;
        state.activation.as_ref()?;
        // Bind input objects before the first notification can be clicked:
        // registry -> seat capabilities -> pointer/keyboard/touch.
        queue.roundtrip(&mut state).ok()?;
        queue.roundtrip(&mut state).ok()?;

        Some(Rc::new(Self {
            queue: RefCell::new(queue),
            state: RefCell::new(state),
        }))
    }

    pub fn track_events(self: &Rc<Self>, window: &gtk4::Window) {
        let controller = gtk4::EventControllerLegacy::new();
        controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let activation = self.clone();
        controller.connect_event(move |_, _| {
            let _ = activation
                .queue
                .borrow_mut()
                .dispatch_pending(&mut activation.state.borrow_mut());
            gtk4::glib::Propagation::Proceed
        });
        window.add_controller(controller);
    }

    pub fn request_token(&self, widget: &gtk4::Widget) -> Option<String> {
        let surface = widget
            .native()?
            .surface()?
            .downcast::<gdk4_wayland::WaylandSurface>()
            .ok()?
            .wl_surface()?;
        let mut queue = self.queue.borrow_mut();
        let mut state = self.state.borrow_mut();
        // GDK has already read the click. Drain our private queue before
        // requesting a token, without dispatching GDK's callbacks again.
        queue.dispatch_pending(&mut state).ok()?;
        let (origin, seat, serial) = state.last_press.take()?;
        if origin != surface {
            return None;
        }
        let request = state
            .activation
            .as_ref()?
            .get_activation_token(&queue.handle(), ());
        request.set_serial(serial, &seat);
        request.set_surface(&surface);
        request.commit();
        queue.roundtrip(&mut state).ok()?;
        state.token.take().filter(|token| !token.is_empty())
    }
}
