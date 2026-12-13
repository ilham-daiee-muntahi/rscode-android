//! node-pty's unix `spawn` (pty.cc `PtyFork`): the shell runs in a new session whose controlling terminal is a fresh
//! PTY; its output is read on a thread and its exit is waited for on another.

#[cfg(unix)]
use std::collections::HashMap;
#[cfg(target_os = "macos")]
use std::ffi::CStr;
#[cfg(unix)]
use std::fs::File;
#[cfg(unix)]
use std::io::{self, Read, Write};
#[cfg(target_os = "android")]
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
#[cfg(unix)]
use std::os::unix::process::CommandExt;
#[cfg(unix)]
use std::path::Path;
#[cfg(unix)]
use std::process::{Command, Stdio};
#[cfg(target_os = "android")]
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(target_os = "android")]
use std::time::{Duration, Instant};

/// Path prefix identifying a Termux shell executable bridged via `com.termux.RUN_COMMAND`.
pub const TERMUX_PREFIX: &str = "/data/data/com.termux/";
/// Default Termux interactive bash executable path.
pub const TERMUX_BASH: &str = "/data/data/com.termux/files/usr/bin/bash";

#[cfg(target_os = "android")]
struct AndroidTermuxBridge {
    is_available: Arc<dyn Fn() -> bool + Send + Sync>,
    launch: Arc<dyn Fn(&str, &[String], &str) -> Result<(), String> + Send + Sync>,
}

#[cfg(target_os = "android")]
static TERMUX_BRIDGE: OnceLock<AndroidTermuxBridge> = OnceLock::new();

/// Registers the Android JNI callbacks for launching Termux shells via `com.termux.RUN_COMMAND`.
#[cfg(target_os = "android")]
pub fn set_android_termux_bridge(
    is_available: Arc<dyn Fn() -> bool + Send + Sync>,
    launch: Arc<dyn Fn(&str, &[String], &str) -> Result<(), String> + Send + Sync>,
) {
    let _ = TERMUX_BRIDGE.set(AndroidTermuxBridge { is_available, launch });
}

/// Returns true when Termux is installed and `com.termux.permission.RUN_COMMAND` is granted.
#[cfg(target_os = "android")]
pub fn is_android_termux_available() -> bool {
    TERMUX_BRIDGE.get().is_some_and(|bridge| (bridge.is_available)())
}

#[cfg(not(target_os = "android"))]
pub fn is_android_termux_available() -> bool {
    false
}

#[cfg(unix)]
use futures::channel::mpsc::UnboundedSender;

#[cfg(windows)]
mod conpty;
#[cfg(windows)]
pub use conpty::Pty;

pub enum PtyEvent {
    Data(Vec<u8>),
    /// The process exited, with its exit code; `None` when a signal ended it.
    Exit(Option<i32>),
}

#[cfg(target_os = "android")]
struct TermuxClient {
    writer: Option<TcpStream>,
    pending_writes: Vec<Vec<u8>>,
    pending_resize: Option<(u16, u16)>,
    closed: bool,
}

#[cfg(unix)]
enum PtyBackend {
    Local(File),
    #[cfg(target_os = "android")]
    Termux(Arc<Mutex<TermuxClient>>),
}

#[cfg(unix)]
pub struct Pty {
    backend: PtyBackend,
    pub pid: i32,
}

#[cfg(unix)]
impl Pty {
    pub fn spawn(executable: &Path, args: &[String], cwd: &Path, env: &HashMap<String, String>, cols: u16, rows: u16, _conpty_inherit_cursor: bool, events: UnboundedSender<PtyEvent>) -> io::Result<Pty> {
        #[cfg(target_os = "android")]
        if executable.to_string_lossy().starts_with(TERMUX_PREFIX) {
            return Self::spawn_termux(executable, args, cwd, cols, rows, events);
        }
        let (master, slave) = open_pty(cols, rows)?;
        let master_fd = master.as_raw_fd();
        let mut command = Command::new(executable);
        // node-pty unixTerminal.ts sets PWD, so the shell shows the path as given, not the resolved /private/var one.
        command.args(args).env_clear().envs(env).env("PWD", cwd).current_dir(cwd);
        command.stdin(Stdio::from(slave.try_clone()?)).stdout(Stdio::from(slave.try_clone()?)).stderr(Stdio::from(slave));
        // SAFETY: the closure runs between fork and exec and only makes async-signal-safe calls (setsid, ioctl, close, signal).
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() == -1 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) == -1 {
                    return Err(io::Error::last_os_error());
                }
                libc::close(master_fd);
                // pty.cc resets the signals the parent may have changed.
                for signal in [libc::SIGCHLD, libc::SIGHUP, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGALRM, libc::SIGPIPE] {
                    libc::signal(signal, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        let pid = child.id() as i32;
        let master = File::from(master);
        let mut reader = master.try_clone()?;
        let data_events = events.clone();
        let (read_done, read_finished) = std::sync::mpsc::channel::<()>();
        std::thread::Builder::new().name("pty-read".into()).spawn(move || {
            let _read_done = read_done;
            let mut buffer = vec![0; 64 * 1024];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        if data_events.unbounded_send(PtyEvent::Data(buffer[..read].to_vec())).is_err() {
                            break;
                        }
                    }
                }
            }
        })?;
        std::thread::Builder::new().name("pty-wait".into()).spawn(move || {
            let mut child = child;
            let code = child.wait().ok().and_then(|status| status.code());
            // unixTerminal.ts emits exit once the pty socket closes, or after DESTROY_SOCKET_TIMEOUT_MS (200 ms).
            let _ = read_finished.recv_timeout(std::time::Duration::from_millis(200));
            let _ = events.unbounded_send(PtyEvent::Exit(code));
        })?;
        Ok(Pty { backend: PtyBackend::Local(master), pid })
    }

    #[cfg(target_os = "android")]
    fn spawn_termux(
        executable: &Path,
        args: &[String],
        cwd: &Path,
        cols: u16,
        rows: u16,
        events: UnboundedSender<PtyEvent>,
    ) -> io::Result<Pty> {
        let bridge = TERMUX_BRIDGE
            .get()
            .ok_or_else(|| io::Error::other("Android Termux bridge not initialized"))?;

        let listener = TcpListener::bind("127.0.0.1:0")?;
        let port = listener.local_addr()?.port();
        listener.set_nonblocking(true)?;

        let mut token_bytes = [0u8; 16];
        getrandom::fill(&mut token_bytes).map_err(|e| io::Error::other(format!("getrandom: {e}")))?;
        let token: String = token_bytes.iter().map(|b| format!("{b:02x}")).collect();

        let cwd_str = cwd.to_string_lossy();
        let termux_cwd = if cwd_str.is_empty()
            || cwd_str.starts_with("/data/user/")
            || cwd_str.starts_with("/data/data/com.rokartur.rscode")
        {
            "/data/data/com.termux/files/home".to_owned()
        } else {
            cwd_str.into_owned()
        };

        let mut cmd_args = vec![
            "-c".to_owned(),
            TERMUX_BRIDGE_PY.to_owned(),
            port.to_string(),
            token.clone(),
            cols.to_string(),
            rows.to_string(),
            termux_cwd.clone(),
            executable.to_string_lossy().into_owned(),
        ];
        cmd_args.extend(args.iter().cloned());

        (bridge.launch)(
            "/data/data/com.termux/files/usr/bin/python3",
            &cmd_args,
            &termux_cwd,
        )
        .map_err(io::Error::other)?;

        let client = Arc::new(Mutex::new(TermuxClient {
            writer: None,
            pending_writes: Vec::new(),
            pending_resize: None,
            closed: false,
        }));
        let client_bg = Arc::clone(&client);
        let pid = i32::from(port);

        std::thread::Builder::new()
            .name("termux-pty".into())
            .spawn(move || {
                run_termux_bridge_session(listener, token, client_bg, events);
            })?;

        Ok(Pty { backend: PtyBackend::Termux(client), pid })
    }

    pub fn write(&mut self, data: &[u8]) {
        match &mut self.backend {
            PtyBackend::Local(master) => {
                // A write after the shell exited fails with EIO; node-pty drops it the same way.
                let _ = master.write_all(data);
            }
            #[cfg(target_os = "android")]
            PtyBackend::Termux(client) => {
                if let Ok(mut guard) = client.lock() {
                    if guard.closed {
                        return;
                    }
                    if let Some(stream) = guard.writer.as_mut() {
                        let _ = write_termux_frame(stream, 1, data);
                    } else {
                        guard.pending_writes.push(data.to_vec());
                    }
                }
            }
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        match &self.backend {
            PtyBackend::Local(master) => {
                let size = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
                // SAFETY: the master fd is open while `self` lives; `size` is read during the call.
                unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
            }
            #[cfg(target_os = "android")]
            PtyBackend::Termux(client) => {
                if let Ok(mut guard) = client.lock() {
                    if guard.closed {
                        return;
                    }
                    if let Some(stream) = guard.writer.as_mut() {
                        let _ = write_termux_resize(stream, cols, rows);
                    } else {
                        guard.pending_resize = Some((cols, rows));
                    }
                }
            }
        }
    }

    /// node-pty `kill(signal)`, SIGHUP by default.
    pub fn kill(&self, signal: i32) {
        match &self.backend {
            PtyBackend::Local(_) => {
                // SAFETY: kill takes a pid and a signal number; no pointers pass.
                unsafe { libc::kill(self.pid, signal) };
            }
            #[cfg(target_os = "android")]
            PtyBackend::Termux(client) => {
                if let Ok(mut guard) = client.lock() {
                    if let Some(stream) = guard.writer.as_mut() {
                        let mut frame = [0u8; 5];
                        frame[0] = 3;
                        frame[1..5].copy_from_slice(&signal.to_be_bytes());
                        let _ = stream.write_all(&frame);
                    }
                    if signal == libc::SIGHUP || signal == libc::SIGKILL {
                        guard.closed = true;
                        guard.writer = None;
                    }
                }
            }
        }
    }

    /// childProcessMonitor.ts `hasChildProcesses` (`ignoreProcessNames` is empty): the shell has a child process,
    /// in the foreground or a background job.
    #[cfg(target_os = "macos")]
    pub fn has_child_processes(&self) -> bool {
        let mut children = [0 as libc::pid_t; 16];
        let size = std::mem::size_of_val(&children) as i32;
        // SAFETY: `children` is writable for `size` bytes.
        unsafe { libc::proc_listchildpids(self.pid, children.as_mut_ptr().cast(), size) > 0 }
    }

    /// childProcessMonitor.ts `hasChildProcesses`: the shell has a child process, in the foreground or a background job.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub fn has_child_processes(&self) -> bool {
        match &self.backend {
            PtyBackend::Local(_) => std::fs::read_to_string(format!("/proc/{0}/task/{0}/children", self.pid)).is_ok_and(|children| !children.trim().is_empty()),
            #[cfg(target_os = "android")]
            PtyBackend::Termux(_) => false,
        }
    }

    /// node-pty `process` (pty.cc `pty_getproc` on Linux): the first argument of the foreground process group leader.
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub fn foreground_process(&self) -> Option<String> {
        let master = match &self.backend {
            PtyBackend::Local(master) => master,
            #[cfg(target_os = "android")]
            PtyBackend::Termux(_) => return Some("termux".to_owned()),
        };
        // SAFETY: the master fd is open while `self` lives.
        let group = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
        if group <= 0 {
            return None;
        }
        let cmdline = std::fs::read(format!("/proc/{group}/cmdline")).ok()?;
        let name = cmdline.split(|byte| *byte == 0).next()?;
        Some(String::from_utf8_lossy(name).into_owned())
    }

    /// node-pty `process` (pty.cc `pty_getproc`): the name of the terminal's foreground process group leader.
    #[cfg(target_os = "macos")]
    pub fn foreground_process(&self) -> Option<String> {
        let PtyBackend::Local(master) = &self.backend;
        // SAFETY: the master fd is open while `self` lives.
        let group = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
        if group <= 0 {
            return None;
        }
        // SAFETY: proc_bsdinfo is integers and byte arrays, valid when zeroed.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as i32;
        // SAFETY: `info` is writable for `size` bytes.
        let read = unsafe { libc::proc_pidinfo(group, libc::PROC_PIDTBSDINFO, 0, (&mut info as *mut libc::proc_bsdinfo).cast(), size) };
        if read != size {
            return None;
        }
        // SAFETY: the kernel NUL-terminates `pbi_comm` (proc_pidbsdinfo), and `read == size` says it filled `info`.
        let name = unsafe { CStr::from_ptr(info.pbi_comm.as_ptr()) };
        Some(name.to_string_lossy().into_owned())
    }

    /// The current directory of the shell (terminalProcess.ts `getCwd`, which reads `/proc/<pid>/cwd` on Linux).
    #[cfg(any(target_os = "linux", target_os = "android"))]
    pub fn cwd(&self) -> Option<String> {
        match &self.backend {
            PtyBackend::Local(_) => std::fs::read_link(format!("/proc/{}/cwd", self.pid)).ok().map(|path| path.to_string_lossy().into_owned()),
            #[cfg(target_os = "android")]
            PtyBackend::Termux(_) => None,
        }
    }

    /// The current directory of the shell (terminalProcess.ts `getCwd`, which asks `lsof` on macOS).
    #[cfg(target_os = "macos")]
    pub fn cwd(&self) -> Option<String> {
        // SAFETY: proc_vnodepathinfo is integers and byte arrays, valid when zeroed.
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_vnodepathinfo>() as i32;
        // SAFETY: `info` is writable for `size` bytes.
        let read = unsafe { libc::proc_pidinfo(self.pid, libc::PROC_PIDVNODEPATHINFO, 0, (&mut info as *mut libc::proc_vnodepathinfo).cast(), size) };
        if read != size {
            return None;
        }
        // SAFETY: `vip_path` is MAXPATHLEN bytes, zeroed above, which the kernel filled with a NUL-terminated path.
        let path = unsafe { CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
        Some(path.to_string_lossy().into_owned())
    }
}

#[cfg(unix)]
impl Drop for Pty {
    fn drop(&mut self) {
        self.kill(libc::SIGHUP);
    }
}

#[cfg(all(unix, not(target_os = "android")))]
fn open_pty(cols: u16, rows: u16) -> io::Result<(OwnedFd, OwnedFd)> {
    let (mut master, mut slave) = (0, 0);
    let mut size = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: the fd and size pointers are locals; the name and termios arguments may be null.
    if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null_mut(), &mut size) } == -1 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: openpty succeeded, so both are open fds that nothing else owns.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    // pty.cc sets IUTF8 so the line discipline erases whole UTF-8 characters.
    // SAFETY: termios is integers and a byte array, valid when zeroed.
    let mut termios: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: the master fd is open; `termios` is a local the call fills.
    if unsafe { libc::tcgetattr(master.as_raw_fd(), &mut termios) } == 0 {
        termios.c_iflag |= libc::IUTF8;
        // SAFETY: the master fd is open; tcgetattr filled `termios`.
        unsafe { libc::tcsetattr(master.as_raw_fd(), libc::TCSANOW, &termios) };
    }
    for fd in [master.as_raw_fd(), slave.as_raw_fd()] {
        // SAFETY: both fds are open; F_SETFD takes an integer.
        unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) };
    }
    Ok((master, slave))
}

#[cfg(target_os = "android")]
fn open_pty(cols: u16, rows: u16) -> io::Result<(OwnedFd, OwnedFd)> {
    // SAFETY: `posix_openpt` opens `/dev/ptmx` and returns a new master fd or -1 on error.
    let master_raw = unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if master_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `master_raw` is a newly opened owned fd.
    let master = unsafe { OwnedFd::from_raw_fd(master_raw) };
    // SAFETY: `master.as_raw_fd()` is a valid PTY master fd.
    if unsafe { libc::grantpt(master.as_raw_fd()) } != 0 || unsafe { libc::unlockpt(master.as_raw_fd()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `master.as_raw_fd()` is an unlocked PTY master fd; `ptsname` returns a static NUL-terminated path.
    let slave_name = unsafe { libc::ptsname(master.as_raw_fd()) };
    if slave_name.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `slave_name` is a valid NUL-terminated device path returned by `ptsname`.
    let slave_raw = unsafe { libc::open(slave_name, libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC) };
    if slave_raw < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `slave_raw` is a newly opened owned fd.
    let slave = unsafe { OwnedFd::from_raw_fd(slave_raw) };
    let size = libc::winsize { ws_row: rows, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: `master` is open and `size` is a stack struct valid for the ioctl call.
    unsafe { libc::ioctl(master.as_raw_fd(), libc::TIOCSWINSZ, &size) };
    // SAFETY: termios is plain integers/bytes, valid when zeroed.
    let mut termios: libc::termios = unsafe { std::mem::zeroed() };
    // SAFETY: `master` is open and `termios` is filled by tcgetattr.
    if unsafe { libc::tcgetattr(master.as_raw_fd(), &mut termios) } == 0 {
        termios.c_iflag |= libc::IUTF8;
        // SAFETY: `master` is open and `termios` was populated by tcgetattr.
        unsafe { libc::tcsetattr(master.as_raw_fd(), libc::TCSANOW, &termios) };
    }
    Ok((master, slave))
}

/// node-pty windowsPtyAgent.ts `argsToCommandLine`: the file and its arguments quoted as the MSVC runtime parses
/// a command line.
#[cfg(any(windows, test))]
fn args_to_command_line(file: &str, args: &[String]) -> String {
    let mut result = String::new();
    for (index, arg) in std::iter::once(file).chain(args.iter().map(String::as_str)).enumerate() {
        if index > 0 {
            result.push(' ');
        }
        let (starts, ends) = (arg.starts_with('"'), arg.ends_with('"'));
        let lopsided = starts != ends;
        let unquoted = !starts && !ends;
        let quote = arg.is_empty() || (arg.contains(' ') || arg.contains('\t')) && arg.chars().count() > 1 && (lopsided || unquoted);
        if quote {
            result.push('"');
        }
        let mut backslashes = 0;
        for char in arg.chars() {
            match char {
                '\\' => backslashes += 1,
                '"' => {
                    result.push_str(&"\\".repeat(backslashes * 2 + 1));
                    result.push('"');
                    backslashes = 0;
                }
                char => {
                    result.push_str(&"\\".repeat(backslashes));
                    backslashes = 0;
                    result.push(char);
                }
            }
        }
        if quote {
            result.push_str(&"\\".repeat(backslashes * 2));
            result.push('"');
        } else {
            result.push_str(&"\\".repeat(backslashes));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::args_to_command_line;

    fn line(file: &str, args: &[&str]) -> String {
        args_to_command_line(file, &args.iter().map(|arg| arg.to_string()).collect::<Vec<_>>())
    }

    /// Each expected line is what node-pty 1.x lib/windowsPtyAgent.js `argsToCommandLine` returns for the same input.
    #[test]
    fn args_to_command_line_quotes_as_node_pty() {
        assert_eq!(line("file", &[]), "file");
        assert_eq!(line("file", &["foo"]), "file foo");
        assert_eq!(line("file", &["foo", "bar"]), "file foo bar");
        assert_eq!(line("file", &[""]), r#"file """#);
        assert_eq!(line("file", &["foo bar"]), r#"file "foo bar""#);
        assert_eq!(line("file", &["foo\tbar"]), "file \"foo\tbar\"");
        assert_eq!(line("file", &[r#""foo bar""#]), r#"file \"foo bar\""#);
        assert_eq!(line("file", &[r#"foo"bar"#]), r#"file foo\"bar"#);
        assert_eq!(line("file", &[r#""foo bar"#]), r#"file "\"foo bar""#);
        assert_eq!(line("file", &[r#"foo\bar"#]), r#"file foo\bar"#);
        assert_eq!(line("file", &[r#"foo\ bar\"#]), r#"file "foo\ bar\\""#);
        assert_eq!(line("file", &[r#"foo\"bar"#]), r#"file foo\\\"bar"#);
        assert_eq!(line("C:\\Program Files\\pwsh.exe", &["-NoLogo"]), r#""C:\Program Files\pwsh.exe" -NoLogo"#);
    }
}


#[cfg(target_os = "android")]
const TERMUX_BRIDGE_PY: &str = r#"import fcntl, os, pty, select, signal, socket, struct, sys, termios
port, token, cols, rows, cwd, shell = int(sys.argv[1]), sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), sys.argv[5], sys.argv[6]
shell_args = sys.argv[7:]
sock = socket.create_connection(("127.0.0.1", port), timeout=10)
sock.settimeout(None)
sock.sendall(f"RSCODE_PTY {token}\n".encode())
def send_frame(kind, payload):
    sock.sendall(struct.pack("!BI", kind, len(payload)) + payload)
def exit_code_from(status):
    return os.waitstatus_to_exitcode(status) if hasattr(os, "waitstatus_to_exitcode") else (status >> 8)
if cwd and os.path.isdir(cwd):
    try: os.chdir(cwd)
    except OSError: pass
pid, master = pty.fork()
if pid == 0:
    os.environ["TERM"] = "xterm-256color"
    os.environ["COLORTERM"] = "truecolor"
    os.environ["TERM_PROGRAM"] = "RSCode"
    os.execvp(shell, [shell] + shell_args)
fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
in_buf = bytearray()
sent_exit = False
try:
    while True:
        r, _, _ = select.select([master, sock], [], [], 0.25)
        if master in r:
            try: data = os.read(master, 65536)
            except OSError: data = b""
            if not data:
                try:
                    _, status = os.waitpid(pid, 0)
                    send_frame(4, struct.pack("!i", exit_code_from(status)))
                    sent_exit = True
                except OSError: pass
                break
            send_frame(1, data)
        if sock in r:
            chunk = sock.recv(65536)
            if not chunk: break
            in_buf.extend(chunk)
            while len(in_buf) >= 5:
                kind = in_buf[0]
                if kind == 1:
                    length = struct.unpack("!I", in_buf[1:5])[0]
                    if len(in_buf) < 5 + length: break
                    payload = bytes(in_buf[5:5+length]); del in_buf[:5+length]
                    os.write(master, payload)
                elif kind == 2:
                    c, rw = struct.unpack("!HH", in_buf[1:5]); del in_buf[:5]
                    fcntl.ioctl(master, termios.TIOCSWINSZ, struct.pack("HHHH", rw, c, 0, 0))
                    try: os.killpg(pid, signal.SIGWINCH)
                    except OSError: pass
                elif kind == 3:
                    sig = struct.unpack("!i", in_buf[1:5])[0]; del in_buf[:5]
                    try: os.killpg(pid, sig)
                    except OSError: pass
                else:
                    del in_buf[:5]
        wpid, status = os.waitpid(pid, os.WNOHANG)
        if wpid == pid:
            while True:
                r2, _, _ = select.select([master], [], [], 0.05)
                if master not in r2: break
                try:
                    d2 = os.read(master, 65536)
                    if not d2: break
                    send_frame(1, d2)
                except OSError: break
            send_frame(4, struct.pack("!i", exit_code_from(status)))
            sent_exit = True
            break
finally:
    if not sent_exit:
        try: os.killpg(pid, signal.SIGHUP)
        except OSError: pass
    for fn in (lambda: os.close(master), lambda: sock.close()):
        try: fn()
        except Exception: pass
"#;

#[cfg(target_os = "android")]
fn write_termux_frame(stream: &mut TcpStream, kind: u8, payload: &[u8]) -> io::Result<()> {
    let len = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let mut header = [0u8; 5];
    header[0] = kind;
    header[1..5].copy_from_slice(&len.to_be_bytes());
    stream.write_all(&header)?;
    stream.write_all(payload)
}

#[cfg(target_os = "android")]
fn write_termux_resize(stream: &mut TcpStream, cols: u16, rows: u16) -> io::Result<()> {
    let mut frame = [0u8; 5];
    frame[0] = 2;
    frame[1..3].copy_from_slice(&cols.to_be_bytes());
    frame[3..5].copy_from_slice(&rows.to_be_bytes());
    stream.write_all(&frame)
}

#[cfg(target_os = "android")]
fn run_termux_bridge_session(
    listener: TcpListener,
    expected_token: String,
    client: Arc<Mutex<TermuxClient>>,
    events: UnboundedSender<PtyEvent>,
) {
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                if client.lock().is_ok_and(|g| g.closed) {
                    return;
                }
                if Instant::now() >= deadline {
                    let msg = b"\r\n[RSCode] Timed out waiting for Termux PTY bridge.\r\nMake sure:\r\n  1. Termux is installed with python3 (`pkg install python`)\r\n  2. ~/.termux/termux.properties has `allow-external-apps = true`\r\n  3. Tap DBG -> Termux to grant RUN_COMMAND permission\r\n";
                    let _ = events.unbounded_send(PtyEvent::Data(msg.to_vec()));
                    let _ = events.unbounded_send(PtyEvent::Exit(Some(1)));
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(err) => {
                let msg = format!("\r\n[RSCode] Termux bridge accept error: {err}\r\n");
                let _ = events.unbounded_send(PtyEvent::Data(msg.into_bytes()));
                let _ = events.unbounded_send(PtyEvent::Exit(Some(1)));
                return;
            }
        }
    };

    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let expected = format!("RSCODE_PTY {expected_token}\n");
    let mut hello = Vec::with_capacity(expected.len());
    let mut byte = [0u8; 1];
    while hello.len() < expected.len() + 16 {
        match stream.read(&mut byte) {
            Ok(1) => {
                hello.push(byte[0]);
                if byte[0] == b'\n' {
                    break;
                }
            }
            _ => break,
        }
    }
    if hello != expected.as_bytes() {
        let _ = events.unbounded_send(PtyEvent::Data(b"\r\n[RSCode] Invalid Termux PTY handshake.\r\n".to_vec()));
        let _ = events.unbounded_send(PtyEvent::Exit(Some(1)));
        return;
    }
    let _ = stream.set_read_timeout(None);

    let Ok(mut writer) = stream.try_clone() else {
        let _ = events.unbounded_send(PtyEvent::Exit(Some(1)));
        return;
    };
    if let Ok(mut guard) = client.lock() {
        if guard.closed {
            return;
        }
        if let Some((c, r)) = guard.pending_resize.take() {
            let _ = write_termux_resize(&mut writer, c, r);
        }
        let pending = std::mem::take(&mut guard.pending_writes);
        for chunk in pending {
            let _ = write_termux_frame(&mut writer, 1, &chunk);
        }
        guard.writer = Some(writer);
    }

    let mut exit_code: Option<i32> = None;
    let mut header = [0u8; 5];
    while stream.read_exact(&mut header).is_ok() {
        let kind = header[0];
        let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
        if len > 4 * 1024 * 1024 {
            break;
        }
        let mut payload = vec![0u8; len];
        if len > 0 && stream.read_exact(&mut payload).is_err() {
            break;
        }
        match kind {
            1 => {
                if events.unbounded_send(PtyEvent::Data(payload)).is_err() {
                    break;
                }
            }
            4 if payload.len() == 4 => {
                exit_code = Some(i32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]));
                break;
            }
            _ => {}
        }
    }
    if let Ok(mut guard) = client.lock() {
        guard.closed = true;
        guard.writer = None;
    }
    let _ = events.unbounded_send(PtyEvent::Exit(exit_code));
}
