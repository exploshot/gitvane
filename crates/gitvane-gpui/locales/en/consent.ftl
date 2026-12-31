consent-title = Deploy GitVane to the remote host?
consent-preparing = Preparing the deployment preview…
consent-approve = Approve
consent-decline = Decline
consent-host = Host
consent-user = User
consent-port = Port
consent-host-key = Host key
consent-proxy-command = Proxy command
consent-proxy-jump = Proxy jump
consent-artifact = Daemon
consent-resources = Resource files
consent-staging = Staging path
consent-prepare-failed = Could not prepare the deployment preview
consent-approve-failed = Could not record the deployment approval
consent-decline-failed = Could not decline the deployment
consent-cleanup-failed = A remote session did not shut down cleanly
remote-known-hosts-unavailable = SSH known hosts are unavailable
remote-resources-unavailable = Remote deployment resources are unavailable
consent-protocol = Protocol version
consent-digest = SHA-256 digest
consent-size = Size
consent-copy-digest = Copy digest
consent-cleanup = Staging cleanup
consent-resource-prefix = Resource
consent-bytes = {$length ->
    [one] {$length} byte
   *[other] {$length} bytes
}
consent-cleanup-removed-and-may-remain = Staging files on the host are removed once the daemon starts. An interrupted upload can leave them for you to delete.
consent-cleanup-removed = Staging files on the host are removed automatically once the daemon launches.
consent-cleanup-may-remain = Staging files on the host are not guaranteed to be removed after launch, and an interrupted upload can leave the staging directory behind.
consent-cleanup-none = GitVane does not guarantee staging files are removed from the host at any point.
consent-remembered = GitVane asks again if its host key, the user or the daemon changes.
consent-one-connection = Its host key could not be read, so this approval is for this connection only and GitVane asks again next time.
consent-scope-line = Approving lets GitVane and the agents you start run commands on { $destination }. { $lifetime }
