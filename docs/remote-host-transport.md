# Remote repository transport

NGG-241 routes fetch, pull and push through the existing daemon connection and
its exact repository grant. The daemon uses the same authoritative worker lease
service as other mutations. A lost reply after dispatch is an unknown outcome;
it must be reconciled before repeating the operation.

Private SSH transport requires an SSH agent independently provisioned on the
remote host. Desktop credentials and the desktop SSH agent are never forwarded.
Before launching the daemon, the host operator creates a mode-0700
`~/.config/gitvane` directory and mode-0600 `transport-credentials.json`:

```json
{"version":1,"sshAgentSocket":"/run/user/1000/gitvane-agent/socket"}
```

Replace the example with the absolute socket path of the host user's agent.
The socket must be owned by that user and its immediate directory must be
owned by that user and not writable by group or others. Every directory component is opened without following symlinks and must be
root-owned or user-owned, without group/other writes. A root-owned sticky
directory is allowed only when its next child is user-owned mode 0700. Symlink
sockets and directory components are refused. The configuration file and its
parents use the daemon's existing private-file validation. Unknown fields,
unsupported versions and files exceeding 4096 bytes are refused.

The daemon requires `SSH_AUTH_SOCK` in its startup environment and a matching
configured socket. It snapshots the configured socket identity before starting
Tokio. Restart the daemon after replacing an agent socket or changing this
configuration. Transport never changes process environment per request. SSH
remote URLs must contain an explicit username. Host-key
verification remains enforced by the Git engine; configure the host's trusted
known-hosts entries independently.

Only a missing transport configuration disables authenticated host transport.
When the configuration exists, the daemon validates it before checking
`SSH_AUTH_SOCK`; an absent or different socket refuses startup. Local/public
operations that do not request credentials may still work without a transport
configuration. Missing credentials are returned as a typed, sanitized
host-credential refusal. This configuration does not provide private HTTPS
credentials. Agent keys, OAuth tokens and private key material do not belong in
this file or repository requests.

Automated fixture coverage does not replace a real authenticated remote-host
fetch/pull/push acceptance run. The daemon and desktop must both use protocol 36.
From protocol 17, a server answers a mismatched hello with a typed refusal naming
both versions; protocol 16 and older clients cannot decode it.
Protocol 21 adds the `flowAgentRunFailed` typed refusal for failed flow agents.
