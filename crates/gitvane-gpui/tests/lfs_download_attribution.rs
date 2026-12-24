use std::sync::Arc;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{commit_row_selector, lfs_download_id};
use gitvane_gpui::jobs::JobOutcome;
use gitvane_gpui::model::{Anchoring, DiffLayout, DiffRow, TokenCache, flatten};
use gitvane_gpui::theme;
use gpui::TestAppContext;
use shared_types::{DiffBlob, DiffFile, LfsBlobStatus};
use tokio::runtime::Runtime;

use crate::{click_support, git_fixture, repository_mount, support};

fn binary_file(old: Option<DiffBlob>, new: Option<DiffBlob>) -> DiffFile {
    DiffFile {
        binary: true,
        old_blob: old,
        new_blob: new,
        ..crate::diff_support::file("asset.bin", Vec::new())
    }
}

fn not_downloaded(oid: &str, size: u64) -> DiffBlob {
    DiffBlob {
        working: None,
        oid: Some(oid.to_owned()),
        bytes: size,
        lfs: Some(LfsBlobStatus::NotDownloaded { size }),
    }
}

fn binary_row(files: &[Arc<DiffFile>]) -> DiffRow {
    let rows = flatten(
        files,
        &[],
        DiffLayout::Unified,
        Anchoring::Staging,
        &mut TokenCache::new(theme::REVIEW_PARSED_FILES_CAPACITY),
    );
    rows.into_iter()
        .find(|row| matches!(row, DiffRow::Binary { slice: 0, .. }))
        .expect("a binary row for a binary file")
}

#[test]
fn binary_row_attributes_each_missing_lfs_object_to_its_own_side() {
    let old = not_downloaded("old-object-oid", 111);
    let new = not_downloaded("new-object-oid", 222);
    let files = vec![Arc::new(binary_file(Some(old), Some(new)))];
    let DiffRow::Binary { notice, .. } = binary_row(&files) else {
        panic!("expected a binary row");
    };
    let old_target = notice.old.expect("the old side is missing its download target");
    let new_target = notice.new.expect("the new side is missing its download target");
    assert_eq!(old_target.oid, "old-object-oid");
    assert_eq!(old_target.bytes, 111);
    assert_eq!(new_target.oid, "new-object-oid");
    assert_eq!(new_target.bytes, 222);
}

#[test]
fn binary_row_does_not_offer_a_download_for_an_already_found_side() {
    let old = not_downloaded("missing-oid", 333);
    let new = DiffBlob { working: None, oid: Some("found-oid".to_owned()), bytes: 444, lfs: None };
    let files = vec![Arc::new(binary_file(Some(old), Some(new)))];
    let DiffRow::Binary { notice, .. } = binary_row(&files) else {
        panic!("expected a binary row");
    };
    assert_eq!(notice.old.map(|target| target.oid), Some("missing-oid".to_owned()));
    assert!(notice.new.is_none());
}

#[test]
fn one_click_on_the_second_of_two_identical_pictures_starts_the_download() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 19830\n",
        "a".repeat(64)
    );
    repository_mount::commit_files(
        &repository,
        &[("poster.png".to_owned(), pointer.clone()), ("poster-copy.png".to_owned(), pointer)],
        "poster",
    );
    let head = git_fixture::git(&repository, &["rev-parse", "HEAD"]);
    let blob = git_fixture::git(&repository, &["rev-parse", "HEAD:poster.png"]);
    let button = lfs_download_id(&format!("{blob}-after")).to_string();
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (_shell, dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    repository_mount::wait_until(window, "the commit row never rendered", |window| {
        support::bounds(window, commit_row_selector(&head)).is_some()
    });
    click_support::click(window, commit_row_selector(&head));
    repository_mount::wait_until(window, "the download button never rendered", |window| {
        support::bounds(window, button.clone()).is_some()
    });
    click_support::click(window, button.clone());
    let jobs = dashboard.read_with(&*window, |dashboard, _| dashboard.jobs().clone());
    repository_mount::wait_until(window, "the click never reached the download", |window| {
        jobs.read_with(&*window, |jobs, _| {
            jobs.finished().iter().any(|job| {
                job.label.as_ref() == copy::LFS_DOWNLOAD_JOB_LABEL
                    && job.outcome == JobOutcome::Failed
            })
        })
    });
}

#[test]
fn lfs_consent_keeps_its_size_and_escape_declines_each_kind() {
    use gitvane_gpui::{element_ids, organisms::LfsConsent};
    use gpui::prelude::*;
    use gpui::{Context, Render, Window, div};
    use shared_errors::{Error, LfsDownloadRefusal};
    use shared_types::{LfsDownloadRequest, LfsPreviewUse};
    use std::{cell::RefCell, rc::Rc};

    struct Dialog(LfsConsent);
    impl Render for Dialog {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().child(self.0.render(window, cx))
        }
    }

    let decisions = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&decisions);
    let on_decide: gitvane_gpui::atoms::ActionHandler<Option<LfsDownloadRequest>> =
        Rc::new(move |request, _| observed.borrow_mut().push(request));
    let request = LfsDownloadRequest {
        blob_oid: "a".repeat(40),
        remote_name: None,
        preview: LfsPreviewUse::Image,
        allow_server: None,
        allow_storage: None,
    };
    let error = Error::LfsDownload {
        host: Some("files.example.test".to_owned()),
        reason: LfsDownloadRefusal::RepositoryNamesOtherServer,
    };
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    support::install_shortcuts(&mut cx);
    let server_request = request.clone();
    let server_handler = Rc::clone(&on_decide);
    let (dialog, window) = cx.add_window_view(move |_, cx| {
        Dialog(LfsConsent::new(&error, &server_request, server_handler, cx).unwrap())
    });
    support::redraw(window);
    let server = support::bounds(window, element_ids::LFS_CONSENT_SELECTOR.to_owned()).unwrap();
    assert_eq!(f32::from(server.size.width), theme::LFS_CONSENT_WIDTH_PX);
    assert_eq!(f32::from(server.size.height), theme::LFS_CONSENT_HEIGHT_PX);
    window.simulate_keystrokes("escape");
    assert_eq!(decisions.borrow().as_slice(), &[None]);
    click_support::click(window, element_ids::LFS_CONSENT_ACCEPT_ID.to_owned());
    let accepted = decisions.borrow()[1].clone().unwrap();
    assert_eq!(accepted.allow_server.as_deref(), Some("files.example.test"));
    assert_eq!(accepted.allow_storage, None);

    let error = Error::LfsDownload {
        host: Some("storage.example.test".to_owned()),
        reason: LfsDownloadRefusal::StorageNeedsConsent,
    };
    dialog.update(window, |dialog, cx| {
        dialog.0 = LfsConsent::new(&error, &request, on_decide, cx).unwrap();
        cx.notify();
    });
    support::redraw(window);
    let storage = support::bounds(window, element_ids::LFS_CONSENT_SELECTOR.to_owned()).unwrap();
    assert_eq!(server.size, storage.size);
    window.simulate_keystrokes("escape");
    assert_eq!(decisions.borrow().last(), Some(&None));
    click_support::click(window, element_ids::LFS_CONSENT_ACCEPT_ID.to_owned());
    let accepted = decisions.borrow().last().unwrap().clone().unwrap();
    assert_eq!(accepted.allow_storage.as_deref(), Some("storage.example.test"));
    assert_eq!(accepted.allow_server, None);
    click_support::click(window, element_ids::LFS_CONSENT_CANCEL_ID.to_owned());
    assert_eq!(decisions.borrow().last(), Some(&None));
    assert_eq!(request.allow_server, None);
    assert_eq!(request.allow_storage, None);
}
