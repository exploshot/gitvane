pub const DEPENDENCIES_OPEN: &str = "Dependencies";
pub const JOB_LOADING_DEPENDENCY_INVENTORY: &str = "Loading dependency inventory";
pub const JOB_MATCHING_DEPENDENCY_ADVISORIES: &str = "Checking dependencies for advisories";
pub const JOB_FETCHING_DEPENDENCY_RELEASES: &str = "Fetching dependency releases";
pub const JOB_LOADING_CACHED_DEPENDENCY_RELEASES: &str = "Loading cached dependency releases";
pub const JOB_COMPARING_DEPENDENCIES: &str = "Comparing dependency lockfiles";
pub const JOB_LOADING_DEPENDENCY_ORIGIN: &str = "Finding where the dependency entered";
pub const DEPENDENCY_INVENTORY_FAILED: &str = "Dependency inventory could not be loaded";
pub const DEPENDENCY_MATCHING_FAILED: &str = "Dependencies could not be checked for advisories";
pub const DEPENDENCY_LOCKFILE_NOTICE: &str = "Some dependencies were read without their lockfile";
pub const DEPENDENCY_MANIFEST_NOTICE: &str = "Some manifests could not be read";
pub const DEPENDENCY_LICENSE_NOTICE: &str = "Some licences could not be read";
pub const DEPENDENCY_OMISSION_NOTICE: &str = "Some dependencies were not read";
pub const DEPENDENCY_RELEASES_FAILED: &str = "Dependency releases could not be fetched";
pub const DEPENDENCY_POLICY_FAILED: &str = "Dependency update policy could not be evaluated";
pub const DEPENDENCY_COMPARE_FAILED: &str = "Lockfile comparison failed";
pub const DEPENDENCY_ORIGIN_FAILED: &str = "Dependency origin could not be found";
pub const DEPENDENCY_REVISION_HEAD: &str = "HEAD";
pub const DEPENDENCY_SEARCH_PLACEHOLDER: &str = "Search package or manifest";
pub const DEPENDENCY_FILTER_DIRECT: &str = "Direct";
pub const DEPENDENCY_FILTER_TRANSITIVE: &str = "Transitive";
pub const DEPENDENCY_FILTER_OUTDATED: &str = "Outdated";
pub const DEPENDENCY_FILTER_VULNERABLE: &str = "Vulnerable";
pub const DEPENDENCY_ECOSYSTEM_NPM: &str = "npm";
pub const DEPENDENCY_SIDEBAR_TOGGLE: &str = "Toggle sidebar";
pub const DEPENDENCY_SECTION_VIEW: &str = "View";
pub const DEPENDENCY_FACET_STATUS: &str = "Status";
pub const DEPENDENCY_FACET_ECOSYSTEM: &str = "Ecosystem";
pub const DEPENDENCY_FACET_MANIFEST: &str = "Manifest";
pub const DEPENDENCY_FACET_RELATION: &str = "Direct / transitive";
pub const DEPENDENCY_FACET_UP_TO_DATE: &str = "Up to date";
pub const DEPENDENCY_FACET_UNASSESSED: &str = "Not assessed";
pub const DEPENDENCY_FACET_UNASSESSED_OFFLINE: &str = "Not assessed (offline)";
pub const DEPENDENCY_FACET_UPDATE_TYPE: &str = "Update type";
pub const DEPENDENCY_FACET_UPDATE_PATCH: &str = "Patch";
pub const DEPENDENCY_FACET_UPDATE_MINOR: &str = "Minor";
pub const DEPENDENCY_FACET_UPDATE_MAJOR: &str = "Major";
pub const DEPENDENCY_CHIP_DIRECT_ONLY: &str = "Direct only";
pub const DEPENDENCY_CHIP_MAJOR_ONLY: &str = "Major only";
pub const DEPENDENCY_CLEAR_FILTERS: &str = "Clear filters";
pub const DEPENDENCY_FACET_NONE: &str = "None";
pub const DEPENDENCY_POLICIES_NONE: &str = "No active policies.";
pub const DEPENDENCY_POLICY_NEVER: &str = "no expiry";
pub const DEPENDENCY_POLICY_EXPIRED: &str = "expired";
pub const DEPENDENCY_POLICY_DEFER: &str = "defer";
pub const DEPENDENCY_POLICY_SKIP: &str = "skip";
pub const DEPENDENCY_POLICY_STAY: &str = "stay";
pub const DEPENDENCY_POLICY_WAIVER: &str = "waiver";
pub const DEPENDENCY_POLICIES_FAILED: &str = "Dependency policies could not be loaded";
pub const JOB_LOADING_DEPENDENCY_POLICIES: &str = "Loading dependency policies";
pub const DEPENDENCY_SECTION_DATA: &str = "Data";
pub const DEPENDENCY_SECTION_COOLDOWN: &str = "Cooldown";
pub const DEPENDENCY_COOLDOWN_HOLD: &str = "Hold new releases";
pub const DEPENDENCY_COOLDOWN_CARGO: &str = "Cargo";
pub const DEPENDENCY_COOLDOWN_NPM: &str = "npm";
pub const DEPENDENCY_COOLDOWN_BYPASS: &str = "Security fixes bypass";
pub fn dependency_cooldown_days(days: u32) -> String {
    format!("{days} d")
}
pub const DEPENDENCY_GROUP_BY_RISK: &str = "Group by risk";
pub const DEPENDENCY_COMPARE_REFS: &str = "Compare refs";
pub const DEPENDENCY_DATA_OFFLINE: &str = "offline";
pub const DEPENDENCY_DATA_NOT_CHECKED: &str = "not checked";
pub const DEPENDENCY_DATA_MANIFESTS: &str = "Manifests";
pub const DEPENDENCY_DATA_ADVISORIES: &str = "Advisories";
pub const DEPENDENCY_DATA_SCAN_MANIFESTS: &str = "Scan manifests";
pub const DEPENDENCY_DATA_REFRESH_ADVISORIES: &str = "Refresh advisories";
pub const DEPENDENCY_REF_BASE_LABEL: &str = "Base";
pub const DEPENDENCY_REF_HEAD_LABEL: &str = "Head";
pub const DEPENDENCY_REF_UNSET: &str = "Choose a ref";
pub const DEPENDENCY_REF_FILTER_PLACEHOLDER: &str = "Filter refs";
pub const DEPENDENCY_REF_EMPTY: &str = "No matching refs";
pub const DEPENDENCY_REF_SWAP: &str = "Swap base and head";
pub const DEPENDENCY_COLUMN_VERSIONS: &str = "Base \u{2192} Head";
pub const DEPENDENCY_COLUMN_CHANGE: &str = "Change";
pub const DEPENDENCY_DELTA_ADDED: &str = "Added";
pub const DEPENDENCY_DELTA_REMOVED: &str = "Removed";
pub const DEPENDENCY_DELTA_UPGRADED: &str = "Upgraded";
pub const DEPENDENCY_DELTA_DOWNGRADED: &str = "Downgraded";
pub const DEPENDENCY_DELTA_CHANGED: &str = "Changed";
pub const DEPENDENCY_DELTA_INTRODUCED_TITLE: &str = "Introduced at head";
pub const DEPENDENCY_DELTA_FIXED_TITLE: &str = "Fixed at head";
pub const DEPENDENCY_DELTA_CHANGELOG_TITLE: &str = "Changelog delta base \u{2192} head";
pub const DEPENDENCY_DELTA_NO_BASE: &str = "Not present in the base ref";
pub const DEPENDENCY_COMPARE_SAME_REF: &str = "Base and head are the same ref";
pub const DEPENDENCY_COMPARE_SAME_REF_DETAIL: &str = "Pick two different refs to see a diff.";
pub const DEPENDENCY_COMPARE_PICK_BASE: &str = "Choose a base ref";
pub const DEPENDENCY_COMPARE_PICK_BASE_DETAIL: &str =
    "Pick the revision to compare the head against in the sidebar.";
pub const DEPENDENCY_COMPARE_IDENTICAL: &str = "No dependency changes";
pub const DEPENDENCY_COMPARE_IDENTICAL_DETAIL: &str =
    "Base and head resolve to the same dependencies.";
pub const DEPENDENCY_DETAIL_TRANSITIVE: &str = "Transitive";
pub const DEPENDENCY_DETAIL_DIRECT: &str = "Direct";
pub const DEPENDENCY_DETAIL_EMPTY: &str = "Select a package";
pub const DEPENDENCY_DETAIL_EMPTY_DETAIL: &str =
    "Versions, advisories, changelog and policy appear here.";
pub const DEPENDENCY_OMITTED_TREE_LISTING: &str =
    "Packages omitted: the repository tree listing limit was reached";
pub const DEPENDENCY_OMITTED_INCLUDES: &str = "Some Python files named by -r or -c were not read";
pub const DEPENDENCY_OMITTED_SBOM: &str = "Some SBOM files were not read: there are too many";
pub const DEPENDENCY_OMITTED_DOCUMENTS: &str =
    "Packages omitted: the manifest and lockfile document limit was reached";
pub const DEPENDENCY_OMITTED_PACKAGES: &str =
    "Packages omitted: a package, version size or dependency depth limit was reached";
pub const DEPENDENCY_INVENTORY_EMPTY: &str = "No packages match these filters";
pub const DEPENDENCY_INVENTORY_EMPTY_DETAIL: &str = "Clear the search or the selected filters.";
pub const DEPENDENCY_INVENTORY_NONE: &str = "No dependency manifests at this revision";
pub const DEPENDENCY_INVENTORY_NONE_DETAIL: &str =
    "Supported are npm, crates.io, NuGet, PyPI, Go, Maven, Gradle, Conan, vcpkg and SBOM files.";
pub const DEPENDENCY_UNAVAILABLE_PATH: &str = "The repository path is missing or cannot be opened.";
pub const DEPENDENCY_UNAVAILABLE_REPOSITORY: &str =
    "Dependencies are unavailable for this repository.";
pub const DEPENDENCY_UNAVAILABLE_REVISION: &str =
    "This revision is not available in the local repository.";
pub const DEPENDENCY_UNAVAILABLE_DETAIL: &str = "Check the repository path and the ref names.";
pub const DEPENDENCY_ORIGIN_TITLE: &str = "Introduced in";
pub const DEPENDENCY_ORIGIN_ABSENT: &str = "No origin commit found";
pub const DEPENDENCY_ORIGIN_UNKNOWN: &str =
    "Origin unknown: the history could not be searched completely";
pub const DEPENDENCY_ORIGIN_UNAVAILABLE: &str = "Origin unavailable";
pub const DEPENDENCY_PARTIAL_TITLE: &str = "Dependency comparison is partial";
pub const DEPENDENCY_PARTIAL: &str = "Partial comparison: a read limit was reached";

pub fn dependency_introduced_chip(label: impl std::fmt::Display) -> String {
    format!("+{label}")
}

pub fn dependency_fixed_chip(label: impl std::fmt::Display) -> String {
    format!("\u{2212}{label}")
}

pub fn dependency_delta_base_had(version: &str) -> String {
    format!("Present in the base ref at {version}")
}

pub fn dependency_version_span(from: Option<&str>, to: Option<&str>) -> String {
    let side =
        |version: Option<&str>| version.map_or(DEPENDENCY_CELL_EMPTY, |version| version).to_owned();
    format!("{} \u{2192} {}", side(from), side(to))
}

pub fn dependency_manifest_section(manifest: &str, section: &str) -> String {
    format!("{manifest} · {section}")
}

pub fn dependency_delta_count(label: &str, count: usize) -> String {
    format!("{count} {label}")
}

pub fn dependency_release_batch_failed(batch: (usize, usize)) -> String {
    format!("{DEPENDENCY_RELEASES_FAILED} (batch {} of {})", batch.0, batch.1)
}

pub fn dependency_releases_failed(batch: (usize, usize), failed: usize, unstable: usize) -> String {
    format!(
        "{}: {}, {unstable} without a stable release",
        dependency_release_batch_failed(batch),
        super::plural(failed, "lookup failed", "lookups failed")
    )
}

pub fn dependency_origin_found(oid: &str, summary: &str, truncated: bool) -> String {
    if truncated { format!("or before {oid} {summary}") } else { format!("{oid} {summary}") }
}

pub fn dependency_data_manifests(count: usize) -> String {
    super::plural(count, "manifest", "manifests")
}

pub fn dependency_footer_count(shown: usize, total: usize) -> String {
    format!("{shown} of {total} packages")
}
pub const JOB_PREVIEWING_DEPENDENCY_CONFIG: &str = "Preparing project config preview";
pub const JOB_WRITING_DEPENDENCY_CONFIG: &str = "Writing project config";
pub const DEPENDENCY_CONFIG_PREVIEW_FAILED: &str = "Project config preview could not be built";
pub const DEPENDENCY_CONFIG_WRITE_FAILED: &str = "Project config could not be written";
pub const DEPENDENCY_CONFIG_OPEN: &str = "Write to project config…";
pub const DEPENDENCY_CONFIG_UNCHECKED: &str =
    "Available once the dependencies are checked for advisories";
pub const DEPENDENCY_CONFIG_TITLE: &str = "Write to project config";
pub const DEPENDENCY_CONFIG_PREVIEW_PILL: &str = "preview - nothing is written until you confirm";
pub const DEPENDENCY_CONFIG_REPLACES: &str = "merges into existing file";
pub const DEPENDENCY_CONFIG_EMPTY: &str = "Nothing to write for this tool";
pub const DEPENDENCY_CONFIG_NOTE_NO_PER_PACKAGE_DEFER: &str =
    "This tool has no per-package defer, so GitVane keeps per-package defers in its own store";
pub const DEPENDENCY_CONFIG_NOTE_DEFER_STAYS_IN_STORE: &str = "Time-bound defers stay in the GitVane store; only skip and stay on major become ignore entries";
pub const DEPENDENCY_CONFIG_NOTE_EXPIRY_HELD: &str = "cargo-deny has no expiry field, so GitVane holds the expiry and removes the entry when it lapses";
pub const DEPENDENCY_CONFIG_ACCEPTED_RISK: &str =
    "Accepted risks are left out: an ignore entry cannot end with the package version";
pub const DEPENDENCY_CONFIG_NOTE_UNVERIFIED_SYNTAX: &str =
    "Value syntax is not verified against the tool";
pub const DEPENDENCY_CONFIG_VERSION_CARGO: &str = "Cargo 1.100 or newer";
pub const DEPENDENCY_CONFIG_VERSION_PNPM: &str = "pnpm 10.16 or newer";
pub const DEPENDENCY_CONFIG_VERSION_NPM: &str = "npm 11.10 or newer";
pub const DEPENDENCY_CONFIG_VERSION_YARN: &str = "Yarn 4.10 or newer";
pub const DEPENDENCY_CONFIG_VERSION_DEPENDABOT: &str = "Dependabot cooldown";
pub const DEPENDENCY_CONFIG_VERSION_WAIVERS: &str = "osv-scanner and cargo-deny";

pub fn dependency_config_unreadable(cause: &str) -> String {
    format!("An existing config file could not be read safely, so it is left alone: {cause}")
}

pub fn dependency_config_scoped(package: &str) -> String {
    format!(
        "The policy on {package} is scoped to one manifest and cannot be exported repository-wide"
    )
}
pub const DEPENDENCY_CONFIG_UNMERGEABLE: &str =
    "An existing config file cannot be merged safely; edit it by hand";
pub const DEPENDENCY_CONFIG_INVALID: &str = "The policy values cannot be written as config";
pub const DEPENDENCY_CONFIG_WRITE: &str = "Write files";
pub const DEPENDENCY_CONFIG_TOOL_CARGO: &str = "Cargo";
pub const DEPENDENCY_CONFIG_TOOL_PNPM: &str = "pnpm";
pub const DEPENDENCY_CONFIG_TOOL_NPM: &str = "npm";
pub const DEPENDENCY_CONFIG_TOOL_YARN: &str = "Yarn";
pub const DEPENDENCY_CONFIG_TOOL_DEPENDABOT: &str = "Dependabot";
pub const DEPENDENCY_CONFIG_TOOL_WAIVERS: &str = "Advisory waivers";

pub fn dependency_config_written(count: usize) -> String {
    format!("Wrote {}", super::plural(count, "project config file", "project config files"))
}

pub const DEPENDENCY_COLUMN_PACKAGE: &str = "Package";
pub const DEPENDENCY_COLUMN_ECOSYSTEM: &str = "Ecosystem";
pub const DEPENDENCY_COLUMN_MANIFEST: &str = "Manifest";
pub const DEPENDENCY_COLUMN_CURRENT: &str = "Current";
pub const DEPENDENCY_COLUMN_WANTED: &str = "Wanted";
pub const DEPENDENCY_COLUMN_LATEST: &str = "Latest";
pub const DEPENDENCY_COLUMN_AGE: &str = "Age of latest";
pub const DEPENDENCY_COLUMN_UPDATE: &str = "Update";
pub const DEPENDENCY_COLUMN_ADVISORIES: &str = "Advisories";
pub const DEPENDENCY_COLUMN_STATUS: &str = "Status";
pub const DEPENDENCY_STATUS_WAIVED: &str = "Waived";
pub const DEPENDENCY_STATUS_RISK_ACCEPTED: &str = "Risk accepted";

pub fn dependency_status_until(date: &str) -> String {
    format!("until {date}")
}

pub fn dependency_column_name(label: &str, ascending: Option<bool>) -> String {
    match ascending {
        Some(true) => format!("{label}, sorted ascending"),
        Some(false) => format!("{label}, sorted descending"),
        None => format!("Sort by {label}"),
    }
}

pub const DEPENDENCY_STATUS_POLICY_FAILED: &str = "Policy check failed";
pub const DEPENDENCY_STATUS_COOLING: &str = "Cooling";
pub const DEPENDENCY_STATUS_RELEASE_DATE_UNKNOWN: &str = "release date unknown";
pub const DEPENDENCY_STATUS_DEFERRED: &str = "Deferred";
pub const DEPENDENCY_STATUS_SKIPPED: &str = "Skipped";
pub const DEPENDENCY_STATUS_STAYED: &str = "Staying";
pub const DEPENDENCY_STATUS_LAPSED: &str = "policy lapsed";
pub const DEPENDENCY_STATUS_COOLDOWN_BYPASSED: &str = "cooldown bypassed";
pub const DEPENDENCY_UPDATE_PATCH: &str = "patch";
pub const DEPENDENCY_UPDATE_MINOR: &str = "minor";
pub const DEPENDENCY_UPDATE_MAJOR: &str = "major";
pub const DEPENDENCY_GROUP_MAJOR: &str = "Major behind";
pub const DEPENDENCY_GROUP_MINOR: &str = "Minor or patch behind";
pub const DEPENDENCY_GROUP_DEFERRED: &str = "Deferred or skipped";
pub const DEPENDENCY_GROUP_UP_TO_DATE: &str = "Up to date";
pub const DEPENDENCY_TAG_CARGO: &str = "cargo";
pub const DEPENDENCY_TAG_NUGET: &str = "nuget";
pub const DEPENDENCY_TAG_PYPI: &str = "pypi";
pub const DEPENDENCY_TAG_GO: &str = "go";
pub const DEPENDENCY_TAG_MAVEN: &str = "maven";
pub const DEPENDENCY_TAG_CONAN: &str = "conan";
pub const DEPENDENCY_TAG_VCPKG: &str = "vcpkg";
pub const DEPENDENCY_TAG_OTHER: &str = "other";
pub const DEPENDENCY_CELL_EMPTY: &str = "\u{2013}";
pub const DEPENDENCY_ROW_MENU_LABEL: &str = "Package actions";
pub const DEPENDENCY_ROW_MENU_OPEN: &str = "Open in sidebar";
pub const DEPENDENCY_ROW_MENU_COPY_URL: &str = "Copy package URL";
pub const DEPENDENCY_KEYBOARD_HINT: &str = "\u{2191} \u{2193} move selection";

pub const DEPENDENCY_SEVERITY_LOW: &str = "Low";
pub const DEPENDENCY_SEVERITY_MEDIUM: &str = "Medium";
pub const DEPENDENCY_SEVERITY_HIGH: &str = "High";
pub const DEPENDENCY_SEVERITY_CRITICAL: &str = "Critical";
pub const DEPENDENCY_AGE_MONTH_DAYS: i64 = 30;
pub const DEPENDENCY_AGE_MONTHS_FROM_DAYS: i64 = 60;

pub fn dependency_age(days: i64) -> String {
    if days < DEPENDENCY_AGE_MONTHS_FROM_DAYS {
        format!("{days} d")
    } else {
        format!("{} mo", (days + DEPENDENCY_AGE_MONTH_DAYS / 2) / DEPENDENCY_AGE_MONTH_DAYS)
    }
}

pub const DEPENDENCY_LABEL_CLEAR: &str = "No advisories";
pub const DEPENDENCY_LABEL_UNKNOWN: &str = "Not checked";
pub const DEPENDENCY_LABEL_UNSUPPORTED: &str = "Unsupported";
pub const DEPENDENCY_LABEL_STALE: &str = "Stale";
pub const DEPENDENCY_LABEL_OFFLINE: &str = "Offline";
pub const DEPENDENCY_LABEL_NOT_CHECKED: &str = "Not checked";
pub const DEPENDENCY_LABEL_REVISION_MISSING: &str = "Not fetched";
pub const DEPENDENCY_LABEL_MANIFEST_UNREADABLE: &str = "Unreadable";
pub const DEPENDENCY_LABEL_ABSENT: &str = "Unavailable";
pub const DEPENDENCY_LABEL_INVALID: &str = "Invalid";
pub const DEPENDENCY_LABEL_FAILED: &str = "Failed";

pub fn dependency_update_pill(kind: &str) -> String {
    format!("{kind} update")
}

pub fn dependency_age_ago(days: i64) -> String {
    format!("{} ago", dependency_age(days))
}

pub fn dependency_severity_count(label: &str, count: usize) -> String {
    format!("{label} {count}")
}

pub fn dependency_status_with_days(label: &str, days: &str) -> String {
    format!("{label} \u{b7} {days}")
}

pub fn dependency_status_days_left(days: i64) -> String {
    format!("{days} d left")
}

pub const DEPENDENCY_PURL_AT: &str = "%40";

pub fn dependency_package_url(ecosystem: &str, name: &str, version: &str) -> String {
    if ecosystem == DEPENDENCY_TAG_OTHER {
        return match shared_types::dependency_insights::known_version(version) {
            Some(version) => format!("pkg:{name}@{version}"),
            None => format!("pkg:{name}"),
        };
    }
    let path = name.replacen('@', DEPENDENCY_PURL_AT, 1).replacen(':', "/", 1);
    format!("pkg:{ecosystem}/{path}@{version}")
}

pub fn dependency_notice_line(notice: &shared_types::DependencyNotice) -> String {
    match notice {
        shared_types::DependencyNotice::AmbiguousLockfiles { manifest, lockfiles } => format!(
            "{manifest} has competing lockfiles ({}); its versions come from the manifest ranges",
            lockfiles.join(", ")
        ),
        shared_types::DependencyNotice::UnreadableLockfile { manifest, lockfile, detail } => {
            format!("{manifest} was read without {lockfile}, which could not be parsed: {detail}")
        }
        shared_types::DependencyNotice::UnreadableManifest { manifest, detail } => {
            format!("{manifest} was skipped: {detail}")
        }
        shared_types::DependencyNotice::UnreadableLicenses { packages, detail } => {
            format!("{packages} packages in the local Cargo registry: {detail}")
        }
    }
}
pub const DEPENDENCY_SUMMARY_INTRODUCED: &str = "advisories introduced";
pub const DEPENDENCY_SUMMARY_FIXED: &str = "advisories fixed";
pub const DEPENDENCY_SUMMARY_INCOMPARABLE: &str = "not checked for advisories";
pub const DEPENDENCY_DATA_SYNCING: &str = "Syncing";
pub const DEPENDENCY_FACET_SYNCING: &str = "Checking";
pub const DEPENDENCY_DATA_LOOKUPS_OFF: &str = "Lookups off";
pub const DEPENDENCY_DATA_TURN_ON: &str = "Turn on";
pub const DEPENDENCY_COOLDOWN_OVERRIDES: &str = "Overrides and security";
pub const DEPENDENCY_COOLDOWN_INHERIT: &str = "default";
pub const DEPENDENCY_COOLDOWN_DECREASE: &str = "Fewer days";
pub const DEPENDENCY_COOLDOWN_INCREASE: &str = "More days";

pub const JOB_READING_DEPENDENCY_TREE: &str = "Reading dependency tree";
pub const JOB_READING_DEPENDENCY_PATHS: &str = "Reading dependency paths";
pub const JOB_LOCATING_DEPENDENCY: &str = "Locating dependency declaration";
pub const JOB_SCANNING_DEPENDENCY_USAGES: &str = "Scanning dependency usages";
pub const JOB_OPENING_DEPENDENCY_FILE: &str = "Opening dependency file";
pub const DEPENDENCY_TREE_INVALID: &str = "The dependency tree is inconsistent";
pub const DEPENDENCY_OPEN_FAILED: &str = "The file could not be opened at this revision";
pub const JOB_PLANNING_DEPENDENCY_BUMP: &str = "Planning dependency update";
pub const JOB_APPLYING_DEPENDENCY_BUMP: &str = "Applying dependency update";
pub const DEPENDENCY_TREE_FAILED: &str = "Dependency tree could not be read";
pub const DEPENDENCY_PATHS_FAILED: &str = "Dependency paths could not be read";
pub const DEPENDENCY_LOCATIONS_FAILED: &str = "Dependency declaration could not be located";
pub const DEPENDENCY_USAGES_FAILED: &str = "Dependency usages could not be scanned";
pub const DEPENDENCY_BUMP_PLAN_FAILED: &str = "Dependency update could not be planned";
pub const DEPENDENCY_BUMP_APPLY_FAILED: &str = "Dependency update could not be applied";
pub const DEPENDENCY_DECLARED_TITLE: &str = "Declared in";
pub const DEPENDENCY_TREE_TITLE: &str = "Dependency tree";
pub const DEPENDENCY_TREE_TRUNCATED: &str = "The tree was cut at its size limit";
pub const DEPENDENCY_USAGES_TITLE: &str = "Used in";
pub const DEPENDENCY_USAGES_NONE: &str = "No import or path reference found";
pub const DEPENDENCY_USAGES_TRUNCATED: &str = "The scan was cut at its limit";
pub const DEPENDENCY_USAGE_IMPORTS: &str = "Imports and re-exports";
pub const DEPENDENCY_USAGE_PATHS: &str = "Path references";
pub const DEPENDENCY_FIX_TITLE: &str = "Fix";
pub const DEPENDENCY_FIX_PLAN: &str = "Plan update to latest";
pub const DEPENDENCY_FIX_PLAN_WANTED: &str = "Plan update to wanted";
pub const DEPENDENCY_FIX_APPLY: &str = "Apply update";
pub const DEPENDENCY_CHAIN_ARROW: &str = "\u{2192}";
pub const DEPENDENCY_LOCKFILE_ABSENT: &str =
    "No lockfile was found; run the package manager to refresh resolution after applying";
pub const DEPENDENCY_LOCKFILE_UNSUPPORTED: &str =
    "The lockfile format is not rewritten here; refresh it with the package manager after applying";
pub const DEPENDENCY_LOCKFILE_RESOLUTION: &str =
    "The update changes resolution; refresh the lockfile with the package manager after applying";

pub fn dependency_declared_line(path: &str, line: u32) -> String {
    format!("{path}:{line}")
}

pub fn dependency_usages_heading(count: usize) -> String {
    format!("{DEPENDENCY_USAGES_TITLE} {count}")
}

pub fn dependency_usage_more(count: usize) -> String {
    format!("and {count} more")
}

pub fn dependency_fix_range(from: &str, to: &str) -> String {
    format!("{from} \u{2192} {to}")
}

pub fn dependency_bump_applied(name: &str, from: &str, to: &str) -> String {
    format!("Updated {name} from {from} to {to} in the manifest")
}

pub fn dependency_tree_advisories(count: u32) -> String {
    super::plural(count, "advisory", "advisories")
}

pub const DEPENDENCY_PROJECT_RISK: &str = "Project risk";
pub const DEPENDENCY_FIX_CHOOSE: &str = "Choose an advisory fixed version";

pub fn dependency_branch_totals(advisories: u64, licensed: usize, unknown: usize) -> String {
    format!("Branch: {advisories} advisories · {licensed} licensed · {unknown} unknown licences")
}

pub fn dependency_project_count(packages: usize, manifests: usize) -> String {
    format!("{packages} packages · {manifests} manifests")
}

pub const DEPENDENCY_VIEW_TABLE: &str = "Table";
pub const DEPENDENCY_VIEW_TREE: &str = "Tree";
pub const DEPENDENCY_TREE_LOADING: &str = "Loading dependency tree…";
pub const DEPENDENCY_TREE_REFERENCE: &str = "↩";

pub const DEPENDENCY_COLUMN_LICENSE: &str = "Licence";
