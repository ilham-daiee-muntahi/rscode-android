//! Android display descriptor.

use gpui::{Bounds, DisplayId, Pixels, PlatformDisplay, Size, point, px, refresh_interval_from_hz};
use parking_lot::Mutex;
use std::time::Duration;
use uuid::Uuid;

#[derive(Debug)]
pub(crate) struct AndroidDisplay {
    id: DisplayId,
    uuid: Uuid,
    metrics: Mutex<DisplayMetrics>,
}

#[derive(Debug, Clone, Copy)]
struct DisplayMetrics {
    bounds: Bounds<Pixels>,
    refresh_hz: f32,
}

impl AndroidDisplay {
    pub fn new(width_px: u32, height_px: u32, scale_factor: f32, refresh_hz: f32) -> Self {
        let scale = scale_factor.max(0.5);
        let bounds = Bounds::new(
            point(px(0.0), px(0.0)),
            Size::new(
                px((width_px as f32) / scale),
                px((height_px as f32) / scale),
            ),
        );
        Self {
            id: DisplayId::new(1),
            uuid: Uuid::from_u128(0x6770_7569_5f61_6e64_726f_6964_0000_0001),
            metrics: Mutex::new(DisplayMetrics { bounds, refresh_hz }),
        }
    }

    pub fn update(&self, width_px: u32, height_px: u32, scale_factor: f32) {
        let scale = scale_factor.max(0.5);
        let mut metrics = self.metrics.lock();
        metrics.bounds = Bounds::new(
            point(px(0.0), px(0.0)),
            Size::new(
                px((width_px as f32) / scale),
                px((height_px as f32) / scale),
            ),
        );
    }
}

impl PlatformDisplay for AndroidDisplay {
    fn id(&self) -> DisplayId {
        self.id
    }

    fn uuid(&self) -> anyhow::Result<Uuid> {
        Ok(self.uuid)
    }

    fn bounds(&self) -> Bounds<Pixels> {
        self.metrics.lock().bounds
    }

    fn refresh_interval(&self) -> Option<Duration> {
        let hz = self.metrics.lock().refresh_hz;
        refresh_interval_from_hz(f64::from(hz))
    }

    fn default_bounds(&self) -> Bounds<Pixels> {
        self.bounds()
    }
}
