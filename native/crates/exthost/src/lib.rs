//! Parent side of the extension host connection: starts the host process on Bun or Node,
//! speaks `PersistentProtocol` over a Unix socket (a named pipe on Windows), and runs the Ready / init data / Initialized handshake.

pub mod activation_events;
pub mod console;
pub mod extension_development;
pub mod extension_management;
pub mod extension_validator;
pub mod frame;
mod inside;
pub mod language_packs;
pub mod main_thread_bulk_edits;
pub mod main_thread_configuration;
pub mod main_thread_files;
pub mod main_thread_secret_state;
pub mod main_thread_storage;
pub mod main_thread_workspace;
pub mod proposed_api;
pub mod proxy_ids;
pub mod request;
pub mod rpc;
pub mod scan;
pub mod main_thread;
pub mod session;
pub mod settings_file_system;
pub mod sign;
pub mod stores;
pub mod utc;
pub mod zip;
#[cfg(windows)]
pub mod pipe;

use std::io::{Read, Write};
#[cfg(unix)]
use std::os::unix::net::{UnixListener as Listener, UnixStream as Stream};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use frame::{Frame, FrameReader, FrameType, encode_frame};
#[cfg(windows)]
use pipe::{Listener, Stream};

/// Stops a console child (Bun, ripgrep) of the GUI-subsystem app from opening a console window on Windows.
pub fn hide_console(command: &mut Command) {
    // CREATE_NO_WINDOW
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    #[cfg(not(windows))]
    let _ = command;
}

/// The test's end of an `ExtensionHost::silent` socket.
#[cfg(any(test, feature = "test-support"))]
pub type SilentPeer = Stream;

/// port/product.json's `nameLong`, the name every message shows (the app's product.rs reads the same overlay).
pub fn product_name() -> &'static str {
    static NAME: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let overlay: serde_json::Value = serde_json::from_str(include_str!("../../../../port/product.json")).expect("port/product.json is JSON");
        overlay["nameLong"].as_str().expect("port/product.json has nameLong").to_owned()
    });
    &NAME
}

/// The JavaScript runtime the extension host runs on. Node is the control for Bun.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Bun,
    Node,
}

impl Runtime {
    /// The runtime next to the running executable (RSCode.app ships bun in Contents/MacOS), else the one on PATH.
    /// On Android, resolves `libnode.so` (standalone Termux Node 24 LTS ELF) inside the app's native library directory.
    pub fn executable(self) -> PathBuf {
        #[cfg(target_os = "android")]
        {
            let _ = self;
            if let Some(dir) = std::env::var_os("RSCODE_ANDROID_NATIVE_LIB_DIR") {
                let candidate = PathBuf::from(dir).join("libnode.so");
                if candidate.is_file() {
                    return candidate;
                }
            }
            return PathBuf::from("node");
        }
        #[cfg(not(target_os = "android"))]
        {
            let name = match self {
                Runtime::Bun => "bun",
                Runtime::Node => "node",
            };
            let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            let bundled = std::env::current_exe().ok().and_then(|exe| exe.parent().map(|dir| dir.join(file))).filter(|path| path.is_file());
            bundled.unwrap_or_else(|| PathBuf::from(name))
        }
    }

    fn runtime_args(self) -> &'static [&'static str] {
        #[cfg(target_os = "android")]
        {
            let _ = self;
            &["--max-old-space-size=512"]
        }
        #[cfg(not(target_os = "android"))]
        match self {
            // Node 22.10+ resolves require() of ESM-only packages through "module-sync" (git needs file-type); Bun 1.4.5 only with the flag.
            Runtime::Bun => &["--conditions=module-sync"],
            Runtime::Node => &[],
        }
    }
}

/// Applies Android runtime environment variables (`LD_LIBRARY_PATH`, `SSL_CERT_FILE`, `PATH`, `LANG`)
/// for the bundled Termux Node 24 LTS binary (`libnode.so` + `assets/app/usr/lib`).
#[cfg(target_os = "android")]
pub fn apply_android_node_env(command: &mut Command, app_root: Option<&Path>) {
    let native_dir = std::env::var_os("RSCODE_ANDROID_NATIVE_LIB_DIR").map(PathBuf::from);
    let root = app_root
        .map(Path::to_path_buf)
        .or_else(|| std::env::var_os("RSCODE_ANDROID_APP_ROOT").map(PathBuf::from));

    let mut ld_parts: Vec<PathBuf> = Vec::new();
    let mut path_parts: Vec<String> = Vec::new();
    if let Some(ref root) = root {
        let usr_root = root.join("usr");
        let usr_bin = usr_root.join("bin");
        if usr_bin.is_dir() {
            path_parts.push(usr_bin.to_string_lossy().into_owned());
        }
        if usr_root.is_dir() {
            command.env("PYTHONHOME", &usr_root);
            command.env("PREFIX", &usr_root);
        }
        let usr_lib = usr_root.join("lib");
        if usr_lib.is_dir() {
            // Put bundled Termux libs first so libnode.so / libpython.so bind matching libc++_shared/ICU/OpenSSL.
            ld_parts.push(usr_lib);
        }
        let cert_file = usr_root.join("etc/tls/cert.pem");
        if cert_file.is_file() {
            command.env("SSL_CERT_FILE", &cert_file);
        }
        let cert_dir = usr_root.join("etc/tls");
        if cert_dir.is_dir() {
            command.env("SSL_CERT_DIR", &cert_dir);
        }
    }
    if let Some(ref native) = native_dir {
        ld_parts.push(native.clone());
        path_parts.push(native.to_string_lossy().into_owned());
    }
    if let Ok(existing) = std::env::var("PATH")
        && !existing.is_empty()
    {
        for part in existing.split(':') {
            if !part.is_empty() && !path_parts.iter().any(|p| p == part) {
                path_parts.push(part.to_owned());
            }
        }
    } else {
        path_parts.push("/system/bin".to_owned());
    }
    if !path_parts.is_empty() {
        command.env("PATH", path_parts.join(":"));
    }
    if !ld_parts.is_empty() {
        let joined = ld_parts
            .iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(":");
        command.env("LD_LIBRARY_PATH", joined);
    }
    if let Some(tmp) = std::env::var_os("TMPDIR") {
        command.env("PYTHONPYCACHEPREFIX", PathBuf::from(tmp).join("pycache"));
    }
    if std::env::var_os("LANG").is_none() {
        command.env("LANG", "en_US.UTF-8");
    }
    command.env("NODE_NO_WARNINGS", "1");
}

/// One-byte messages of extensionHostProtocol.ts.
const MESSAGE_INITIALIZED: u8 = 1;
const MESSAGE_READY: u8 = 2;
const MESSAGE_TERMINATE: u8 = 3;

pub fn proxy_id(name: &str) -> u8 {
    let index = proxy_ids::PROXY_NAMES.iter().position(|n| *n == name).unwrap_or_else(|| panic!("unknown proxy {name}"));
    u8::try_from(index + 1).expect("more than 255 proxies")
}

pub fn proxy_name(rpc_id: u8) -> &'static str {
    proxy_ids::PROXY_NAMES.get(rpc_id as usize - 1).copied().unwrap_or("<unknown proxy>")
}

pub enum Incoming {
    Message(Vec<u8>),
    Closed,
    /// Work for the session that came from elsewhere (`Waker::wake`).
    Wake,
}

/// What a session waits on: its host's messages and the wakes of its `Waker`s. Made before the host starts, so the
/// workbench can queue work for a session that is not up yet.
pub struct Inbox {
    sender: Sender<Incoming>,
    receiver: Receiver<Incoming>,
}

impl Default for Inbox {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Inbox { sender, receiver }
    }
}

impl Inbox {
    pub fn waker(&self) -> Waker {
        Waker(self.sender.clone())
    }
}

/// Ends the session's wait for its host after work for it was queued elsewhere: by the workbench, a file watcher or a
/// search.
#[derive(Clone)]
pub struct Waker(Sender<Incoming>);

impl Waker {
    pub fn wake(&self) {
        let _ = self.0.send(Incoming::Wake);
    }
}

/// A queue's sender whose items wake the session that reads the queue; one from a bare `Sender` wakes nothing.
pub struct WakingSender<T> {
    sender: Sender<T>,
    waker: Option<Waker>,
}

impl<T> WakingSender<T> {
    pub fn new(sender: Sender<T>, waker: Waker) -> Self {
        WakingSender { sender, waker: Some(waker) }
    }

    pub fn send(&self, item: T) -> Result<(), std::sync::mpsc::SendError<T>> {
        self.sender.send(item)?;
        if let Some(waker) = &self.waker {
            waker.wake();
        }
        Ok(())
    }
}

impl<T> Clone for WakingSender<T> {
    fn clone(&self) -> Self {
        WakingSender { sender: self.sender.clone(), waker: self.waker.clone() }
    }
}

impl<T> From<Sender<T>> for WakingSender<T> {
    fn from(sender: Sender<T>) -> Self {
        WakingSender { sender, waker: None }
    }
}

struct WriterState {
    stream: Stream,
    outgoing_id: u32,
    incoming_id: u32,
}

/// A started extension host. Dropping it sends Terminate and kills the process.
pub struct ExtensionHost {
    pub child: Child,
    writer: Arc<Mutex<WriterState>>,
    incoming: Receiver<Incoming>,
    socket_path: PathBuf,
    stderr_lines: Arc<Mutex<Vec<String>>>,
}

pub struct HostOptions<'a> {
    pub runtime: Runtime,
    /// out-exthost/bootstrap-exthost.js
    pub entry: &'a Path,
    pub extra_env: Vec<(String, String)>,
    pub extra_args: Vec<String>,
    pub inbox: Inbox,
}

impl ExtensionHost {
    /// Starts the host and completes the handshake with `init_data` (an `IExtensionHostInitData`).
    pub fn start(options: HostOptions, init_data: &serde_json::Value) -> anyhow::Result<Self> {
        #[cfg(unix)]
        let socket_dir = std::env::var_os("TMPDIR")
            .map(PathBuf::from)
            .filter(|dir| dir.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        #[cfg(unix)]
        let socket_path = socket_dir.join(format!("vscode-gpui-exthost-{}-{}.sock", std::process::id(), unique()));
        // A killed earlier process with the same (reused) pid leaves its socket file; bind fails with EADDRINUSE.
        #[cfg(unix)]
        let _ = std::fs::remove_file(&socket_path);
        #[cfg(windows)]
        let socket_path = PathBuf::from(pipe::random_ipc_handle());
        let mut listener = Listener::bind(&socket_path)?;

        let mut command = Command::new(options.runtime.executable());
        #[cfg(target_os = "android")]
        {
            let derived_root = options.entry.parent().and_then(Path::parent);
            apply_android_node_env(&mut command, derived_root);
            command.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
            if let Some(preload) = options.entry.parent().map(|d| d.join("android-platform-fix.cjs"))
                && preload.is_file()
            {
                command.arg("--require").arg(preload);
            }
        }
        command
            .args(options.runtime.runtime_args())
            .args(options.extra_args)
            .arg(options.entry)
            .arg("--skipWorkspaceStorageLock")
            .env("VSCODE_EXTHOST_IPC_HOOK", &socket_path)
            .env("VSCODE_HANDLES_UNCAUGHT_ERRORS", "true")
            // Bun uploads crash reports to bun.report unless DO_NOT_TRACK is set; the port sends nothing.
            .env("DO_NOT_TRACK", "1")
            .envs(options.extra_env);
        hide_console(&mut command);
        let mut child = command.spawn()?;
        let stderr_lines = Arc::new(Mutex::new(Vec::new()));
        #[cfg(target_os = "android")]
        {
            if let Some(stderr) = child.stderr.take() {
                spawn_pipe_drainer("exthost-stderr", stderr, stderr_lines.clone());
            }
            if let Some(stdout) = child.stdout.take() {
                spawn_pipe_drainer("exthost-stdout", stdout, stderr_lines.clone());
            }
        }

        let stream = match accept_with_timeout(&mut listener, &mut child, Duration::from_secs(30)) {
            Ok(stream) => stream,
            Err(err) => {
                let tail = format_stderr_tail(&stderr_lines);
                if tail.is_empty() {
                    return Err(err);
                }
                anyhow::bail!("{err}; output: {tail}");
            }
        };
        let reader_stream = stream.try_clone()?;
        let writer = Arc::new(Mutex::new(WriterState { stream, outgoing_id: 0, incoming_id: 0 }));
        let Inbox { sender, receiver: incoming } = options.inbox;
        spawn_reader(reader_stream, writer.clone(), sender);

        let host = ExtensionHost { child, writer, incoming, socket_path, stderr_lines };
        if let Err(err) = host.expect_one_byte(MESSAGE_READY) {
            let tail = host.stderr_tail().join(" | ");
            if tail.is_empty() {
                return Err(err);
            }
            anyhow::bail!("{err}; output: {tail}");
        }
        host.send(serde_json::to_vec(init_data)?);
        if let Err(err) = host.expect_one_byte(MESSAGE_INITIALIZED) {
            let tail = host.stderr_tail().join(" | ");
            if tail.is_empty() {
                return Err(err);
            }
            anyhow::bail!("{err}; output: {tail}");
        }
        Ok(host)
    }

    fn expect_one_byte(&self, expected: u8) -> anyhow::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            match self.incoming.recv_timeout(deadline.saturating_duration_since(Instant::now()))? {
                Incoming::Message(bytes) if bytes == [expected] => return Ok(()),
                Incoming::Message(bytes) => anyhow::bail!("expected handshake message {expected}, got {bytes:?}"),
                Incoming::Closed => anyhow::bail!("extension host closed the socket during the handshake"),
                // The work stays queued for the session's first look after the handshake.
                Incoming::Wake => {}
            }
        }
    }

    /// Sends one Regular message (an RPC message after the handshake).
    pub fn send(&self, data: Vec<u8>) {
        let mut writer = self.writer.lock().unwrap();
        writer.outgoing_id += 1;
        let frame = Frame { kind: FrameType::Regular, id: writer.outgoing_id, ack: writer.incoming_id, data };
        write_frame(&mut writer.stream, &frame);
    }

    pub fn recv_timeout(&self, timeout: Duration) -> Option<Incoming> {
        self.incoming.recv_timeout(timeout).ok()
    }

    pub fn try_recv(&self) -> Option<Incoming> {
        self.incoming.try_recv().ok()
    }

    /// `MessageType.Terminate`: the host deactivates its extensions (at most 5 s) and exits.
    pub fn terminate(&self) {
        self.send(vec![MESSAGE_TERMINATE]);
    }

    /// Recent stderr/stdout lines captured from the child process (populated on Android).
    pub fn stderr_tail(&self) -> Vec<String> {
        self.stderr_lines
            .lock()
            .map(|lines| lines.clone())
            .unwrap_or_default()
    }

    /// A host that never sends anything, over a socket pair whose other end is `peer`.
    #[cfg(any(test, feature = "test-support"))]
    pub fn silent(inbox: Inbox) -> (Self, Stream) {
        let (stream, peer) = Stream::pair().unwrap();
        let writer = Arc::new(Mutex::new(WriterState { stream: stream.try_clone().unwrap(), outgoing_id: 0, incoming_id: 0 }));
        let Inbox { sender, receiver: incoming } = inbox;
        spawn_reader(stream, writer.clone(), sender);
        // Windows has no sleep command: ping waits a second between its 61 echoes.
        let child = if cfg!(windows) { Command::new("ping").args(["-n", "61", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn() } else { Command::new("sleep").arg("60").spawn() };
        let child = child.unwrap();
        (ExtensionHost { child, writer, incoming, socket_path: PathBuf::new(), stderr_lines: Arc::new(Mutex::new(Vec::new())) }, peer)
    }
}

impl Drop for ExtensionHost {
    fn drop(&mut self) {
        self.terminate();
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.socket_path);
    }
}

fn spawn_reader(mut stream: Stream, writer: Arc<Mutex<WriterState>>, sender: Sender<Incoming>) {
    std::thread::Builder::new()
        .name("exthost-reader".into())
        .spawn(move || {
            let mut reader = FrameReader::default();
            let mut chunk = vec![0u8; 64 * 1024];
            loop {
                let n = match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                reader.push(&chunk[..n]);
                let mut received_regular = false;
                while let Ok(Some(frame)) = reader.next_frame() {
                    if frame.kind != FrameType::Regular {
                        continue;
                    }
                    let mut state = writer.lock().unwrap();
                    if frame.id != state.incoming_id + 1 {
                        continue;
                    }
                    state.incoming_id = frame.id;
                    drop(state);
                    received_regular = true;
                    if sender.send(Incoming::Message(frame.data)).is_err() {
                        return;
                    }
                }
                // Upstream acks within 2 s; on a local socket an immediate ack per read costs nothing.
                if received_regular {
                    let mut state = writer.lock().unwrap();
                    let ack = Frame { kind: FrameType::Ack, id: 0, ack: state.incoming_id, data: Vec::new() };
                    write_frame(&mut state.stream, &ack);
                }
            }
            let _ = sender.send(Incoming::Closed);
        })
        .expect("spawn exthost reader thread");
}

fn write_frame(stream: &mut Stream, frame: &Frame) {
    let mut bytes = Vec::with_capacity(frame::HEADER_LENGTH + frame.data.len());
    encode_frame(frame, &mut bytes);
    // A failed write means the host is gone; the reader thread reports Closed.
    let _ = stream.write_all(&bytes);
}

#[cfg(windows)]
fn accept_with_timeout(listener: &mut Listener, _child: &mut Child, timeout: Duration) -> anyhow::Result<Stream> {
    Ok(listener.accept(Some(timeout))?)
}

#[cfg(unix)]
fn accept_with_timeout(listener: &mut Listener, child: &mut Child, timeout: Duration) -> anyhow::Result<Stream> {
    listener.set_nonblocking(true)?;
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                return Ok(stream);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                if let Ok(Some(status)) = child.try_wait() {
                    anyhow::bail!("extension host exited before connecting ({status})");
                }
                anyhow::ensure!(std::time::Instant::now() < deadline, "extension host did not connect within {timeout:?}");
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

#[cfg(unix)]
fn unique() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[cfg(target_os = "android")]
fn spawn_pipe_drainer<R: Read + Send + 'static>(name: &str, reader: R, sink: Arc<Mutex<Vec<String>>>) {
    use std::io::BufRead;
    let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
        let mut buf = std::io::BufReader::new(reader);
        let mut line = String::new();
        while buf.read_line(&mut line).unwrap_or(0) > 0 {
            let trimmed = line.trim_end().to_owned();
            if !trimmed.is_empty() {
                if let Ok(mut lines) = sink.lock() {
                    if lines.len() >= 64 {
                        lines.remove(0);
                    }
                    lines.push(trimmed);
                }
            }
            line.clear();
        }
    });
}

fn format_stderr_tail(sink: &Arc<Mutex<Vec<String>>>) -> String {
    sink.lock()
        .map(|lines| lines.join(" | "))
        .unwrap_or_default()
}
