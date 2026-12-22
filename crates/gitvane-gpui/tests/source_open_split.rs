use std::rc::Rc;

use gitvane_gpui::element_ids::{
    SOURCE_CLONE_ID, SOURCE_DIALOG_CANCEL_ID, SOURCE_DIALOG_SELECTOR, SOURCE_MENU_ID,
    source_field_id,
};
use gitvane_gpui::messages::MessageCentre;
use gitvane_gpui::model::{SourceField, SourceForm, SourceKind, clone_directory_name};
use gpui::{Entity, TestAppContext, VisualTestContext};
use tokio::runtime::Runtime;

use crate::click_support;
use crate::idle_support;
use crate::shell_support;
use crate::support;

struct Mounted<'a> {
    messages: Entity<MessageCentre>,
    cx: &'a mut VisualTestContext,
}

fn mount<'a>(cx: &'a mut TestAppContext, tokio: &Runtime) -> Mounted<'a> {
    let parts =
        shell_support::mount_shell(cx, idle_support::idle_runtime(tokio), Rc::new(|_| {}), None);
    drop(parts.shell);
    drop(parts.dashboard);
    let mut mounted = Mounted { messages: parts.messages, cx: parts.cx };
    mounted.redraw();
    mounted
}

impl Mounted<'_> {
    fn redraw(&mut self) {
        support::redraw(self.cx);
    }

    fn present(&mut self, selector: &str) -> bool {
        support::bounds(self.cx, selector.to_owned()).is_some()
    }

    fn click(&mut self, selector: &str) {
        click_support::click(self.cx, selector.to_owned());
        self.redraw();
    }

    fn summaries(&mut self) -> Vec<String> {
        self.messages.read_with(&*self.cx, |messages, _| {
            messages.entries().iter().map(|entry| entry.summary.to_string()).collect()
        })
    }

    fn fields_present(&mut self, fields: &[SourceField]) -> usize {
        fields.iter().filter(|field| self.present(&source_field_id(field.slug()))).count()
    }
}

#[test]
fn the_clone_row_opens_a_three_field_dialog_that_cancel_closes() {
    let tokio = Runtime::new().expect("tokio runtime");
    let mut cx = TestAppContext::single();
    let mut mounted = mount(&mut cx, &tokio);
    assert!(!mounted.present(SOURCE_DIALOG_SELECTOR));
    mounted.click(SOURCE_MENU_ID);
    mounted.click(SOURCE_CLONE_ID);
    assert!(mounted.present(SOURCE_DIALOG_SELECTOR));
    assert!(!mounted.present(SOURCE_CLONE_ID));
    let clone_fields = SourceKind::Clone.fields();
    assert_eq!(clone_fields.len(), 3);
    assert_eq!(mounted.fields_present(clone_fields), clone_fields.len());
    mounted.click(SOURCE_DIALOG_CANCEL_ID);
    assert!(!mounted.present(SOURCE_DIALOG_SELECTOR));
    assert!(mounted.summaries().is_empty());
}

#[test]
fn the_clone_form_derives_the_destination_from_the_url_and_a_browsed_parent() {
    const URL: &str = "https://example.test/team/project.git";
    const PARENT: &str = "/work";
    assert_eq!(clone_directory_name(URL).as_deref(), Some("project"));
    assert_eq!(clone_directory_name(""), None);
    let mut form = SourceForm::new(SourceKind::Clone);
    assert!(form.clone_request().is_err());
    form.set_text(SourceField::Url, URL.to_owned());
    form.browsed(std::path::Path::new(PARENT));
    assert_eq!(form.text(SourceField::Destination), PARENT);
    assert_eq!(form.text(SourceField::Name), "project");
    assert!(form.clone_request().is_ok());
}

#[test]
fn the_remote_form_rejects_bad_users_and_paths_and_accepts_ipv6_hosts() {
    let remote = |host: &str, user: &str, path: &str| {
        let mut form = SourceForm::new(SourceKind::Remote);
        form.set_text(SourceField::Host, host.to_owned());
        form.set_text(SourceField::User, user.to_owned());
        form.set_text(SourceField::Path, path.to_owned());
        form.remote_uri().is_ok()
    };
    assert!(remote("example.test", "", "/srv/repo"));
    assert!(remote("example.test", "deploy", "/srv/repo"));
    assert!(remote("::1", "deploy", "/srv/repo"));
    assert!(!remote("example.test", "-oProxyCommand", "/srv/repo"));
    assert!(!remote("example.test", &"u".repeat(65), "/srv/repo"));
    assert!(!remote("example.test", "bad user", "/srv/repo"));
    assert!(!remote("example.test", "", "srv/repo"));
    assert!(!remote("example.test", "", "/srv/../repo"));
    assert!(!remote("example.test", "", "/srv/./repo"));
    assert!(!remote("example.test", "", &format!("/{}", "a".repeat(4096))));
}

#[test]
fn choosing_a_config_host_preserves_its_effective_user_and_allows_an_override() {
    let mut form = SourceForm::new(SourceKind::Remote);
    form.set_hosts(vec![shared_types::remote_connect::SshConfigHost {
        alias: "builder".to_owned(),
        hostname: Some("builder.example.test".to_owned()),
        user: Some("operator".to_owned()),
        port: None,
    }]);
    assert!(form.select_host(0));
    assert_eq!(form.text(SourceField::User), "operator");
    assert_eq!(form.directory_request("~").unwrap().user(), Some("operator"));
    form.set_text(SourceField::User, "reviewer".to_owned());
    assert_eq!(form.text(SourceField::User), "reviewer");
    assert_eq!(form.directory_request("~").unwrap().user(), Some("reviewer"));
    form.set_hosts(vec![shared_types::remote_connect::SshConfigHost {
        alias: "inherited".to_owned(),
        hostname: None,
        user: None,
        port: None,
    }]);
    assert!(form.select_host(0));
    assert_eq!(form.text(SourceField::User), "");
}
