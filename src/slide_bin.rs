//! A bin that translates its child horizontally without affecting layout
//! measure — the GTK4 equivalent of swaync's DismissibleWidget. The child
//! keeps its full allocation (no reflow, no text re-wrapping) while it
//! slides, the bin's own minimum width stays zero so the enclosing row
//! never grows, and the child is clipped to the bin's bounds.

use gtk4::Widget;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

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
        fn measure(&self, orientation: gtk4::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let widget = self.obj();
            match (widget.child(), orientation) {
                // Horizontal: report no minimum so the sliding child can
                // never grow the enclosing row (that used to stretch it
                // and summon a horizontal scrollbar).
                (Some(_), gtk4::Orientation::Horizontal) => (0, 0, -1, -1),
                // Vertical: keep the child's height so the row keeps its
                // size.
                (Some(child), _) => child.measure(orientation, for_size),
                (None, _) => (0, 0, -1, -1),
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let widget = self.obj();
            if let Some(child) = widget.child() {
                let transform = gtk4::gsk::Transform::new()
                    .translate(&gtk4::graphene::Point::new(self.offset.get() as f32, 0.0));
                child.allocate(width, height, baseline, Some(transform));
            }
        }

        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let widget = self.obj();
            if let Some(child) = widget.child() {
                let bounds = gtk4::graphene::Rect::new(
                    0.0,
                    0.0,
                    widget.width() as f32,
                    widget.height() as f32,
                );
                snapshot.push_clip(&bounds);
                widget.snapshot_child(&child, snapshot);
                snapshot.pop();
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
        glib::Object::new()
    }
}

impl SlideBin {
    pub fn set_child(&self, child: Option<&Widget>) {
        match child {
            Some(child) => {
                child.unparent();
                child.set_parent(self);
            }
            None => {
                if let Some(old) = self.child() {
                    old.unparent();
                }
            }
        }
    }

    pub fn child(&self) -> Option<Widget> {
        self.first_child()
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
