//! Android stub for `platform/webview`: embedded webviews are disabled in the initial Android build.

use std::rc::Rc;

use gpui::{App, Bounds, Pixels, Window};

use super::{Resources, Webview};

pub type View = ();
pub use std::rc::Rc as Retained;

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

impl ClipView {
    pub fn hide(&self) {}

    pub fn remove(&self) {}

    pub fn new(_window: &Window, _webview: &Webview) -> Retained<Self> {
        Rc::new(ClipView)
    }

    pub fn place(
        &self,
        _webview: &View,
        _window: &mut Window,
        _bounds: Bounds<Pixels>,
        _webview_frame: Bounds<Pixels>,
        _hit_rects: Vec<Bounds<Pixels>>,
        _hole: Option<Bounds<Pixels>>,
        _cx: &mut App,
    ) {
    }
}
