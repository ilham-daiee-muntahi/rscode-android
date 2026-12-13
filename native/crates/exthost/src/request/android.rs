//! Android HTTP transport for `exthost::request`, backed by Android's `HttpURLConnection`
//! via a callback registered at startup by `rscode_android`.

use std::sync::{Arc, OnceLock};

use anyhow::{Context, bail};

use super::{Request, Response, SessionProxy};

/// Callback invoked to execute an HTTP request via the Android JVM (`HttpURLConnection`).
pub type AndroidHttpHandler = Arc<
    dyn Fn(&str, &str, &[(&str, &str)], Option<&[u8]>, u64) -> anyhow::Result<Response>
        + Send
        + Sync,
>;

static HTTP_HANDLER: OnceLock<AndroidHttpHandler> = OnceLock::new();

/// Registers the Android JNI HTTP implementation (called once during `nativeInit`).
pub fn set_android_http_handler(handler: AndroidHttpHandler) {
    let _ = HTTP_HANDLER.set(handler);
}

pub(super) fn resolve_proxy_with(_url: &str, _proxy: Option<&SessionProxy>) -> Option<String> {
    Some("DIRECT".to_owned())
}

pub(super) fn lookup_kerberos_authorization(_spn: &str) -> anyhow::Result<String> {
    bail!("Kerberos is not available on Android")
}

pub(super) fn send(
    options: &Request,
    _proxy: Option<&SessionProxy>,
    proxy_authorization: Option<&str>,
) -> anyhow::Result<Response> {
    let handler = HTTP_HANDLER
        .get()
        .context("Android HTTP handler not initialized")?;

    let mut headers: Vec<(&str, &str)> = options.headers.to_vec();
    if let Some(auth) = proxy_authorization {
        headers.push(("Proxy-Authorization", auth));
    }
    let timeout_ms = u64::try_from(options.timeout.as_millis()).unwrap_or(60_000).max(1_000);
    handler(options.url, options.method, &headers, options.body, timeout_ms)
}
