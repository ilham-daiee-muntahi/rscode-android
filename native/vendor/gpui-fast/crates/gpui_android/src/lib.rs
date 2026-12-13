//! Android platform backend for GPUI, backed by `gpui_wgpu` (Vulkan/GLES)
//! and `CosmicTextSystem`.

mod dispatcher;
mod display;
pub mod host;
mod platform;
mod text_system;
mod window;

use gpui::Platform;
use std::rc::Rc;

pub use platform::AndroidPlatform;

/// Creates the Android [`Platform`] implementation.
pub fn current_platform(_headless: bool) -> Rc<dyn Platform> {
    Rc::new(AndroidPlatform::new())
}
