# Headless E2E drivers

`make test-e2e-driver-fast` builds the Ubuntu 24.04 SSH container on the selected Dagger engine, injects a fresh SSH key, verifies pinned-host-key login and `git --version`, then stops the server. The build layer is cached; the first image build is separate from the runtime boot target.

`make test-e2e-driver-incus` creates an ephemeral Ubuntu 24.04 Incus VM through the remote HTTPS REST API. Set `INCUS_ENDPOINT`, `E2E_PUBLIC_KEY`, `INCUS_CA`, `INCUS_CERT`, and `INCUS_KEY` to the endpoint and local certificate files. The driver injects the public key in cloud-init before boot, waits for the guest and cloud-init, checks the installed key, creates a snapshot, and deletes the VM. The configured Incus project must permit VM creation and image pulls.

On a Linux host with a local Incus socket, run `python3 tools/e2e/drivers.py incus --public-key /path/to/key.pub` for the same VM lifecycle without Dagger. To run the Docker CLI driver locally, build `docker build -t gitvane-e2e-ssh:ubuntu24.04 tools/e2e` and then run `python3 tools/e2e/drivers.py docker --public-key /path/to/key.pub`. Keep the matching private key at `/path/to/key`; the Docker probe pins the container host key and verifies an authenticated SSH login and `git --version`.

NGG-281 owns repository generation under `tools/e2e/run-fixtures`. These lifecycle probes do not generate or mutate Git repositories. The NGG-280 suites can run the NGG-281 fixture tool after each driver starts its guest.
