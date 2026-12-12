//! A bin that translates its child horizontally without affecting layout
//! measure — the GTK4 equivalent of swaync's DismissibleWidget. The child
//! keeps its full allocation (no reflow or re-wrapping) while it
//! slides and is clipped to the bin's bounds.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{self as gtk, Widget};

pub const POPUP_SWIPE_GUTTER: i32 = 24;

mod imp {
    use super::*;
    // Both imports are consumed by the #[glib::Properties] derive expansion.
    #[allow(unused_imports)]
    use glib::Properties;
    #[allow(unused_imports)]
    use glib::object::ObjectExt as _;
    use glib::subclass::prelude::ObjectImpl;

    #[derive(Default, glib::Properties)]
    #[properties(wrapper_type = super::SlideBin)]
    pub struct SlideBin {
        /// Horizontal child translation in pixels (positive = right).
        #[property(get, set = Self::set_offset, minimum = -5000.0, maximum = 5000.0)]
        pub offset: std::cell::Cell<f64>,
        pub animation: RefCell<Option<gtk::TickCallbackId>>,
        pub popup: Cell<bool>,
    }

    impl SlideBin {
        fn set_offset(&self, value: f64) {
            self.offset.set(value);
            self.obj().queue_allocate();
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SlideBin {
        const NAME: &'static str = "YfitonSlideBin";
        type Type = super::SlideBin;
        type ParentType = Widget;
    }

    impl ObjectImpl for SlideBin {
        fn dispose(&self) {
            if let Some(child) = self.obj().child() {
                child.unparent();
            }
        }

        // Delegate to the derived_properties machinery so the "offset"
        // property actually gets registered on the class.
        fn properties() -> &'static [glib::ParamSpec] {
            Self::derived_properties()
        }

        fn set_property(&self, id: usize, value: &glib::Value, pspec: &glib::ParamSpec) {
            self.derived_set_property(id, value, pspec)
        }

        fn property(&self, id: usize, pspec: &glib::ParamSpec) -> glib::Value {
            self.derived_property(id, pspec)
        }
    }

    impl WidgetImpl for SlideBin {
        fn request_mode(&self) -> gtk::SizeRequestMode {
            gtk::SizeRequestMode::HeightForWidth
        }

        fn measure(&self, orientation: gtk4::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let widget = self.obj();
            let gutter = widget.swipe_gutter();
            match (widget.child(), orientation) {
                (Some(child), gtk4::Orientation::Horizontal) => {
                    let width = widget.width_request();
                    if width > 0 {
                        (width, width, -1, -1)
                    } else {
                        let (min, natural, min_baseline, natural_baseline) =
                            child.measure(orientation, for_size);
                        (
                            min + gutter,
                            natural + gutter,
                            min_baseline,
                            natural_baseline,
                        )
                    }
                }
                // Vertical: keep the child's height so the row keeps its
                // size.
                (Some(child), _) => {
                    let width = if for_size >= 0 {
                        (for_size - gutter).max(child.measure(gtk::Orientation::Horizontal, -1).0)
                    } else {
                        for_size
                    };
                    child.measure(orientation, width)
                }
                (None, _) => (0, 0, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let widget = self.obj();
            if let Some(child) = widget.child()
                && width > 0
                && height > 0
            {
                let gutter = widget.swipe_gutter();
                let x = gutter as f32 + self.offset.get() as f32;
                let transform =
                    gtk4::gsk::Transform::new().translate(&gtk4::graphene::Point::new(x, 0.0));
                child.allocate((width - gutter).max(1), height, baseline, Some(transform));
            }
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let widget = self.obj();
            if let Some(child) = widget.child()
                && widget.width() > 0
                && widget.height() > 0
            {
                if self.popup.get() && self.offset.get() > 0.0 {
                    let width = f64::from((widget.width() - widget.swipe_gutter()).max(1));
                    snapshot.push_opacity((1.0 - self.offset.get() / width).max(0.0));
                    widget.snapshot_child(&child, snapshot);
                    snapshot.pop();
                    return;
                }
                widget.snapshot_child(&child, snapshot);
            }
        }
    }
}

glib::wrapper! {
    pub struct SlideBin(ObjectSubclass<imp::SlideBin>)
        @extends Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Default for SlideBin {
    fn default() -> Self {
        glib::Object::builder()
            .property("overflow", gtk::Overflow::Hidden)
            .build()
    }
}

impl SlideBin {
    pub fn for_popup() -> Self {
        let slide = Self::default();
        slide.imp().popup.set(true);
        slide
    }

    fn swipe_gutter(&self) -> i32 {
        if self.imp().popup.get() {
            POPUP_SWIPE_GUTTER
        } else {
            0
        }
    }

    pub fn set_child(&self, child: &impl IsA<Widget>) {
        child.set_parent(self);
    }

    pub fn child(&self) -> Option<Widget> {
        self.first_child()
    }

    fn stop_animation(&self) {
        if let Some(animation) = self.imp().animation.borrow_mut().take() {
            animation.remove();
        }
    }

    pub fn animate_to(&self, target: f64, duration_ms: u32, on_done: impl FnOnce() + 'static) {
        self.stop_animation();
        let from = self.offset();
        let settings = self.settings();
        let reduced_motion = settings
            .find_property("gtk-interface-reduced-motion")
            .is_some()
            && glib::EnumValue::from_value(
                &settings.property_value("gtk-interface-reduced-motion"),
            )
            .is_some_and(|(_, motion)| motion.nick() == "reduce");
        if !settings.is_gtk_enable_animations()
            || reduced_motion
            || !self.is_mapped()
            || from == target
        {
            self.set_offset(target);
            on_done();
            return;
        }
        let start = Cell::new(None);
        let done = RefCell::new(Some(on_done));
        let tick = self.add_tick_callback(move |slide, clock| {
            let frame = clock.frame_time();
            let elapsed = frame
                - start.get().unwrap_or_else(|| {
                    start.set(Some(frame));
                    frame
                });
            let t = (elapsed as f64 / (f64::from(duration_ms) * 1000.0)).clamp(0.0, 1.0);
            let ease_out = 1.0 - (1.0 - t).powi(3);
            slide.set_offset(from + (target - from) * ease_out);
            if t == 1.0 {
                slide.imp().animation.borrow_mut().take();
                if let Some(on_done) = done.borrow_mut().take() {
                    on_done();
                }
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
        *self.imp().animation.borrow_mut() = Some(tick);
    }

    pub fn attach_swipe(&self, surface: &impl IsA<Widget>, on_dismiss: impl Fn() + 'static) {
        let drag = gtk::GestureDrag::new();
        drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let popup = self.imp().popup.get();
        let horizontal = Rc::new(Cell::new(false));
        drag.connect_drag_begin({
            let slide = self.downgrade();
            let surface = surface.as_ref().downgrade();
            let horizontal = horizontal.clone();
            move |drag, x, y| {
                horizontal.set(false);
                if let (Some(slide), Some(surface)) = (slide.upgrade(), surface.upgrade())
                    && !slide
                        .pick(x, y, gtk::PickFlags::DEFAULT)
                        .is_some_and(|target| target == surface || target.is_ancestor(&surface))
                {
                    drag.set_state(gtk::EventSequenceState::Denied);
                }
            }
        });
        drag.connect_drag_update({
            let slide = self.downgrade();
            let horizontal = horizontal.clone();
            move |drag, dx, dy| {
                if !horizontal.get() {
                    if dy.abs() > 10.0 && dy.abs() > dx.abs() {
                        drag.set_state(gtk::EventSequenceState::Denied);
                        return;
                    }
                    if dx.abs() <= 10.0 {
                        return;
                    }
                    horizontal.set(drag.set_state(gtk::EventSequenceState::Claimed));
                    if horizontal.get()
                        && let Some(slide) = slide.upgrade()
                    {
                        slide.stop_animation();
                    }
                }
                if horizontal.get()
                    && let Some(slide) = slide.upgrade()
                {
                    let offset = if popup && dx < 0.0 {
                        // Follow the pointer initially, then approach the
                        // gutter limit without hitting a hard stop.
                        let limit = f64::from(POPUP_SWIPE_GUTTER);
                        dx * limit / (limit - dx)
                    } else {
                        dx
                    };
                    slide.set_offset(offset);
                }
            }
        });
        drag.connect_drag_end({
            let slide = self.downgrade();
            let horizontal = horizontal.clone();
            let on_dismiss = Rc::new(on_dismiss);
            move |_, dx, _| {
                if let Some(slide) = slide.upgrade()
                    && horizontal.replace(false)
                {
                    let width = f64::from(slide.width() - slide.swipe_gutter());
                    let threshold = (width * 0.26).clamp(65.0, 120.0);
                    if popup && dx >= threshold {
                        slide.set_sensitive(false);
                        let dismiss = on_dismiss.clone();
                        slide.animate_to(width, 170, move || dismiss());
                    } else if !popup && dx.abs() >= threshold {
                        slide.animate_to(dx.signum() * f64::from(slide.width()), 170, || {});
                        on_dismiss();
                    } else {
                        slide.animate_to(0.0, 160, || {});
                    }
                }
            }
        });
        drag.connect_cancel({
            let slide = self.downgrade();
            move |_, _| {
                if horizontal.replace(false)
                    && let Some(slide) = slide.upgrade()
                {
                    slide.animate_to(0.0, 160, || {});
                }
            }
        });
        // Measure the drag in the stationary bin's coordinates. The card
        // itself moves under the pointer, so its local delta would shrink
        // again on release and lose an otherwise completed swipe.
        self.add_controller(drag);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk4::test]
    fn offset_property_roundtrip() {
        let bin = SlideBin::default();
        bin.set_offset(42.0);
        assert_eq!(bin.offset(), 42.0);
        bin.set_offset(-7.5);
        assert_eq!(bin.offset(), -7.5);
    }
}
