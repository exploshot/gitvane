use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use git_engine::{LfsFile, LfsObject, LfsPermission};
use gitvane_core::lfs_checkout::LfsQuestion;
use gitvane_gpui::atoms::ActionHandler;
use gitvane_gpui::element_ids::{commit_row_selector, lfs_download_id};
use gitvane_gpui::jobs::JobOutcome;
use gitvane_gpui::model::{Anchoring, DiffLayout, DiffRow, TextTables, TokenCache, flatten};
use gitvane_gpui::organisms::{CheckoutQuestion, LfsConsent};
use gitvane_gpui::shortcuts::CloseTab;
use gitvane_gpui::{copy, element_ids, theme};
use gpui::prelude::*;
use gpui::{Context, Render, TestAppContext, Window, div};
use shared_errors::{Error, LfsDownloadRefusal};
use shared_types::{DiffBlob, DiffFile, LfsBlobStatus, LfsDownloadRequest, LfsPreviewUse};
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
        &TextTables::default(),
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
                job.label.as_ref() == copy::LFS_DOWNLOAD_JOB_LABEL.as_str()
                    && job.outcome == JobOutcome::Failed
            })
        })
    });
}

#[test]
fn lfs_consent_keeps_its_size_and_escape_declines_each_kind() {
    struct Dialog(LfsConsent);
    impl Render for Dialog {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().child(self.0.render(window, cx))
        }
    }

    let decisions = Rc::new(RefCell::new(Vec::new()));
    let observed = Rc::clone(&decisions);
    let on_decide: ActionHandler<Option<LfsDownloadRequest>> =
        Rc::new(move |request, _| observed.borrow_mut().push(request));
    let request = LfsDownloadRequest {
        blob_oid: "a".repeat(40),
        remote_name: None,
        preview: Some(LfsPreviewUse::Image),
        allow_server: None,
        allow_storage: None,
        instead_of: None,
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
        Dialog(
            LfsConsent::new(
                &error,
                (Path::new("/work/files"), &server_request),
                server_handler,
                cx,
            )
            .unwrap(),
        )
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
        dialog.0 = LfsConsent::new(
            &error,
            (Path::new("/work/files"), &request),
            Rc::clone(&on_decide),
            cx,
        )
        .unwrap();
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
    let address = "https://files.example.test:8443/team/lfs";
    let workspace = Path::new("remote://build.example.test/work/files");
    let remembered = "https://old.example.test/team/lfs";
    let first = |reason| Error::LfsDownload { host: Some(address.to_owned()), reason };
    let changed = |is_inside| Error::LfsAddressChanged {
        address: address.to_owned(),
        remembered: remembered.to_owned(),
        is_inside,
    };
    let mut asked_kinds = 0;
    for (error, is_inside, instead_of) in [
        (first(LfsDownloadRefusal::RemoteNeedsConsent), false, None),
        (first(LfsDownloadRefusal::RemoteInsideNeedsConsent), true, None),
        (changed(false), false, Some(remembered)),
        (changed(true), true, Some(remembered)),
    ] {
        let handler = Rc::clone(&on_decide);
        let asked = (workspace, &request);
        dialog.update(window, |dialog, cx| {
            dialog.0 = LfsConsent::new(&error, asked, handler, cx).unwrap();
            cx.notify();
        });
        support::redraw(window);
        let shown = support::bounds(window, element_ids::LFS_CONSENT_SELECTOR.to_owned()).unwrap();
        assert_eq!(server.size, shown.size);
        click_support::click(window, element_ids::LFS_CONSENT_ACCEPT_ID.to_owned());
        let accepted = decisions.borrow().last().unwrap().clone().unwrap();
        assert_eq!(accepted.allow_server.as_deref(), Some(address));
        assert_eq!(accepted.allow_storage.as_deref(), is_inside.then_some(address));
        assert_eq!(accepted.instead_of.as_deref(), instead_of);
        let workspace = "remote://build/work";
        let text = match instead_of {
            Some(old) => copy::lfs_workspace_changed_body(address, old, is_inside, workspace),
            None => copy::lfs_workspace_consent_body(address, is_inside, workspace),
        };
        assert!(text.contains(address) && text.contains(workspace), "{text}");
        assert!(text.contains("remote computer"), "{text}");
        assert_eq!(text.contains("without a sign-in"), instead_of.is_some(), "{text}");
        assert_eq!(text.contains(remembered), instead_of.is_some(), "{text}");
        assert_eq!(text.contains("private network"), is_inside, "{text}");
        asked_kinds += 1;
    }
    assert_eq!(asked_kinds, 4);
    assert_eq!(request.allow_server, None);
    assert_eq!(request.allow_storage, None);
}

fn checkout_question(permission: LfsPermission, files: usize) -> CheckoutQuestion {
    let object = LfsObject::from_pointer(&"a".repeat(64), 9, Some(LfsPreviewUse::Uasset)).unwrap();
    let files = (0..files)
        .map(|number| LfsFile {
            path: format!("assets/large-{number}.bin").into(),
            blob_oid: "b".repeat(40),
            object: object.clone(),
        })
        .collect();
    CheckoutQuestion {
        repository: "/work/files".into(),
        question: LfsQuestion { permission, files },
    }
}

#[test]
fn a_checkout_question_keeps_its_size_and_answers_only_for_its_own_host_and_files() {
    struct Dialog(LfsConsent<CheckoutQuestion>);
    impl Render for Dialog {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().child(self.0.render(window, cx))
        }
    }
    let mut cx = TestAppContext::single();
    cx.update(gpui_component::init);
    support::install_shortcuts(&mut cx);
    let mut checked = 0;
    for (permission, files) in [
        (LfsPermission::Server("files.example.test".to_owned()), 1),
        (LfsPermission::Storage("storage.example.test".to_owned()), 250),
    ] {
        let decisions = Rc::new(RefCell::new(Vec::new()));
        let observed = Rc::clone(&decisions);
        let asked = checkout_question(permission, files);
        let shown = asked.clone();
        let on_decide: ActionHandler<Option<CheckoutQuestion>> =
            Rc::new(move |answer, _| observed.borrow_mut().push(answer));
        let (_dialog, window) =
            cx.add_window_view(move |_, cx| Dialog(LfsConsent::for_checkout(shown, on_decide, cx)));
        support::redraw(window);
        let bounds = support::bounds(window, element_ids::LFS_CONSENT_SELECTOR.to_owned()).unwrap();
        assert_eq!(f32::from(bounds.size.width), theme::LFS_CONSENT_WIDTH_PX);
        assert_eq!(f32::from(bounds.size.height), theme::LFS_CONSENT_HEIGHT_PX);
        window.simulate_keystrokes("escape");
        assert_eq!(decisions.borrow().as_slice(), &[None]);
        click_support::click(window, element_ids::LFS_CONSENT_ACCEPT_ID.to_owned());
        assert_eq!(decisions.borrow().as_slice(), &[None, Some(asked)]);
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[test]
fn a_second_host_is_asked_about_separately_after_the_first_answer() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[("readme".to_owned(), "base\n".to_owned())],
        "base",
    );
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let is_asking = |window: &mut gpui::VisualTestContext| {
        support::redraw(window);
        support::bounds(window, element_ids::LFS_CONSENT_SELECTOR.to_owned()).is_some()
    };
    assert!(!is_asking(window));
    let first = checkout_question(LfsPermission::Server("one.example.test".to_owned()), 1);
    let second = checkout_question(LfsPermission::Server("two.example.test".to_owned()), 1);
    shell.update(window, |shell, cx| {
        for asked in [first, second.clone(), second] {
            shell.ask_about_lfs(asked, cx);
        }
    });
    assert!(is_asking(window));
    click_support::click(window, element_ids::LFS_CONSENT_ACCEPT_ID.to_owned());
    assert!(is_asking(window), "the yes for the first host answered for the second");
    click_support::click(window, element_ids::LFS_CONSENT_CANCEL_ID.to_owned());
    assert!(!is_asking(window), "the same question was asked twice");
}

#[test]
fn closing_a_tab_drops_the_open_and_the_waiting_questions_of_its_repository() {
    let root = tempfile::tempdir().expect("root");
    let repository = repository_mount::init_repository(root.path());
    repository_mount::commit_files(
        &repository,
        &[("readme".to_owned(), "base\n".to_owned())],
        "base",
    );
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let (shell, _dashboard, window) = repository_mount::mount(&mut cx, &tokio, root.path());
    let is_asking = |window: &mut gpui::VisualTestContext| {
        support::redraw(window);
        support::bounds(window, element_ids::LFS_CONSENT_SELECTOR.to_owned()).is_some()
    };
    let open = repository.canonicalize().expect("path");
    let question = |host: &str, repository: &Path| CheckoutQuestion {
        repository: repository.to_path_buf(),
        ..checkout_question(LfsPermission::Server(host.to_owned()), 1)
    };
    shell.update(window, |shell, cx| {
        for host in ["one.example.test", "two.example.test"] {
            shell.ask_about_lfs(question(host, &open), cx);
        }
        shell.ask_about_lfs(question("three.example.test", Path::new("/work/other")), cx);
    });
    assert!(is_asking(window));
    window.dispatch_action(CloseTab);
    assert!(is_asking(window), "the question of another repository was dropped");
    click_support::click(window, element_ids::LFS_CONSENT_CANCEL_ID.to_owned());
    assert!(!is_asking(window), "a question of the closed repository was asked");
}
