use std::io::{self, Write};
use std::mem::MaybeUninit;
use std::os::fd::RawFd;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct WatchEvent {
    pub fd: RawFd,
    pub eof: bool,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum Event {
    Tick,
    Watch(Vec<WatchEvent>),
    End,
    Enter,
    Interrupt,
    Escape,
    Backspace,
    Delete,
    Left,
    Right,
    AltLeft,
    AltRight,
    Up,
    Down,
    Home,
    LineEnd,
    Tab,
    BackTab,
    Text(String),
    Paste(String),
    Alt(u8),
    Ctrl(u8),
}

enum Byte {
    Value(u8),
    Watch(Vec<WatchEvent>),
    Tick,
    End,
}

pub(super) struct Terminal {
    fd: RawFd,
    output_fd: RawFd,
    owned_fd: bool,
    saved: libc::termios,
    raw: libc::termios,
}

pub(super) struct TerminalOutput {
    fd: RawFd,
}

impl Write for TerminalOutput {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        loop {
            let count = unsafe { libc::write(self.fd, buf.as_ptr().cast(), buf.len()) };
            if count >= 0 {
                return Ok(count as usize);
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn viewport(fd: RawFd) -> (usize, usize) {
    let mut value = MaybeUninit::<libc::winsize>::uninit();
    // TIOCGWINSZ initializes winsize on success.
    if unsafe { libc::ioctl(fd, libc::TIOCGWINSZ, value.as_mut_ptr()) } == -1 {
        return (80, 24);
    }
    let value = unsafe { value.assume_init() };
    let columns = if value.ws_col > 0 {
        value.ws_col.into()
    } else {
        80
    };
    let rows = if value.ws_row > 0 {
        value.ws_row.into()
    } else {
        24
    };
    (columns, rows)
}

impl Terminal {
    pub(super) fn new(fd: RawFd) -> io::Result<Self> {
        Self::from_fds(fd, libc::STDERR_FILENO, false)
    }

    /// Open the controlling interactive terminal even when stdin/stdout are
    /// redirected through a pipeline (`a | b |> menu pick |> c | d`).
    pub(super) fn open_interactive() -> io::Result<Self> {
        let stdin_tty = unsafe { libc::isatty(libc::STDIN_FILENO) } == 1;
        let stderr_tty = unsafe { libc::isatty(libc::STDERR_FILENO) } == 1;
        if stdin_tty && stderr_tty {
            return Self::from_fds(libc::STDIN_FILENO, libc::STDERR_FILENO, false);
        }
        if stderr_tty && fd_is_rdwr(libc::STDERR_FILENO) {
            return Self::from_fds(libc::STDERR_FILENO, libc::STDERR_FILENO, false);
        }
        if stdin_tty && fd_is_rdwr(libc::STDIN_FILENO) {
            return Self::from_fds(libc::STDIN_FILENO, libc::STDIN_FILENO, false);
        }
        let tty_fd = unsafe { libc::open(c"/dev/tty".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if tty_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let output_fd = if stderr_tty {
            libc::STDERR_FILENO
        } else {
            tty_fd
        };
        match Self::from_fds(tty_fd, output_fd, true) {
            Ok(terminal) => Ok(terminal),
            Err(error) => {
                unsafe { libc::close(tty_fd) };
                Err(error)
            }
        }
    }

    fn from_fds(fd: RawFd, output_fd: RawFd, owned_fd: bool) -> io::Result<Self> {
        let mut saved = MaybeUninit::<libc::termios>::uninit();
        // The termios value is read only after tcgetattr initializes it.
        if unsafe { libc::tcgetattr(fd, saved.as_mut_ptr()) } == -1 {
            return Err(io::Error::last_os_error());
        }
        let saved = unsafe { saved.assume_init() };
        let mut raw = saved;
        unsafe { libc::cfmakeraw(&mut raw) };
        raw.c_cc[libc::VMIN] = 1;
        raw.c_cc[libc::VTIME] = 0;
        let terminal = Self {
            fd,
            output_fd,
            owned_fd,
            saved,
            raw,
        };
        terminal.set_raw(true)?;
        paste_mode_on(output_fd, true);
        Ok(terminal)
    }

    pub(super) fn output(&self) -> TerminalOutput {
        TerminalOutput { fd: self.output_fd }
    }

    pub(super) fn viewport(&self) -> (usize, usize) {
        viewport(self.fd)
    }

    fn set_raw(&self, enable: bool) -> io::Result<()> {
        let mode = if enable { &self.raw } else { &self.saved };
        loop {
            if unsafe { libc::tcsetattr(self.fd, libc::TCSANOW, mode) } == 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }

    pub(super) fn suspend(&self, output: &mut impl Write) -> io::Result<()> {
        self.leave(output)?;
        write!(output, "\r\n")?;
        output.flush()?;
        // Stop only the shell. Its parent restores foreground ownership before resuming.
        if unsafe { libc::raise(libc::SIGSTOP) } != 0 {
            return Err(io::Error::last_os_error());
        }
        self.resume(output)
    }

    pub(super) fn leave(&self, output: &mut impl Write) -> io::Result<()> {
        write!(output, "\x1b[?2004l")?;
        output.flush()?;
        self.set_raw(false)
    }

    pub(super) fn resume(&self, output: &mut impl Write) -> io::Result<()> {
        self.set_raw(true)?;
        write!(output, "\x1b[?2004h")?;
        output.flush()
    }

    fn byte(&self, timeout_ms: i32) -> io::Result<Byte> {
        self.byte_with_watches(timeout_ms, &[])
    }

    fn byte_with_watches(&self, timeout_ms: i32, watch_fds: &[RawFd]) -> io::Result<Byte> {
        let mut polls = Vec::with_capacity(1 + watch_fds.len());
        polls.push(libc::pollfd {
            fd: self.fd,
            events: libc::POLLIN,
            revents: 0,
        });
        for &fd in watch_fds {
            polls.push(libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
        }
        let ready =
            unsafe { libc::poll(polls.as_mut_ptr(), polls.len() as libc::nfds_t, timeout_ms) };
        if ready == 0 {
            return Ok(Byte::Tick);
        }
        if ready == -1 {
            let error = io::Error::last_os_error();
            return if error.kind() == io::ErrorKind::Interrupted {
                Ok(Byte::Tick)
            } else {
                Err(error)
            };
        }
        if polls[0].revents == 0 {
            let mut events = Vec::new();
            for entry in &polls[1..] {
                if entry.revents == 0 {
                    continue;
                }
                let eof = classify_watch_eof(entry.fd, entry.revents);
                events.push(WatchEvent { fd: entry.fd, eof });
            }
            if !events.is_empty() {
                return Ok(Byte::Watch(events));
            }
            return Ok(Byte::Tick);
        }
        let mut value = 0u8;
        // The read length equals the size of the single byte buffer.
        let count = unsafe { libc::read(self.fd, (&mut value as *mut u8).cast(), 1) };
        match count {
            0 => Ok(Byte::End),
            1 => Ok(Byte::Value(value)),
            _ => {
                let error = io::Error::last_os_error();
                match error.kind() {
                    io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock => Ok(Byte::Tick),
                    _ if error.raw_os_error() == Some(libc::EIO) => Ok(Byte::End),
                    _ => Err(error),
                }
            }
        }
    }

    pub(super) fn read_event(&self) -> io::Result<Event> {
        self.read_event_until(None)
    }

    pub(super) fn read_event_until(
        &self,
        deadline: Option<std::time::Instant>,
    ) -> io::Result<Event> {
        self.read_event_watching(deadline, &[])
    }

    pub(super) fn read_event_watching(
        &self,
        deadline: Option<std::time::Instant>,
        watch_fds: &[RawFd],
    ) -> io::Result<Event> {
        let timeout = deadline.map_or(50, |deadline| {
            let nanos = deadline
                .saturating_duration_since(std::time::Instant::now())
                .as_nanos();
            nanos.div_ceil(1_000_000).min(50) as i32
        });
        Ok(match self.byte_with_watches(timeout, watch_fds)? {
            Byte::Tick => Event::Tick,
            Byte::Watch(events) => Event::Watch(events),
            Byte::End => Event::End,
            Byte::Value(b'\r' | b'\n') => Event::Enter,
            Byte::Value(3) => Event::Interrupt,
            Byte::Value(b'\t') => Event::Tab,
            Byte::Value(8 | 127) => Event::Backspace,
            Byte::Value(27) => self.escape()?,
            Byte::Value(code @ 1..=26) => Event::Ctrl(code + b'a' - 1),
            Byte::Value(code @ 28..=31) => Event::Ctrl(code + 64),
            Byte::Value(byte) if byte >= 32 => Event::Text(self.text(byte)?),
            Byte::Value(_) => Event::Tick,
        })
    }

    fn text(&self, first: u8) -> io::Result<String> {
        let count = match first {
            0x00..=0x7f => 1,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => return Ok(format!("\\x{first:02x}")),
        };
        let mut bytes = vec![first];
        for _ in 1..count {
            match self.byte(50)? {
                Byte::Value(byte) => bytes.push(byte),
                Byte::Tick | Byte::End | Byte::Watch(_) => break,
            }
        }
        Ok(display_bytes(&bytes))
    }

    fn escape(&self) -> io::Result<Event> {
        let Some(introducer) = (match self.byte(30)? {
            Byte::Value(byte) => Some(byte),
            _ => None,
        }) else {
            return Ok(Event::Escape);
        };
        if !matches!(introducer, b'[' | b'O') {
            return Ok(Event::Alt(introducer));
        }
        let mut bytes = Vec::new();
        for _ in 0..24 {
            let Byte::Value(byte) = self.byte(30)? else {
                return Ok(Event::Escape);
            };
            bytes.push(byte);
            if (0x40..=0x7e).contains(&byte) {
                break;
            }
        }
        Ok(match bytes.as_slice() {
            b"A" => Event::Up,
            b"B" => Event::Down,
            b"C" => Event::Right,
            b"D" => Event::Left,
            b"H" | b"1~" | b"7~" => Event::Home,
            b"F" | b"4~" | b"8~" => Event::LineEnd,
            b"3~" => Event::Delete,
            b"Z" => Event::BackTab,
            b"1;5C" => Event::Alt(b'f'),
            b"1;3C" => Event::AltRight,
            b"1;5D" => Event::Alt(b'b'),
            b"1;3D" => Event::AltLeft,
            b"200~" => self.paste()?,
            _ => Event::Tick,
        })
    }

    fn paste(&self) -> io::Result<Event> {
        let mut bytes = Vec::new();
        loop {
            match self.byte(2000)? {
                Byte::Value(byte) => {
                    bytes.push(byte);
                    if bytes.ends_with(b"\x1b[201~") {
                        bytes.truncate(bytes.len() - 6);
                        break;
                    }
                }
                Byte::Tick | Byte::Watch(_) => break,
                Byte::End => return Ok(Event::End),
            }
        }
        Ok(Event::Paste(
            display_bytes(&bytes)
                .replace("\r\n", "\n")
                .replace('\r', "\n"),
        ))
    }
}

fn classify_watch_eof(fd: RawFd, revents: libc::c_short) -> bool {
    if (revents & (libc::POLLERR | libc::POLLNVAL)) != 0 {
        return true;
    }
    let mut avail: libc::c_int = 0;
    let fionread_ok = unsafe { libc::ioctl(fd, libc::FIONREAD, &mut avail) } == 0;
    if (revents & libc::POLLHUP) != 0 {
        // Keep delivering `readable` while unread bytes remain in a pipe/socket buffer.
        return !fionread_ok || avail <= 0;
    }
    if (revents & libc::POLLIN) != 0 && fionread_ok && avail == 0 {
        // Detect clean peer shutdown on stream Unix sockets where POLLIN fires without POLLHUP.
        let mut probe = 0u8;
        let peek = unsafe {
            libc::recv(
                fd,
                (&mut probe as *mut u8).cast(),
                1,
                libc::MSG_PEEK | libc::MSG_DONTWAIT,
            )
        };
        if peek == 0 {
            return true;
        }
    }
    false
}

impl Drop for Terminal {
    fn drop(&mut self) {
        paste_mode_on(self.output_fd, false);
        let _ = self.set_raw(false);
        if self.owned_fd {
            unsafe { libc::close(self.fd) };
        }
    }
}

fn fd_is_rdwr(fd: RawFd) -> bool {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    flags >= 0 && (flags & libc::O_ACCMODE) == libc::O_RDWR
}

fn paste_mode_on(fd: RawFd, enable: bool) {
    let bytes = if enable {
        b"\x1b[?2004h"
    } else {
        b"\x1b[?2004l"
    };
    // Send this directly so terminal-mode cleanup also works during unwinding.
    unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
}

fn display_bytes(bytes: &[u8]) -> String {
    let mut output = String::new();
    for chunk in bytes.utf8_chunks() {
        output.push_str(chunk.valid());
        for byte in chunk.invalid() {
            use std::fmt::Write;
            let _ = write!(&mut output, "\\x{byte:02x}");
        }
    }
    output
}
