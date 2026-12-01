#!/bin/sh
set -eu
git submodule update --init crates/providers/graphql/octokit
exec "$@"
