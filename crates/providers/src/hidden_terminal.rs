use std::io::{Error, Result};
use std::mem;
use std::os::fd::{AsRawFd, BorrowedFd, RawFd};
use std::ptr;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Mutex, MutexGuard};

use libc::{ECHO, ECHONL, SIGHUP, SIGINT, SIGQUIT, SIGTERM, TCSAFLUSH, TCSANOW, c_int};

const INTERRUPTING_SIGNALS: [c_int; 4] = [SIGINT, SIGTERM, SIGHUP, SIGQUIT];

static CONCEALED: AtomicPtr<Concealed> = AtomicPtr::new(ptr::null_mut());
static PROMPT: Mutex<()> = Mutex::new(());

struct Concealed {
    terminal: RawFd,
    shown: libc::termios,
    previous: Vec<(c_int, libc::sigaction)>,
}

impl Concealed {
    fn show(&self) -> c_int {
        unsafe { libc::tcsetattr(self.terminal, TCSANOW, &raw const self.shown) }
    }
}

pub(crate) struct HiddenTerminal<'fd> {
    concealed: &'static Concealed,
    _terminal: BorrowedFd<'fd>,
    _prompt: MutexGuard<'static, ()>,
}

impl<'fd> HiddenTerminal<'fd> {
    pub(crate) fn conceal(terminal: BorrowedFd<'fd>) -> Result<Self> {
        let prompt = match PROMPT.lock() {
            Ok(prompt) => prompt,
            Err(poisoned) => poisoned.into_inner(),
        };
        let descriptor = terminal.as_raw_fd();
        let mut shown = unsafe { mem::zeroed::<libc::termios>() };
        succeeded(unsafe { libc::tcgetattr(descriptor, &raw mut shown) })?;
        let previous = INTERRUPTING_SIGNALS
            .into_iter()
            .map(|signal| -> Result<(c_int, libc::sigaction)> {
                let mut action = unsafe { mem::zeroed::<libc::sigaction>() };
                succeeded(unsafe { libc::sigaction(signal, ptr::null(), &raw mut action) })?;
                Ok((signal, action))
            })
            .filter(|read| !matches!(read, Ok((_, action)) if action.sa_sigaction == libc::SIG_IGN))
            .collect::<Result<Vec<_>>>()?;
        let concealed: &'static Concealed =
            Box::leak(Box::new(Concealed { terminal: descriptor, shown, previous }));
        CONCEALED.store(ptr::from_ref(concealed).cast_mut(), Ordering::Release);
        let hidden = Self { concealed, _terminal: terminal, _prompt: prompt };
        let mut restoring = unsafe { mem::zeroed::<libc::sigaction>() };
        restoring.sa_sigaction = show_and_deliver as extern "C" fn(c_int) as usize;
        for (signal, _) in &concealed.previous {
            succeeded(unsafe { libc::sigaction(*signal, &raw const restoring, ptr::null_mut()) })?;
        }
        let mut silent = shown;
        silent.c_lflag = (silent.c_lflag & !ECHO) | ECHONL;
        succeeded(unsafe { libc::tcsetattr(descriptor, TCSAFLUSH, &raw const silent) })?;
        Ok(hidden)
    }
}

impl Drop for HiddenTerminal<'_> {
    fn drop(&mut self) {
        if let Err(error) = succeeded(self.concealed.show()) {
            tracing::warn!(%error, "the terminal echo was not restored");
        }
        for (signal, action) in &self.concealed.previous {
            unsafe { libc::sigaction(*signal, action, ptr::null_mut()) };
        }
        CONCEALED.store(ptr::null_mut(), Ordering::Release);
    }
}

extern "C" fn show_and_deliver(signal: c_int) {
    let Some(concealed) = (unsafe { CONCEALED.load(Ordering::Acquire).as_ref() }) else {
        return;
    };
    concealed.show();
    unsafe {
        for (number, action) in &concealed.previous {
            if *number == signal {
                libc::sigaction(signal, action, ptr::null_mut());
            }
        }
        libc::raise(signal);
    }
}

fn succeeded(status: c_int) -> Result<()> {
    if status == 0 { Ok(()) } else { Err(Error::last_os_error()) }
}
