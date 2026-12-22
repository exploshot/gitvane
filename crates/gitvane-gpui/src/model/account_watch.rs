use std::collections::HashMap;
use std::hash::Hash;
use std::time::Duration;

pub const WATCH_REFRESH_WINDOW: Duration = Duration::from_secs(10);

pub type RefreshDispatch<K> = HashMap<K, (Duration, bool)>;

pub fn dispatch<K: Clone + Eq + Hash>(
    windows: &mut RefreshDispatch<K>,
    targets: Option<&[K]>,
    open: &[(K, bool)],
    now: Duration,
) -> Vec<usize> {
    windows.retain(|key, (until, pending)| {
        (*pending || now < *until) && open.iter().any(|(id, _)| id == key)
    });
    let mut syncs = Vec::new();
    for (index, (id, busy)) in open.iter().enumerate() {
        if open[..index].iter().any(|(previous, _)| previous == id) {
            continue;
        }
        let hinted = targets.is_none_or(|targets| targets.contains(id));
        if !hinted && !windows.get(id).is_some_and(|(until, pending)| *pending && now >= *until) {
            continue;
        }
        let (until, pending) = windows.entry(id.clone()).or_insert((now, false));
        if now < *until {
            *pending = true;
            continue;
        }
        *until = now + WATCH_REFRESH_WINDOW;
        *pending = *busy;
        if !busy {
            syncs.push(index);
        }
    }
    syncs
}

pub fn next_deadline<K>(windows: &RefreshDispatch<K>) -> Option<Duration> {
    windows.values().filter(|(_, pending)| *pending).map(|(until, _)| *until).min()
}
