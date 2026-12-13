//! Android fallback keyboard layout metadata (US layout).

use serde_json::{Value, json};

use super::KeyEvent;

pub fn current_key_event() -> Option<KeyEvent> {
    None
}

pub fn current_layout_info() -> Value {
    json!({
        "name": "US",
        "id": "us",
        "text": "English (US)"
    })
}

pub fn current_raw_mapping() -> Value {
    json!({})
}
