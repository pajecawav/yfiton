//! Fullscreen transparent catcher window (swaync's blankWindow): mapped
//! below the control-center panel while it is open; a click anywhere
//! outside the panel closes the control center.

use gtk4::Widget;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct BlankWindow;

    #[glib::object_subclass]
    impl ObjectSubclass for BlankWindow {
        const NAME: &'static str = "YfitonBlankWindow";
        type Type = super::BlankWindow;
        type ParentType = gtk4::Window;
    }

    impl ObjectImpl for BlankWindow {}

    impl WidgetImpl for BlankWindow {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            // HACK (swaync parity): a fully transparent window with nothing
            // to render never gets mapped by the GTK renderer; appending a
            // zero-size fully transparent node forces the surface to attach
            // so the catcher actually receives clicks.
            snapshot.append_color(
                &gtk4::gdk::RGBA::new(0.0, 0.0, 0.0, 0.0),
                &gtk4::graphene::Rect::zero(),
            );
            self.parent_snapshot(snapshot);
        }
    }

    impl WindowImpl for BlankWindow {}
}

glib::wrapper! {
    pub struct BlankWindow(ObjectSubclass<imp::BlankWindow>)
        @extends gtk4::Window, Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget,
                   gtk4::Native, gtk4::Root, gtk4::ShortcutManager;
}

impl Default for BlankWindow {
    fn default() -> Self {
        glib::Object::new()
    }
}

impl BlankWindow {
    pub fn new(app: &gtk4::Application) -> Self {
        let win: Self = glib::Object::builder().build();
        win.set_application(Some(app));
        win
    }
}
