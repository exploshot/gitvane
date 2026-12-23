use std::path::PathBuf;

const PROGRAM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/fake-op.sh");
const ACCOUNTS: &str =
    r#"[{"url":"my.1password.com","email":"ada@example.com","account_uuid":"ACCOUNT1"}]"#;
const VAULTS: &str = r#"[{"id":"vault1","name":"Private"}]"#;

pub struct FakeOp {
    directory: tempfile::TempDir,
}

impl Default for FakeOp {
    fn default() -> Self {
        let fake = Self { directory: tempfile::tempdir().unwrap() };
        std::os::unix::fs::symlink(PROGRAM, fake.program()).unwrap();
        fake.write("version", "2.30.0");
        fake.write("accounts", ACCOUNTS);
        fake.write("vaults", VAULTS);
        fake.write("saved", "{}");
        fake
    }
}

impl FakeOp {
    pub fn directory(&self) -> PathBuf {
        self.directory.path().to_owned()
    }

    pub fn program(&self) -> PathBuf {
        self.path("op")
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    pub fn write(&self, name: &str, line: &str) {
        std::fs::write(self.path(name), format!("{line}\n")).unwrap();
    }

    pub fn remove(&self, name: &str) {
        std::fs::remove_file(self.path(name)).unwrap();
    }

    pub fn recorded(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap()
    }

    pub fn has(&self, name: &str) -> bool {
        self.path(name).exists()
    }
}
