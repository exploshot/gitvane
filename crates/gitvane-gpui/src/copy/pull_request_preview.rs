pub const PREVIEW_TITLE_PREFIX: &str = "Preview of pull request #";
pub const PREVIEW_OPEN: &str = "Open preview";
pub const PREVIEW_OPEN_DEPLOYED: &str = "Open deployed preview";
pub const PREVIEW_DEPLOYED_FAILED: &str = "Could not look up the deployed preview";
pub const PREVIEW_APPROVE: &str = "Approve configuration";
pub const PREVIEW_ALLOW_HOSTS: &str = "Allow these hosts";
pub const PREVIEW_IMAGES_ALLOW: &str = "Allow registry hosts and download images";
pub const PREVIEW_IMAGES_DOWNLOAD: &str = "Download images";
pub const PREVIEW_IMAGES_CHECK: &str = "Look for new images";
pub const PREVIEW_IMAGES_DOWNLOADING: &str = "Downloading images";
pub const PREVIEW_EXPORT: &str = "Write preview.yaml";
pub const PREVIEW_START: &str = "Start";
pub const PREVIEW_STOP: &str = "Stop";
pub const PREVIEW_REFRESH: &str = "Refresh";
pub const PREVIEW_CLOSE: &str = "Close";
pub const PREVIEW_NO_CONFIGURATION: &str = "No preview configuration was found for this revision.";
pub const PREVIEW_APPROVAL_REQUIRED: &str =
    "Approve the proposed configuration to start the preview.";
pub const PREVIEW_INSTALL_PREFIX: &str = "Install: ";
pub const PREVIEW_START_PREFIX: &str = "Start: ";
pub const PREVIEW_READY_PREFIX: &str = "Ready route: ";
pub const PREVIEW_REVISION_PREFIX: &str = "Revision: ";
pub const PREVIEW_IMAGE_PREFIX: &str = "Image: ";
pub const PREVIEW_TOOLCHAIN_PREFIX: &str = "Toolchain: ";
pub const PREVIEW_PROJECT_ROOT_PREFIX: &str = "Project root: ";
pub const PREVIEW_PORT_PREFIX: &str = "Readiness port: ";
pub const PREVIEW_EGRESS_PREFIX: &str = "Network during install: ";
pub const PREVIEW_UNLISTED_HOSTS_WARNING: &str = "The install step also wants hosts that are not known package registries. Code from this pull request could send your source there.";
pub const PREVIEW_UNLISTED_HOST_PREFIX: &str = "Not a known registry: ";
pub const PREVIEW_HOSTS_REQUIRED: &str =
    "The configuration is approved. Allow the extra hosts to start the preview.";
pub const PREVIEW_REQUIREMENTS_PREFIX: &str = "Requirement (not granted): ";
pub const PREVIEW_REQUIREMENT_SEEDED: &str = " (seeds data)";
pub const PREVIEW_BROWSER_REQUIRED: &str =
    "This configuration does not allow the browser, so it cannot be started.";
pub const PREVIEW_ENDPOINT_PREFIX: &str = "Endpoint: ";
pub const PREVIEW_DROPPED_LOG_PREFIX: &str = "Dropped log bytes: ";
pub const PREVIEW_PHASE_PREPARING: &str = "Preparing";
pub const PREVIEW_PHASE_BUILDING_SERVICES: &str = "Building the backend services";
pub const PREVIEW_PHASE_INSTALLING: &str = "Installing";
pub const PREVIEW_PHASE_STARTING: &str = "Starting";
pub const PREVIEW_PHASE_RUNNING: &str = "Running";
pub const PREVIEW_PHASE_READY: &str = "Ready";
pub const PREVIEW_PHASE_FAILED: &str = "Failed";
pub const PREVIEW_PHASE_STOPPING: &str = "Stopping";
pub const PREVIEW_PHASE_STOPPED: &str = "Stopped";
pub const PREVIEW_FAILURE_WORKSPACE: &str = "The preview workspace could not be prepared.";
pub const PREVIEW_FAILURE_INSTALL: &str = "The install command failed.";
pub const PREVIEW_FAILURE_START: &str = "The start command failed.";
pub const PREVIEW_FAILURE_READINESS: &str = "The preview never became ready.";
pub const PREVIEW_FAILURE_GUEST: &str = "The preview guest failed.";
pub const PREVIEW_FAILURE_PORT: &str =
    "A port this preview needs is already in use. The log names it.";
pub const PREVIEW_FAILURE_SERVICE: &str = "A backend service did not start; the log names it.";
pub const PREVIEW_FAILURE_CLEANUP: &str = "The preview could not be cleaned up.";
pub const PREVIEW_FAILURE_UNKNOWN: &str = "The preview failed for an unknown reason.";
pub const PREVIEW_UNAVAILABLE_REPOSITORY: &str = "The repository is no longer available.";
pub const PREVIEW_UNAVAILABLE_PROJECT_ROOT: &str = "The preview project root is unavailable.";
pub const PREVIEW_UNAVAILABLE_PULL_REQUEST: &str = "This pull request is not synced locally.";
pub const PREVIEW_UNAVAILABLE_REVISION: &str = "The pull request revision changed. Sync and retry.";
pub const PREVIEW_UNAVAILABLE_CONFIGURATION: &str = "The preview configuration is unavailable.";
pub const PREVIEW_UNAVAILABLE_AUTHORIZATION: &str = "The preview needs authorization first.";
pub const PREVIEW_UNAVAILABLE_CAPACITY: &str = "Too many previews are running. Stop one first.";
pub const PREVIEW_UNAVAILABLE_SESSION: &str = "The preview session is no longer available.";
pub const PREVIEW_UNAVAILABLE_WORKSPACE: &str = "The preview workspace is unavailable.";
pub const PREVIEW_UNAVAILABLE_GUEST_RUNTIME: &str =
    "The preview guest is unavailable; stop the preview and start it again.";
pub const PREVIEW_UNAVAILABLE_GUEST_COMMAND: &str =
    "The preview command is unsupported; choose a command supported by the guest.";
pub const PREVIEW_PREFLIGHT_FAILED: &str =
    "The preview check failed; close the preview and open it again.";
pub const PREVIEW_PREFLIGHT_KVM: &str =
    "KVM is inaccessible; enable virtualization and grant this user read/write access to /dev/kvm.";
pub const PREVIEW_PREFLIGHT_USERNS: &str =
    "User namespaces are blocked; allow unprivileged user namespaces for GitVane.";
pub const PREVIEW_PREFLIGHT_APPARMOR: &str = "AppArmor isolation is unavailable; load the GitVane profiles in enforce mode; the .deb package does that with AppArmor 4 or newer.";
pub const PREVIEW_PREFLIGHT_ENTITLEMENT: &str = "The virtualization signature or entitlement could not be verified; use a signed GitVane build with the virtualization entitlement.";
pub const PREVIEW_PREFLIGHT_SCRATCH: &str =
    "The working folder for virtual machines cannot be used; change it in Settings, Sandboxing.";
pub const PREVIEW_PREFLIGHT_IMAGE: &str =
    "The preview guest image is not installed; install it to continue.";
pub const PREVIEW_PREFLIGHT_IMAGE_INVALID: &str =
    "The preview guest image failed verification; reinstall the guest image.";
pub const PREVIEW_PREFLIGHT_SIDECARS: &str =
    "Packaged preview resources are missing or invalid; reinstall GitVane with its sidecars.";
pub const PREVIEW_PREFLIGHT_ISOLATION: &str = "This system cannot isolate previews; GitVane needs pidfd, Landlock where AppArmor is off, and an ordinary user.";
pub const PREVIEW_PREFLIGHT_HYPERVISOR: &str =
    "Hardware virtualization is unavailable; use a Mac that supports virtualization.";
pub const PREVIEW_UNAVAILABLE_RUNNING: &str = "This preview is already running.";
pub const PREVIEW_UNAVAILABLE_START_COMMAND: &str =
    "GitVane does not know which command starts this project. Name it in .gitvane/preview.yaml.";
pub const PREVIEW_OPEN_BROWSER: &str = "Open in browser";
pub const PREVIEW_USE_CHECKOUT: &str = "Use the file from your checkout";
pub const PREVIEW_CHECKOUT_COMMANDS: &str =
    "Commands not from this revision: from your checkout or your own edit.";
pub const PREVIEW_CHECKOUT_APPROVAL_REQUIRED: &str = "These commands are not from this revision: they come from your checkout or your own edit. Approve them to start the preview.";
pub const PREVIEW_FAILURE_TIME_LIMIT: &str = "The preview reached its time limit of 60 minutes.";
pub const PREVIEW_UNAVAILABLE_STORAGE: &str = "Preview storage is unavailable.";
pub const PREVIEW_UNAVAILABLE_SERVICE_IMAGES: &str =
    "Download the images of the backend services first.";
pub const PREVIEW_UNAVAILABLE_SERVICE_GUEST_IMAGE: &str =
    "The installed guest image cannot run backend services; update it in Settings.";
pub const PREVIEW_UNAVAILABLE_SERVICE_SCRIPT_IMAGE: &str =
    "The installed guest image cannot run the project's start script; update it in Settings.";
pub const PREVIEW_UNAVAILABLE_SERVICE_MEMORY: &str =
    "Not enough memory is free to start the backend services.";
pub const PREVIEW_UNAVAILABLE_SERVICES_RUNNING: &str =
    "Another preview with backend services uses the same ports. Stop it, then start this one.";
pub const PREVIEW_BUSY: &str = "A preview is already in progress";
pub const PREVIEW_OPEN_FAILED: &str = "Could not open the preview";
pub const PREVIEW_APPROVE_FAILED: &str = "Could not approve the preview configuration";
pub const PREVIEW_ALLOW_HOSTS_FAILED: &str = "Could not allow the preview hosts";
pub const PREVIEW_IMAGES_FAILED: &str = "Could not download the preview images";
pub const PREVIEW_IMAGES_UNREADABLE: &str = "The service images cannot be read";
pub const PREVIEW_EXPORT_FAILED: &str = "Could not write .gitvane/preview.yaml";
pub const PREVIEW_EXPORT_EXISTS: &str =
    "This repository already has a preview configuration. Edit that file instead.";
pub const PREVIEW_EXPORT_REJECTED: &str = "The preview configuration is not valid.";
pub const PREVIEW_CONFIGURE: &str = "Edit configuration";
pub const PREVIEW_SETUP: &str = "Set up the backend";
pub const PREVIEW_SETUP_COMPOSE: &str = "Compose file";
pub const PREVIEW_SETUP_DOCKERFILE: &str = "Dockerfile for";
pub const PREVIEW_SETUP_VALUES: &str = "Values";
pub const PREVIEW_SETUP_SCRIPT: &str = "Start script";
pub const PREVIEW_SETUP_NO_SCRIPT: &str = "None";
pub const PREVIEW_SETUP_FOUND_IN: &str = "Found in";
pub const PREVIEW_SETUP_MISSING: &str = "Missing";
pub const PREVIEW_SETUP_CREATED: &str = "Created here";
pub const PREVIEW_SETUP_TAKEN: &str = "Taken from a file";
pub const PREVIEW_SETUP_REGISTRY: &str = "From a registry";
pub const PREVIEW_SETUP_CREATE: &str = "Create";
pub const PREVIEW_SETUP_TAKE_FILE: &str = "Take from a file…";
pub const PREVIEW_SETUP_FILE_PROMPT: &str = "Choose a file with NAME=value lines";
pub const PREVIEW_SETUP_NOTICE: &str = "The code of this pull request can read these values.";
pub const PREVIEW_SETUP_FAILED: &str = "Could not set up the preview backend";
pub const PREVIEW_CONFIGURE_HELP: &str = "Saved in .gitvane/preview.yaml in this checkout. Approve the changes before you start the preview.";
pub const PREVIEW_CONFIGURE_REMOVES_COMMENTS: &str =
    "Saving removes the comments from .gitvane/preview.yaml.";
pub const PREVIEW_CONFIGURE_READ_FAILED: &str = "Could not open the preview configuration";
pub const PREVIEW_CONFIGURE_SAVE: &str = "Save";
pub const PREVIEW_FIELD_START: &str = "Start command";
pub const PREVIEW_FIELD_INSTALL: &str = "Install command";
pub const PREVIEW_FIELD_PORT: &str = "Port";
pub const PREVIEW_FIELD_ENVIRONMENT: &str = "Environment names";
pub const PREVIEW_FIELD_START_PLACEHOLDER: &str = "npm run dev";
pub const PREVIEW_FIELD_INSTALL_PLACEHOLDER: &str = "npm ci";
pub const PREVIEW_FIELD_ENVIRONMENT_PLACEHOLDER: &str = "DATABASE_URL, API_URL";
pub const PREVIEW_CONFIGURE_FAILED: &str = "Could not save the preview configuration";
pub const PREVIEW_REJECTED_COMMAND: &str =
    "A command is not valid. Enter a program and its arguments, and close every quote.";
pub const PREVIEW_REJECTED_PORT: &str = "The port must be a number from 1 to 65535.";
pub const PREVIEW_REJECTED_ENVIRONMENT: &str =
    "The environment names are not valid. Use each name once, separated by commas.";
pub const PREVIEW_REJECTED_FILE: &str =
    ".gitvane/preview.yaml cannot be read. Correct the file in this checkout first.";
pub const PREVIEW_REJECTED_VERSION: &str =
    ".gitvane/preview.yaml was written for another version of GitVane.";
pub const PREVIEW_REJECTED_SIZE: &str = ".gitvane/preview.yaml is too large.";
pub const PREVIEW_START_FAILED: &str = "Could not start the preview";
pub const PREVIEW_STOP_FAILED: &str = "Could not stop the preview";
pub const PREVIEW_REFRESH_FAILED: &str = "Could not refresh the preview";
pub const PREVIEW_CLEAN: &str = "Retry cleanup";
pub const PREVIEW_AFTER: &str = "After";
pub const PREVIEW_BEFORE: &str = "Before";
pub const PREVIEW_BACK: &str = "Back in the preview";
pub const PREVIEW_FORWARD: &str = "Forward in the preview";
pub const PREVIEW_RELOAD: &str = "Reload the preview page";
pub const PREVIEW_VIEWPORT_PANEL: &str = "Panel width";
pub const PREVIEW_VIEWPORT_TABLET: &str = "Tablet";
pub const PREVIEW_VIEWPORT_PHONE: &str = "Phone";
pub const PREVIEW_DETAILS: &str = "Show preview details and logs";
pub const PREVIEW_LINK_FAILED: &str = "Could not open the link from the preview";
pub const PREVIEW_ROUTES_INCOMPLETE: &str = "Page list incomplete";
pub const PREVIEW_PLACE_UNREADABLE: &str = "Could not read the last preview page";
pub const PREVIEW_PLACE_SAVE_FAILED: &str = "Could not keep the last preview page";
pub const PREVIEW_PLACE_KEPT: &str = "Saved preview pages were not deleted";
pub const JOB_KEEPING_PREVIEW_PLACE: &str = "Keeping the preview page";
pub const PREVIEW_DYNAMIC_ROUTE_PREFIX: &str = "Dynamic page: ";
pub const PREVIEW_ROUTES_FAILED: &str = "Could not find the pages that show this file";
pub const JOB_FINDING_PREVIEW_PAGES: &str = "Finding pages that show the file";
pub const PREVIEW_COPY_CONFIGURATION: &str = "Use After configuration";
pub const PREVIEW_COPY_CONFIGURATION_FAILED: &str = "Could not copy the preview configuration";
pub const JOB_COPYING_PREVIEW_CONFIGURATION: &str = "Copying preview configuration";
pub const PREVIEW_PAGE_MISSING: &str = "Could not open the preview page";
pub const PREVIEW_PAGE_FAILED: &str = "The preview page did not load. Reload it to try again.";
pub const PREVIEW_PAGE_CRASHED: &str = "The preview page stopped working. Reload it to try again.";
pub const PREVIEW_PAGE_REFUSED: &str =
    "The preview tried to open another address, a new window or a download. GitVane blocked it.";
pub const PREVIEW_PAGE_UNSUPPORTED: &str =
    "The preview runs, but GitVane cannot show its page on this system yet.";
pub const PREVIEW_PAGE_OUTDATED: &str = "GitVane can show the preview page on macOS 13.3 or later with the latest Safari update. This Mac runs an older version.";
pub const PREVIEW_PAGE_BUILTIN_MISSING: &str = "This build of GitVane has no built-in page view.";
pub const PREVIEW_PAGE_BUILTIN_MISSING_OPENED_BROWSER: &str = "This build of GitVane has no built-in page view. GitVane opened the preview in the normal browser, without GitVane's network limits.";
pub const PREVIEW_PAGE_SANDBOX_REFUSED: &str =
    "The preview page could not be isolated, so GitVane did not show it here.";
pub const PREVIEW_PAGE_SANDBOX_REFUSED_OPENED_BROWSER: &str = "The preview could not be isolated here and was opened in your browser, without GitVane's network limits.";
pub const PREVIEW_COMPONENTS_FAILED: &str =
    "The preview runs, but GitVane could not read the components of its page.";
pub const PREVIEW_MAPPING_FAILED: &str =
    "The preview runs, but GitVane could not save which changed files its page shows.";
pub const PREVIEW_FILE_NEW: &str = "New in this pull request.";
pub const PREVIEW_FILE_REMOVED: &str = "Removed in this pull request.";
pub const PREVIEW_FILE_ABSENT: &str = "This file is not on the page shown.";
pub const PREVIEW_FILE_WITHOUT_COMPONENT: &str = "This file has no component to show.";
pub const PREVIEW_FILE_UNSUPPORTED: &str = "GitVane finds components only in development builds of React 18 or 19, Vue 3.4 or later, and Svelte 4 or 5.";
pub const PREVIEW_FILE_PREVIOUS: &str = "Show the previous place of this file";
pub const PREVIEW_FILE_NEXT: &str = "Show the next place of this file";
pub const PREVIEW_PAGE_UNRESTRICTED: &str =
    "The preview page was not opened because its network access could not be restricted.";
pub const PREVIEW_PAIR_REFUSED: &str = "Could not start the base and head previews together";
pub const PREVIEW_PAIR_CAPACITY: &str =
    "There is no room for two previews. Stop other previews, or start one side at a time.";
pub const JOB_RUNNING_PREVIEW: &str = "Pull request preview is active";
pub const JOB_OPENING_PREVIEW_PAGE: &str = "Opening preview page";
pub const JOB_STARTING_PREVIEW_PAIR: &str = "Starting base and head previews";
pub const JOB_OPENING_PREVIEW: &str = "Preparing pull request preview";
pub const JOB_APPROVING_PREVIEW: &str = "Approving preview configuration";
pub const JOB_ALLOWING_PREVIEW_HOSTS: &str = "Allowing preview hosts";
pub const JOB_DOWNLOADING_PREVIEW_IMAGES: &str = "Downloading preview service images";
pub const JOB_EXPORTING_PREVIEW: &str = "Writing preview configuration";
pub const JOB_READING_PREVIEW_CONFIGURATION: &str = "Reading preview configuration";
pub const JOB_CONFIGURING_PREVIEW: &str = "Saving preview configuration";
pub const JOB_STARTING_PREVIEW: &str = "Starting pull request preview";
pub const JOB_STOPPING_PREVIEW: &str = "Stopping pull request preview";
pub const JOB_REFRESHING_PREVIEW: &str = "Refreshing pull request preview";
pub const PREVIEW_BASE_TITLE_PREFIX: &str = "Base preview of pull request #";
pub const PREVIEW_COMPARE_TITLE: &str = "Compare base and head";
pub const PREVIEW_COMPARE: &str = "Compare";
pub const PREVIEW_COMPARE_REFRESH: &str = "Refresh comparison";
pub const PREVIEW_COMPARE_START: &str = "Start both";
pub const PREVIEW_COMPARE_CLOSE: &str = "Close comparison";
pub const PREVIEW_COMPARE_STALE: &str =
    "The pull request changed since this comparison was pinned. Refresh it.";
pub const PREVIEW_COMPARE_BASE_ABSENT: &str = "This pull request has no base revision to compare.";
pub const PREVIEW_COMPARE_BASE_PREFIX: &str = "Base: ";
pub const PREVIEW_COMPARE_HEAD_PREFIX: &str = "Head: ";
pub const JOB_LOADING_PREVIEW_COMPARISON: &str = "Loading preview comparison";
pub const PREVIEW_COMPARISON_FAILED: &str = "Could not load the preview comparison";

pub fn preview_open_route(route: &str) -> String {
    format!("Open {route}")
}

pub fn preview_file_position(position: usize, total: usize) -> String {
    format!("Place {position} of {total}")
}

pub fn preview_components_limited(limit: usize) -> String {
    format!("The page has many components. GitVane read the first {limit}.")
}

pub fn preview_comparison_hidden(count: usize) -> String {
    super::plural(count, "more changed path", "more changed paths")
}

pub const PREVIEW_MODAL_TITLE: &str = "Preview and comparison";
pub const PREVIEW_DISMISS: &str = "Close preview";
pub const PREVIEW_LOOKING: &str = "Looking for a local repository…";
pub const PREVIEW_NOT_LOCAL: &str = "Repository is not cloned here or could not be located.";
pub const PREVIEW_UNAVAILABLE: &str = "The preview is not available.";
pub const PREVIEW_FAILED: &str = "Could not prepare the preview";
pub const PREVIEW_FIELD_BACKEND_ADDRESS: &str = "Test backend address";
pub const PREVIEW_FIELD_BACKEND_ADDRESS_PLACEHOLDER: &str = "https://api.example.com";
pub const PREVIEW_FIELD_BACKEND_VARIABLE: &str = "Variable the frontend reads";
pub const PREVIEW_FIELD_BACKEND_VARIABLE_PLACEHOLDER: &str = "API_URL";
pub const PREVIEW_BACKEND_ABOUT: &[&str] = &[
    "The page in your browser calls this address itself.",
    "The server has to accept calls from the preview's address.",
];
pub const PREVIEW_BACKEND_PREFIX: &str = "Test backend: ";
pub const PREVIEW_REJECTED_BACKEND_ADDRESS: &str =
    "Use an https address, or http on localhost, without a user name or password";
pub const PREVIEW_REJECTED_BACKEND_VARIABLE: &str = "This variable name is not allowed";
