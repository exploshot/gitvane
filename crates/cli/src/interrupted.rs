use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reach {
    pub command: &'static str,
    pub message: &'static str,
}

pub const PUSH: Reach = Reach {
    command: "push",
    message: "interrupted: the push may have reached the remote; run `gv fetch`, then `gv status`, \
        to see",
};
pub const FETCH: Reach = Reach {
    command: "fetch",
    message: "interrupted: the fetch may be incomplete; run `gv fetch` again, then `gv status`",
};
pub const PROVIDER: Reach = Reach {
    command: "provider",
    message: "interrupted: the provider may already have applied the change; check it there before \
        running the command again",
};
pub const STACK: Reach = Reach {
    command: "stack",
    message: "interrupted: branches may have been pushed and pull requests changed; run `gv fetch`, \
        then `gv status`, and check the pull requests before running the command again",
};

static REACHED: OnceLock<Reach> = OnceLock::new();
static ANSWERED: AtomicBool = AtomicBool::new(false);

pub fn take_answer() -> bool {
    !ANSWERED.swap(true, Ordering::SeqCst)
}

pub fn reaching(reach: Reach) {
    REACHED.get_or_init(|| reach);
}

pub fn reached() -> Option<Reach> {
    REACHED.get().copied()
}
