set -eu

image="$1"
mkdir -p smoke-root smoke-worktree/src
debugfs -R "rdump / smoke-root" "$image"
test -L smoke-root/bin/cargo
test -L smoke-root/bin/cargo-clippy
test -L smoke-root/bin/npm
cat > smoke-worktree/Cargo.toml <<'EOF'
[package]
name = "guest-lint-smoke"
version = "0.1.0"
edition = "2024"
EOF
cat > smoke-worktree/Cargo.lock <<'EOF'
version = 4

[[package]]
name = "guest-lint-smoke"
version = "0.1.0"
EOF
cat > smoke-worktree/src/lib.rs <<'EOF'
pub fn answer() -> u8 {
    42
}
EOF
cat > smoke-worktree/package.json <<'EOF'
{"name":"guest-lint-smoke","version":"0.1.0","scripts":{"lint":"node -e \"require('fs').writeFileSync('npm-lint-ran', 'ok')\""}}
EOF
PROOT_NO_SECCOMP=1 proot -R smoke-root -b "$PWD/smoke-worktree:/worktree" \
  /bin/sh -ec 'export HOME=/run/gitvane PATH=/bin; cd "$1"; cargo clippy --locked --offline -- -D warnings; npm run lint' sh /worktree
test -d smoke-worktree/target/debug/deps
test "$(cat smoke-worktree/npm-lint-ran)" = ok
