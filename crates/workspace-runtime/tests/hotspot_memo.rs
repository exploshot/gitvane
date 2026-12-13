use std::path::Path;
use std::process::Command;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use workspace_runtime::file_hotspots::FileHotspots;
use workspace_runtime::history_index::{HistoryAdmission, HistoryIndexService, HistoryOwner};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const COMMITS: usize = 6;
const CONCURRENT_READERS: usize = 4;
const SINCE: i64 = 0;
const SETTLE: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(20);

fn git(path: &Path, arguments: &[&str]) {
    let output = Command::new("git").arg("-C").arg(path).args(arguments).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_and_repeated_hotspot_reads_analyse_history_once() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().canonicalize().unwrap();
    git(&path, &["init", "-b", "main"]);
    git(&path, &["config", "user.name", "Hotspot fixture"]);
    git(&path, &["config", "user.email", "hotspot@example.test"]);
    for index in 0..COMMITS {
        std::fs::write(path.join("hot.txt"), format!("revision {index}\n{}", "line\n".repeat(20)))
            .unwrap();
        git(&path, &["add", "hot.txt"]);
        git(&path, &["commit", "-m", &format!("commit {index}")]);
    }
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).unwrap(),
            &path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let completed = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&completed);
    let service = Arc::new(HistoryIndexService::new(
        Arc::new(store::open_in_memory().unwrap()),
        Arc::clone(&scope),
        GitScheduler::new(Default::default()).unwrap(),
        tokio::runtime::Handle::current(),
        Arc::new(move |progress| {
            if progress.is_complete {
                observed.store(progress.indexed_count as usize, Ordering::Release);
            }
            Ok(())
        }),
    ));
    let admission = HistoryAdmission::new(
        Arc::clone(&scope),
        Arc::new(scope.admit(&path).unwrap()),
        HistoryOwner::in_process(),
    )
    .unwrap();
    let repository = path.to_str().unwrap().to_owned();
    service.start_admitted_history(repository.clone(), None, admission.clone(), false).unwrap();
    tokio::time::timeout(SETTLE, async {
        while completed.load(Ordering::Acquire) < COMMITS {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    let readers: Vec<_> = (0..CONCURRENT_READERS)
        .map(|_| {
            let service = Arc::clone(&service);
            let admission = admission.clone();
            let repository = repository.clone();
            std::thread::spawn(move || {
                service.current_file_hotspots(&repository, &admission, SINCE, &|| Ok(())).unwrap()
            })
        })
        .collect();
    let results: Vec<FileHotspots> =
        readers.into_iter().map(|reader| reader.join().unwrap()).collect();
    assert!(results.iter().all(|result| matches!(result, FileHotspots::Available { .. })));
    service.current_file_hotspots(&repository, &admission, SINCE, &|| Ok(())).unwrap();
    assert_eq!(service.hotspot_analyses_for_test(), 1);
}
