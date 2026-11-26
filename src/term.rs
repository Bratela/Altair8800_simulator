//! Работа с терминалом Linux: raw-режим, неблокирующее чтение и сигнал SIGINT.

use std::sync::atomic::{AtomicBool, Ordering};

pub enum ReadResult {
    None,
    Eof,
    Data(usize),
}

/// Выставляется обработчиком SIGINT (Ctrl-C в окне с монитором).
pub static SIGINT_FLAG: AtomicBool = AtomicBool::new(false);

extern "C" fn on_sigint(_: libc::c_int) {
    SIGINT_FLAG.store(true, Ordering::Relaxed);
}

/// Ctrl-C в основном окне вызывает монитор, а не убивает эмулятор.
pub fn install_sigint() {
    unsafe {
        libc::signal(libc::SIGINT, on_sigint as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
}

/// Прочитать то, что уже доступно на дескрипторе, не блокируясь.
pub fn read_nonblock(fd: i32, buf: &mut [u8]) -> ReadResult {
    let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let r = unsafe { libc::poll(&mut pfd, 1, 0) };
    if r <= 0 || pfd.revents & (libc::POLLIN | libc::POLLHUP) == 0 {
        return ReadResult::None;
    }
    let n = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
    if n > 0 {
        ReadResult::Data(n as usize)
    } else if n == 0 {
        ReadResult::Eof
    } else {
        ReadResult::None
    }
}

pub struct Term {
    fd: i32,
    orig: Option<libc::termios>,
    pub is_tty: bool,
    /// Консоль вынесена в отдельный терминал: его не нужно «разрешать» при входе в монитор.
    separate: bool,
}

impl Term {
    pub fn new(fd: i32, separate: bool) -> Self {
        let mut t: libc::termios = unsafe { std::mem::zeroed() };
        let is_tty = unsafe { libc::isatty(fd) == 1 && libc::tcgetattr(fd, &mut t) == 0 };
        Term { fd, orig: if is_tty { Some(t) } else { None }, is_tty, separate }
    }

    /// Режим «терминала Altair»: без эха и буферизации строк, Ctrl-C уходит в гостя.
    pub fn raw(&mut self) {
        if let Some(orig) = self.orig {
            let mut t = orig;
            unsafe {
                libc::cfmakeraw(&mut t);
                t.c_oflag |= libc::OPOST; // \n -> \r\n для удобства
                libc::tcsetattr(self.fd, libc::TCSANOW, &t);
            }
        }
    }

    /// Вернуть обычный режим (для монитора в том же окне).
    pub fn cooked(&mut self) {
        if !self.separate {
            self.restore();
        }
    }

    fn restore(&mut self) {
        if let Some(orig) = self.orig {
            unsafe {
                libc::tcsetattr(self.fd, libc::TCSANOW, &orig);
            }
        }
    }
}

impl Drop for Term {
    fn drop(&mut self) {
        self.restore();
    }
}
