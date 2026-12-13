//! Android stub for `platform/webview`: embedded webviews are disabled in the initial Android build.

use std::rc::Rc;

use gpui::{App, Bounds, Pixels, Window};

use super::Resources;

pub type View = ();
pub type Retained = ();

pub fn supported() -> bool {
    false
}

pub(super) struct Native;

impl Native {
    pub(super) fn new(_window: &Window, _resources: Rc<Resources>, _url: String) -> Self {
        Self
    }

    pub(super) fn view(&self) -> View {}

    pub(super) fn hide(&self) {}

    pub(super) fn edit_command(&self, _command: &str) {}

    pub(super) fn take_keyboard(&self) {}

    pub(super) fn release_keyboard(&self) {}

    pub(super) fn has_keyboard(&self) -> bool {
        false
    }

    pub(super) fn open_inspector(&self) {}

    pub(super) fn evaluate(&self, _script: &str) {}
}

pub fn place(_view: &View, _window: &mut Window, _bounds: Bounds<Pixels>, _cx: &mut App) {}

pub struct ClipView;
