# Where agents may run

GitVane starts coding agents only where you allow it. You decide this for each repository.

| Choice | What it means |
|---|---|
| **Not allowed** | No agent starts in this repository. |
| **On this computer** | The agent runs as you. It can read and change your files, use your keys and your network, change GitVane's own settings and approve its own requests. |
| **In a microVM** | The agent runs in a small virtual machine and works on a copy of the repository's files. This needs virtualization on this computer and a download. |

GitVane never switches between the last two on its own. If a microVM cannot start, the run fails with the reason.

A microVM on Linux needs hardware virtualization enabled and read/write access to `/dev/kvm` for your user. On macOS it needs hardware supported by the macOS Virtualization framework and a GitVane build signed with the virtualization entitlement. Both need the guest image and agent layers downloaded before a run can start. **On this computer** needs the agent program installed on that computer; it does not need KVM or macOS virtualization.

## Setting the choice

- **In the app:** open the settings of the repository and select **Agents**. GitVane also asks when you start an agent in a repository that has no choice yet.
- **On the command line:**

  ```
  gv repo settings get agents.runs
  gv repo settings set agents.runs not-allowed
  gv repo settings set agents.runs this-computer
  gv repo settings set agents.runs microvm
  ```

The choice is stored in your own GitVane data on this computer. Repository files, team documents, pull requests and remotes cannot set or change it. For a repository on another machine, set it on that machine.

A repository that already had agent runs in a microVM keeps **In a microVM** without a question.

## What agents may do through GitVane

GitVane offers agents tools of its own. In the settings of the repository, under **Agents**, you decide for each group:

| Group | Key | Start value |
|---|---|---|
| Read the repository: status, changes, files and search in the run's own copy | `read` | Allowed |
| Change the run's own copy: suggest how to resolve a conflict | `worktree` | Ask me |
| Reviews: draft a suggestion | `reviews` | Ask me |
| Tickets: suggest links in a team document | `tickets` | Ask me |
| Delivery: suggest the commit that is handed over | `delivery` | Ask me |

**Allowed** needs no answer. **Ask me** waits for your answer to each call. **Not allowed** refuses the call. The start values count once you have allowed agents in this repository. While agents are not allowed there, every tool is refused.

```
gv repo settings get agents.tools.read
gv repo settings set agents.tools.reviews allowed
gv repo settings set agents.tools.reviews ask-me
gv repo settings set agents.tools.delivery not-allowed
```

`gv` changes these settings only in a terminal, and `gv mcp` does not offer them. They are stored in your own GitVane data on this computer, never in the repository. A change counts for new runs. Agents that run now lose these tools until they start again.

**These settings and your approvals protect you only in a microVM.** An agent on this computer runs as you, so it can change them and answer its own requests.

## Web search by the model service

A web search or a web tool of the model service runs at the service, not in the microVM, so the network rules of the run do not see it and repository content can leave that way. It is **off** unless you turn it on for the repository:

```
gv repo settings get agents.web
gv repo settings set agents.web on
```

- **Codex signed in with a plan:** off tells Codex not to search. On lets it search. GitVane does not read this traffic, so it cannot enforce the switch against a program in the microVM that builds its own requests.
- **Runs paid with an API key:** they never use tools of the service, whatever the switch says. GitVane reads each request and also refuses web addresses and remote MCP servers in it.
- **Claude Code:** GitVane starts it without web tools either way. With a plan the traffic is not read.
- **Antigravity:** the switch does not apply. GitVane neither reads nor checks its traffic.

## On this computer

Choose this only for code and tasks you trust.

- Each run gets its own worktree. This avoids mix-ups with your checkout. **It does not protect you:** the agent can still reach everything you can reach.
- The agent program gets a short list of environment variables, such as `HOME`, `USER`, `SHELL`, the language settings and the certificate paths. Other variables of your session, for example tokens, are not passed on. Files with credentials in your home directory stay readable for the agent.
- An agent can leave Git hooks behind that later run as you, outside the agent run.
- When a run ends or you stop it, GitVane ends the program and the processes that belong to it. A program that the agent has detached from them can keep running.
- **After a crash of GitVane on macOS,** the agent keeps running until GitVane starts again. With an API key account, another user of this computer can take the address the agent uses in that time and receive the prompts and the value of this run, but not the key. On Linux the agent program ends together with GitVane; programs it started can keep running.

## Commits that were not made here

In a repository set to **On this computer**, agents and local checks run the code of the commit as you. GitVane therefore asks before the first run on a commit that it cannot recognize as yours. It recognizes commits that are on your own remote and commits you made on this computer.

The question can also appear for your own work, for example after a rebase or a cherry-pick that you have not pushed.

Confirm only a commit you have looked at. The confirmation is valid for that one commit:

```
gv repo confirm-fork <full commit id>
```

If you bring foreign code into a commit of your own, for example with a squash merge, GitVane does not ask.

## Runs without a choice

A run that was started without you waits in the queue until you choose where agents may run. The **Agents** view and `gv agent run list` show this as the reason.

## Model accounts

Agents use the model accounts from **Settings, Model providers**.

A subscription used in a microVM is signed in there by the official program itself. GitVane shows the page of the provider and, where needed, a code, and stores only the disk of the virtual machine. It does not read or copy the sign-in on this computer. One sign-in serves one run at a time; add another one for runs at the same time:

```
gv account model login --virtual-machine <account-id>
gv account model login --another <account-id>
```

When an account is paid by API key, GitVane asks once how agents may use it:

- **Subscription first, API key when it is at its limit or busy:** the key is charged only while the subscription cannot take the run.
- **Subscription only:** at the limit of the subscription, a run waits or ends with the reason. The key is used only when you choose it for a run.
- **API key first:** at the spending limit of the key, the run ends with the reason. It does not move to the subscription.

If you have only an API key account, the question is whether agents may use it at all: **Agents may use it** or **Only when I choose it for a run**. Without an answer the key is not used, unless you choose it for a run.

You can change the answer in the account settings or with:

```
gv account model list
gv account model automatic <account-id> <subscription-first|subscription-only|api-key-first>
```

GitVane does not hand the API key to the agent program. The program gets a value that is valid for this run only and an address on this computer. GitVane adds the key when it forwards the request.

Spending and tool limits cover requests that go through GitVane. **Without a microVM, the agent runs as you and can bypass those limits:** it can read keys from an unlocked key store on Linux, call services directly, or use `gv` to change the limits and repository settings. A cleaned environment and a separate worktree do not prevent this.
