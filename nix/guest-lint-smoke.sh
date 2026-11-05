set -eu

guestCommandPath="$1"
guestPathSmoke="$2"
for shellMode in -ec -elc; do
  env -i PATH="$guestCommandPath" PROOT_NO_SECCOMP=1 PROOT_TMP_DIR="${TMPDIR:-/tmp}" "$(command -v proot)" -R root \
    -b "$guestPathSmoke:/guest-path-smoke.sh" \
    /bin/sh "$shellMode" '. /guest-path-smoke.sh'
done

mkdir -p smoke-worktree/src smoke-worktree/node_modules/fixture-helper
mkdir -p smoke-user/bin
touch smoke-user/bin/git smoke-user/bin/user-layer-tool
chmod 0555 smoke-user/bin/git smoke-user/bin/user-layer-tool
test -L smoke-root/bin/cargo
test -L smoke-root/bin/cargo-clippy
test -L smoke-root/bin/cc
test -L smoke-root/bin/npm
test -L smoke-root/bin/nix
test -L smoke-root/bin/mksquashfs
env -i PROOT_NO_SECCOMP=1 PROOT_TMP_DIR="${TMPDIR:-/tmp}" "$(command -v proot)" -R smoke-root \
  -b "$PWD/root:/run/gitvane/layers/nix-builder" \
  /bin/sh -ec 'test ! -x /bin/nix-store'
cat > smoke-worktree/Cargo.toml <<'EOF'
[package]
name = "guest-lint-smoke"
version = "0.1.0"
edition = "2024"
build = "build.rs"
EOF
cat > smoke-worktree/Cargo.lock <<'EOF'
version = 4

[[package]]
name = "guest-lint-smoke"
version = "0.1.0"
EOF
cat > smoke-worktree/build.rs <<'EOF'
fn main() {
    println!("cargo:rustc-env=GUEST_BUILD_SCRIPT=ready");
}
EOF
cat > smoke-worktree/src/lib.rs <<'EOF'
pub fn answer() -> &'static str {
    env!("GUEST_BUILD_SCRIPT")
}
EOF
cat > smoke-worktree/package.json <<'EOF'
{"name":"guest-lint-smoke","version":"0.1.0","dependencies":{"fixture-helper":"1.0.0"},"scripts":{"lint":"node -e \"if (require('fixture-helper').answer !== 42) process.exit(1); require('fs').writeFileSync('npm-lint-ran', 'ok')\""}}
EOF
cat > smoke-worktree/node_modules/fixture-helper/package.json <<'EOF'
{"name":"fixture-helper","version":"1.0.0"}
EOF
cat > smoke-worktree/node_modules/fixture-helper/index.js <<'EOF'
exports.answer = 42
EOF
env -i PROOT_NO_SECCOMP=1 PROOT_TMP_DIR="${TMPDIR:-/tmp}" "$(command -v proot)" -R smoke-root -b "$PWD/smoke-worktree:/worktree" \
  -b "$PWD/layers/codex/root:/run/gitvane/layers/codex" \
  -b "$PWD/layers/claude-code/root:/run/gitvane/layers/claude-code" \
  -b "$PWD/layers/rust-toolchain/root:/run/gitvane/layers/rust-toolchain" \
  -b "$PWD/layers/nix-builder/root:/run/gitvane/layers/nix-builder" \
  -b "$PWD/smoke-user:/run/gitvane/layers/user" \
  /bin/sh -ec 'export HOME=/run/gitvane PATH="$2"; test -x /bin/nix-store; test "$(command -v git)" = /bin/git; test "$(command -v user-layer-tool)" = /run/gitvane/layers/user/bin/user-layer-tool; cd "$1"; cargo clippy --locked --offline -- -D warnings; npm ls --offline --all; npm run lint' sh /worktree "$guestCommandPath"
test -d smoke-worktree/target/debug/deps
test "$(cat smoke-worktree/npm-lint-ran)" = ok
