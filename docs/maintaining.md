# Maintaining GitVane

## Verify a contribution

Nothing that reaches our secrets, our engines or our build caches runs by itself on a pull request. A maintainer starts the verification for one exact commit.

This run is only for the landing. Start it when the whole change has been read and you have decided to merge it. From then on it is our own code: `main` runs it on the same machines right after the merge. The first check of a contribution never happens here; see below.

- **Exact commit.** Name the full 40-character id of the commit you have read, never a branch or a short id. A new push needs a new reading.
- **Same commit on `main`.** Exactly this commit goes to `main`, as a fast-forward. The run refuses a commit that lacks something `main` has. After a squash, a rebase or when `main` has moved, start again with the new commit.
- **Only after the decision to merge.** The run writes into build caches that releases read. If the change is not merged after such a run, also when the run fails and the change is given up, treat these caches as untrusted until the owner has cleared them.
- **Who may start it.** The owner. When anyone else has write access, put an environment with the owner as required reviewer in front of the job first.

1. Read the diff on GitHub before checking it out. A pull request must not track `.envrc.local`, `CLAUDE.md`, `CLAUDE.local.md`, `AGENTS.override.md`, `GEMINI.md`, `.mcp.json`, `.env`, `.env.op`, `.env.dagger`, `.env.dagger.local`, `.env.guest-registry`, `.claude/`, `.codex/`, `.agents/`, `.gemini/`, `.cursor/`, `.direnv/`, `tools/shims/` or `tools/youtrack/`: a checkout would put them over your own and your shell or agent would run them. The run, the gate and the first check refuse these paths, after you have checked out. Read the whole change before you start anything. The commit brings its own `ci/` and `tools/ci/`, and the run gives them our secrets; only the workflow file comes from `main`. So read `ci/`, `tools/`, `Makefile`, `flake.nix`, `.envrc`, `nix/`, `.cargo/`, `.gitmodules`, every `build.rs`, every `Cargo.toml` and `.github/` first, then the tests, `Cargo.lock`, `flake.lock` and package lock files, and every changed download address, hash, container image and action version. A new dependency runs its build script on our runner.
2. Copy the full id of the commit you have read. Starting the run is your approval of this commit and no other:

   ```sh
   gh workflow run verify.yml --ref main -f commit=<full commit id> -f pull_request=<number>
   ```

   The run stops if the pull request ends at another commit by then. If a commit lacks the sign-off of its author, the run stops and tells the contributor in a comment.
3. Land the verified commit itself: `git push origin <full commit id>:main`. If `main` has moved in the meantime this push is refused: start again. Do not use the merge button, it makes a new commit that nobody verified.

The workflow file always comes from `main`, so a commit cannot start itself or skip the approval. It can change what the checks do, through its own `ci/` and `tools/ci/`: a green run is worth only as much as your reading of them. Its code also reaches the engine and the caches later runs and release builds use. A change to `verify.yml` takes effect only after it is on `main`. For a commit of our own, leave the `pull_request` input of the run out.

A green "Dagger verification" on a pull request proves nothing: anyone can add a job with that name. What counts is the deployment to the environment `verified`. A fork cannot record one. Anyone with write access can: a workflow of theirs with `deployments: write`, or the GitHub API. The record guards the owner against landing the wrong commit. What keeps everybody else off `main` is the second rule set, `owner-updates-main.json`: only the repository admin, on a personal repository the owner, can update `main`. Check a record someone else may have made against the run that `verify.yml` shows for that commit.

## The first check of a contribution

`.github/workflows/pr-checks.yml` runs on GitHub's hosted `ubuntu-latest` runners when someone opens or updates a pull request from a fork. A pull request from a branch of this repository does not start it: our own builds never use GitHub's machines. For a contributor from outside, each run waits for your approval (see the settings below). Look at the changed files first and never approve a run when the pull request touches `.github/`: approving starts every workflow the pull request brings, also one it has added for our own runners. It reads only `contents` and gets no secret, no environment and no access to our network or build machines: it provisions its own throwaway Dagger engine through Docker, the same way a workstation without `.env.dagger` does. Each job times out at 90 minutes; the 30 minute limit of our own runs stays as it is.

It runs at most eight jobs side by side: musl clippy, the credential attribute tests, format with the tool tests and licences, and clippy and the tests for five groups of packages. Every package of the workspace is in exactly one group, and `tools/ci/touched_lanes.py --packages` picks its test targets. Each job is sized for 4 CPUs, 15 GiB of memory and an empty cache, with two compile jobs. These times are not measured on GitHub's 4 CPU machines yet. Only this workflow passes `--outside-minutes`. The musl daemon tests and the root-only storage test run only through "Verify a contribution" above.

It is informational only, never the proof for landing: the pull request's own branch can change this very workflow file, so a green run here says nothing about code a maintainer has not yet read. "Verify a contribution" above remains the only gate that matters, and the only one GitHub's branch protection requires.

## Releases and backports

1. Set the version in `Cargo.toml` on `main`, at most once per version, and write what is new for users.
2. Run the full `make verify` on the exact commit that will carry the tag. It has to be green.
3. Push the tag, once: a `v*` tag cannot be moved or deleted. `v0.1.0-beta.1` and `v0.1.0-rc.1` are test versions of `0.1.0`; `v0.1.0` is the release. The tag push builds and checks both packages.
4. Make the draft: `gh workflow run desktop-bundles.yml --ref <tag> -f publish=true`. This run builds the packages again. The rule is in `tools/ci/release_draft.py`: a test version may come without Apple's paid signature and is marked as a pre-release, a release needs a notarized macOS app.
5. Download the files from the draft, compare them with `SHA256SUMS` and install them on a clean Mac and a clean Ubuntu.
6. Read the notes of the draft, correct them and publish.

**When a version is bad:** do not replace its files. Say so in its notes, fix the fault on `main` and publish the next version.

**Backports.** Before 1.0 only the newest version gets fixes. From 1.0 on:

- A branch `release/<major>.<minor>` is made only when a fix is needed there.
- The fix lands on `main` first and is then picked into the branch. Only fixes for security and data loss are picked.
- The same checks and the same release steps apply.
- `SECURITY.md` names the supported versions.

## Settings of the public repository

| Where | Setting |
| --- | --- |
| Actions, General | "Require approval for all external contributors". Approve only when the pull request does not touch `.github/`; see the section above. |
| Actions, General | Workflow permissions: read repository contents only |
| Security | Private vulnerability reporting: on. `SECURITY.md` sends people there |
| Environment `ci` | Deployment branches and tags: `main` and `v*`. Holds the secrets the workflows read from it |
| Environment `release` | Deployment tags: `v*`, a required reviewer. Holds the secrets of the publish job |
| Environment `verified` | Deployment branches: `main`. No secrets |
| Secrets, Actions | No repository secrets. They would reach every branch |
| Rules, branches | Apply both files in `.github/rulesets/`. Keep them apart: who may bypass a rule set bypasses every rule in it, and the proof rule has no bypass |
| Rules, tags | Restrict creating, updating and deleting tags `v*` to the owner. A `v*` tag starts a job on our runner with the secrets of `ci`, and anyone with write access could push one |

## The guard on our runners

A fork can add a workflow that names our runner. `tools/ci/runner_job_guard.sh` runs before the first step of every job. Unless the job comes from `main` or a `v*` tag, it kills the runner's worker process, because a hook that only fails does not stop steps with `if: always()`.

Install it on the runner, outside every work directory and owned by root:

```sh
install -o root -g root -m 755 tools/ci/runner_job_guard.sh /opt/runner-job-guard.sh
```

Set `ACTIONS_RUNNER_HOOK_JOB_STARTED=/opt/runner-job-guard.sh` in the environment of the runner. Name the script itself, not a wrapper: it kills the process that started it.

A refused job shows no reason on GitHub: no log and no message. The sign is a failure after a few seconds with no step run. Each refused job uses up a runner for about 40 seconds.
Use the runner label configured in `.github/workflows/verify.yml` in the trial below.

Try it on the real runner before it serves the public repository, and again after every update of the runner image:

1. Push a branch `guard-trial` with this file as `.github/workflows/guard-trial.yml`:

   ```yaml
   on:
     push:
       branches: [guard-trial]
   jobs:
     plain:
       runs-on: [<self-hosted-runner-label>]
       env:
         BASH_ENV: $(echo TRIAL-ENV-RAN >&2)
       steps:
         - run: echo TRIAL-STEP-RAN
         - if: always()
           run: echo TRIAL-ALWAYS-RAN
     container:
       runs-on: [<self-hosted-runner-label>]
       container: alpine
       steps:
         - if: always()
           run: echo TRIAL-CONTAINER-RAN
   ```

2. Both jobs must fail. None of the four `TRIAL-` texts may appear as output in the job logs or in the log of the runner itself; the log may repeat them only as part of the workflow text. No container was started.
3. The runner must be gone or idle, with no process left from the job.
4. Open a pull request from `guard-trial` after changing its trigger to `pull_request`, and expect the same.
5. Run `gh workflow run verify.yml --ref main` and see that it starts normally.
6. Delete the branch and close the pull request.

Any other result means the runner stays detached from the public repository.

A runner without docker fails the `container` job with `docker: command not found` before the guard runs. That stops the job, but says nothing about the guard. Repeat the trial before docker is added to the runner.
