# Security

## Report a vulnerability

Do not open a public issue. Use **Report a vulnerability** on the Security tab of this repository. Say what an attacker can do, which version or commit you used, and how to reproduce it. Do not include real tokens or private repository content.

Security fixes go to `main`. Before version 1.0 only the newest version gets them.

## What we treat as a vulnerability

- A repository, diff, pull request, comment or provider response that makes GitVane run a command, write outside the repository, or send data without authorization.
- A provider token that reaches a log, a file, an error message or a host it does not belong to.
- An agent that leaves its worktree or virtual machine, or that reaches credentials it was not given.
- Another user of the machine who can use the daemon socket.

Tokens are stored in the keychain of the operating system. Software that already runs as your user can read what you can read; that alone is not a vulnerability in GitVane.
