use shared_errors::{CredentialStoreUnavailableReason, MicroVmRefusal, NotificationRejection};
use shared_types::companion::CompanionCapability;
use shared_types::settings_id::SettingId;
use workspace_runtime::signing_rows::SigningKey;
use workspace_runtime::tool_permissions::ToolGroup;

use crate::model::{
    AccountField, AiHelpFormField, IntegrationKind, LayerField, ManagedCommand, ManagedPage,
    ModelField,
};

pub type About = [&'static str; 3];

const OFF: &str = "Off by default.";
const ON: &str = "On by default.";
const NEXT_RUN: &str = "A change counts for runs that start afterwards.";
const AT_ONCE: &str = "A change applies at once.";
const NO_DEFAULT: &str = "There is no default.";
const EMPTY: &str = "Empty by default.";
const VM_ONLY: &str = "It only limits runs in a microVM.";
const SHOWN: &str = "This line only shows a value; nothing changes here.";
const ASK_TOOL: &str =
    "Ask me asks first; your answer can count for the run, this repository or everywhere.";
const TOOL_CHANGE: &str =
    "A change counts for new runs; running agents lose the tools until they start again.";
const AFTER_SAVE: &str = "It applies to the next request after saving.";
const QUIET: &str =
    "Off stays quiet. Notices arrive only while the GitVane window is not in front.";
const PHONE_CHANGE: &str = "On lets this companion do it; off takes it away.";
const PHONE_DEFAULT: &str = "Off for a newly paired companion.";
const PRESELECTED: &str = "The preselected choice is the default.";
const FOLLOWS: &str = "The fields below follow your choice.";

pub const ABOUT_ROW_ACCOUNT_SAVED: About = [
    "A Git host account connected to GitVane.",
    "Disconnect removes the account and its token from this computer; its pull requests and checks stop.",
    "No account is connected until you connect one.",
];
pub const ABOUT_ROW_ACCOUNT_UNAVAILABLE: About = [
    "A connected account whose stored sign-in cannot be read right now.",
    "Disconnect removes it, so you can connect it again.",
    NO_DEFAULT,
];
pub const ABOUT_ROW_TRACKER: About = [
    "An issue tracker GitVane reads tickets from.",
    "Disconnect removes it and stops ticket links and cards from it.",
    "No tracker is connected until you connect one.",
];
pub const ABOUT_ROW_MODEL_CLAUDE: About = [
    "Agents run Claude Code with your Claude Pro or Max subscription.",
    "Connecting signs an account in, so agents can use it. If its program is not installed, copy the command, install it and open this page again.",
    "No account is connected until you connect one.",
];
pub const ABOUT_ROW_MODEL_CODEX: About = [
    "Agents run Codex with your ChatGPT subscription.",
    "Connecting signs an account in, so agents can use it. If its program is not installed, copy the command, install it and open this page again.",
    "No account is connected until you connect one.",
];
pub const ABOUT_ROW_MODEL_ANTIGRAVITY: About = [
    "Agents run Antigravity with your Google account and its plan, only in a virtual machine.",
    "GitVane neither reads nor checks the traffic to Google.",
    "Use only your own account; GitVane does not belong to Google.",
];
pub const ABOUT_ROW_MODEL_ADD_KEY: About = [
    "Adds Claude, OpenRouter or another model service that you pay by its API key.",
    "The key is stored on this computer and agents can then run with it.",
    "No key is stored until you add one.",
];
pub const ABOUT_ROW_MODEL_CAPACITY: About = [
    "How many more agent runs your enabled accounts can start right now.",
    "It changes as runs start and end.",
    SHOWN,
];
pub const ABOUT_ROW_MODEL_ACCOUNT: About = [
    "An account that agents run with.",
    "Its menu enables it, signs it in, orders it and limits its parallel runs.",
    "A new account is enabled.",
];
pub const ABOUT_ROW_MODEL_THIS_COMPUTER: About = [
    "The sign-in that the program on this computer holds.",
    "Runs on this computer use it.",
    "Runs in a virtual machine have their own sign-in.",
];
pub const ABOUT_ROW_MODEL_VIRTUAL_MACHINE: About = [
    "The sign-in lies on a disk that only this account's virtual machines use.",
    "The program in the machine can read it. GitVane does not read it and cannot see the traffic.",
    "For repositories you do not trust, use an API key.",
];
pub const ABOUT_ROW_LAYER: About = [
    "One of your own additions to the guest image.",
    "Activate makes its packages available to new runs; Remove deletes it.",
    "No layer is active until you choose one.",
];
pub const ABOUT_ROW_PROGRAM_NAME: About =
    ["The name of this app.", "It identifies the installed program.", SHOWN];
pub const ABOUT_ROW_PROGRAM_VERSION: About =
    ["The version of GitVane that is running.", "Name it when you report a problem.", SHOWN];
pub const ABOUT_ROW_DATA_DIRECTORY: About = [
    "The folder where GitVane keeps its data.",
    "Settings, caches and stored work live below it.",
    SHOWN,
];
pub const ABOUT_ROW_SETTINGS_FILE: About = [
    "The file your app settings are saved in.",
    "You can edit it; GitVane checks it when it reads it.",
    SHOWN,
];
pub const ABOUT_ROW_SCHEMA: About = [
    "The version of the data layout on disk.",
    "It changes when an update stores data differently.",
    SHOWN,
];
pub const ABOUT_ROW_CACHE_FILE: About =
    ["The file that holds the caches.", "GitVane can rebuild what is in it.", SHOWN];
pub const ABOUT_ROW_CACHED_GRAPH: About =
    ["How many commit graph rows are cached.", "Cached rows make the graph open faster.", SHOWN];
pub const ABOUT_ROW_CACHED_VIEWS: About =
    ["How many saved view states there are.", "They restore how you left each worktree.", SHOWN];
pub const ABOUT_ROW_CACHED_SETTINGS: About = [
    "How many records of app settings are stored.",
    "It helps to diagnose storage problems.",
    SHOWN,
];
pub const ABOUT_ROW_CACHED_SESSIONS: About =
    ["How many saved workspace sessions there are.", "They restore your open repositories.", SHOWN];
pub const ABOUT_ROW_STORAGE_REFRESH: About =
    ["The row counts are read once.", "Refresh reads them again; nothing is deleted.", SHOWN];
pub const ABOUT_ROW_GUEST_LAYER: About = [
    "A part of the system image that microVM runs start from.",
    "Fetch downloads it, Update replaces it and Remove frees its disk space.",
    "It is not downloaded until you fetch it.",
];
pub const ABOUT_ROW_GUEST_ALL: About = [
    "Actions for all layers of the guest image.",
    "Refresh reads their state, Free unused cache deletes cached data and Remove all deletes every part.",
    NO_DEFAULT,
];
pub const ABOUT_ROW_SNAPSHOT_USAGE: About = [
    "The disk space that offline pull requests use.",
    "The offline storage quota limits it.",
    SHOWN,
];
pub const ABOUT_ROW_AGENT_BACKEND: About = [
    "How agent runs are isolated on this computer.",
    "It follows from what this computer supports.",
    SHOWN,
];
pub const fn micro_vm_missing(reason: MicroVmRefusal) -> Option<(&'static str, &'static About)> {
    match reason {
        MicroVmRefusal::MissingSidecar => Some((
            "cloud-hypervisor and virtiofsd missing",
            &[
                "A microVM needs the programs cloud-hypervisor and virtiofsd.",
                "This installation does not contain them, so no agent can run in a microVM.",
                SHOWN,
            ],
        )),
        MicroVmRefusal::MissingKvm => Some((
            "No access to /dev/kvm",
            &[
                "A microVM needs read and write access to /dev/kvm.",
                "Your user cannot open it, so no agent can run in a microVM.",
                SHOWN,
            ],
        )),
        MicroVmRefusal::UserNamespaceDenied => Some((
            "User namespaces not allowed",
            &[
                "A microVM needs the right to create a user namespace.",
                "This system refuses it, so no agent can run in a microVM.",
                SHOWN,
            ],
        )),
        _ => None,
    }
}
pub const ABOUT_ROW_AGENT_MCP: About =
    ["The address agents use to reach GitVane tools.", "It is offered while the app runs.", SHOWN];
pub const ABOUT_ROW_DELIVERY: About = [
    "Whether your system lets GitVane show notifications.",
    "Change it in your system settings. Notices arrive only while the GitVane window is not in front.",
    SHOWN,
];
pub const ABOUT_COMPANION_ALLOW_ALL: About = [
    "On lets this companion do everything listed below; off takes it all away.",
    "It can always read repositories, pull requests, issues, reviews, agent runs and approvals.",
    "A newly paired companion can only read.",
];
pub const ABOUT_ROW_PHONE: About = [
    "A companion paired with this computer.",
    "Manage sets what it may do or removes its access.",
    "A newly paired companion can only read.",
];
pub const ABOUT_ROW_PAIR_PHONE: About = [
    "Shows a code for the GitVane companion app to pair a companion with this computer.",
    "You compare a code on both sides before the companion gets access. A pairing code works once.",
    "No companion is paired until you pair one.",
];
pub const ABOUT_ROW_PHONE_ADDRESSES: About = [
    "The network addresses a companion can use to reach this computer.",
    "Copy puts them on the clipboard.",
    SHOWN,
];
pub const ABOUT_ROW_PHONE_FINGERPRINT: About =
    ["The fingerprint of this computer.", "Compare it with the one your companion shows.", SHOWN];
pub const ABOUT_ROW_PHONE_RELAY: About = [
    "The relay that passes messages when a companion is not on your network.",
    "Copy puts its address on the clipboard.",
    SHOWN,
];
pub const ABOUT_ROW_PHONE_ACTION: About = [
    "Something a paired companion asked this computer to do.",
    "The line says which companion, what for and how it ended.",
    SHOWN,
];
pub const ABOUT_ROW_CONSENT: About = [
    "A remote computer you allowed GitVane to install its helper on.",
    "Revoke makes GitVane ask again the next time.",
    "Nothing is approved until you approve it.",
];
pub const ABOUT_ROW_NO_REMOTES: About =
    ["This repository has no remote.", "Add one to fetch and push.", SHOWN];
pub const ABOUT_ROW_ENGINE_REMOTE: About = [
    "A remote of this repository.",
    "Fetch reads from it; push sends the current branch to it.",
    SHOWN,
];
pub const ABOUT_ROW_KNOWN_HOSTS: About =
    ["The list of known remote computers could not be read.", "The line says why.", SHOWN];
pub const ABOUT_ROW_NO_CONSENT: About = [
    "No remote computer is approved.",
    "An approval appears here after you allow a remote computer.",
    "Nothing is approved until you approve it.",
];
pub const ABOUT_ROW_REMOTE_UNAVAILABLE: About =
    ["Remote approvals cannot be read right now.", "The line says what to do.", SHOWN];
pub const ABOUT_ROW_NO_REPOSITORY: About =
    ["No repository is open.", "Open one to see its remotes.", SHOWN];
pub const ABOUT_ROW_FETCHED: About =
    ["The remote of the last fetch.", "The rows below list what it updated.", SHOWN];
pub const ABOUT_ROW_REF_UPDATE: About =
    ["A reference the last fetch changed.", "It shows the old and the new commit.", SHOWN];
pub const ABOUT_ROW_PUSHED: About =
    ["The branch and remote of the last push.", "The rows below show the commits involved.", SHOWN];
pub const ABOUT_ROW_LOCAL_COMMIT: About = [
    "The commit your branch pointed to when it was pushed.",
    "Compare it with the remote one.",
    SHOWN,
];
pub const ABOUT_ROW_ADVERTISED_COMMIT: About = [
    "The commit the remote reported before the push.",
    "It is what the push was checked against.",
    SHOWN,
];
pub const ABOUT_ROW_REMOTE_COMMIT: About = [
    "The commit on the remote after the push.",
    "It matches the local commit when everything arrived.",
    SHOWN,
];
pub const ABOUT_ROW_POOL_ACCOUNT: About =
    ["An account that agent runs can use.", "Change it on the model providers page.", SHOWN];
pub const ABOUT_ROW_KEPT_RUN: About = [
    "A worktree kept from an agent run.",
    "Open shows it; Discard removes it when it holds no work.",
    NO_DEFAULT,
];
pub const ABOUT_ROW_WORKER_PROFILE: About = [
    "The remote worker setup used for this repository.",
    "It decides where and with which limits a remote run works.",
    PRESELECTED,
];
pub const ABOUT_ROW_SPACE_DEVICE: About = [
    "A device that belongs to this space.",
    "Removing it ends its access to what the space shares.",
    NO_DEFAULT,
];
pub const ABOUT_ROW_SPACE_CONFLICT: About = [
    "A review whose local copy differs from the one in the space.",
    "Taking the version of the space replaces your copy.",
    NO_DEFAULT,
];
pub const ABOUT_ROW_SPACE_TRUSTED: About = [
    "A removed device that a repository still trusts by hand.",
    "Dropping the trust ends that.",
    NO_DEFAULT,
];
pub const ABOUT_ROW_SPACE_REMOVED: About =
    ["A member who was removed from the space.", "It stays listed for the record.", SHOWN];
pub const ABOUT_ROW_SPACE_ACCOUNT: About = [
    "The GitVane account this device uses for team spaces.",
    "Spaces need it to sync between devices.",
    "No account is connected until you connect one.",
];
pub const ABOUT_ROW_SPACE_CODE_INDEX: About = [
    "Members share the word index of linked repositories, so their code search is ready sooner.",
    "It is encrypted with the space key. The server sees neither file names nor code.",
    "The default is off.",
];
pub const ABOUT_ROW_SPACE_FINGERPRINT: About = [
    "The fingerprint of this device.",
    "Others compare it when they admit this device to a space.",
    SHOWN,
];
pub const ABOUT_ROW_SPACE_ELSEWHERE: About = [
    "A space this device knows of but has not joined.",
    "Join it with a code or open it with the recovery code.",
    NO_DEFAULT,
];
pub const ABOUT_SPACE_LINKED: About = [
    "Reviews, programmes and notes on code are shared with every member of the space.",
    "A programme is shared with its title, goal, groups, steps and pull request state; reviews are all branch and local pull request reviews.",
    "If linked before notes existed, link again to share notes.",
];
pub const ABOUT_SPACE_LINKED_REVIEWS: About = [
    "Reviews and notes on code are shared with every member of the space, programmes are not.",
    "Reviews are all branch reviews and local pull request reviews.",
    "If linked before notes existed, link again to share notes.",
];
pub const ABOUT_SPACE_UNLINKED: About = [
    "This repository was unlinked.",
    "Reviews that were shared stay out of Git until you allow it.",
    "Link it again to share with a team space.",
];
pub const ABOUT_SPACE_NOT_LINKED: About = [
    "Connects this repository with a team space, which shares reviews and notes with every member.",
    "Until then, reviews and programmes of this repository stay on this device.",
    "A repository is not linked until you link it.",
];
pub const ABOUT_SPACE_NEEDS_SPACE: About = [
    "Connects this repository with a team space, which shares its reviews.",
    "Create or join a space in Settings, Team space, first.",
    "A repository is not linked until you link it.",
];
pub const ABOUT_MENU_ENABLE: About = [
    "Turns this account on or off for agent runs.",
    "A disabled account is not used for new runs.",
    "A new account is enabled.",
];
pub const ABOUT_MENU_SIGN_IN: About = [
    "Signs this account in with the provider's own command line tool.",
    "Agents can use the account once it is signed in.",
    NO_DEFAULT,
];
pub const ABOUT_MENU_TERMS: About = [
    "Shows Google's terms for Antigravity, to accept them for this computer.",
    "Runs with this API key start only once the terms are accepted.",
    "Not accepted until you confirm.",
];
pub const ABOUT_MENU_DOWNLOAD_ANTIGRAVITY: About = [
    "Downloads Antigravity from Google, about 130 MB, and GitVane's part for the virtual machine.",
    "Agents run Antigravity only once it is downloaded.",
    "Nothing is downloaded until you choose this.",
];
pub const ABOUT_MENU_SIGN_OUT: About = [
    "Signs this account out on this computer.",
    "Agents cannot use it until you sign in again.",
    NO_DEFAULT,
];
pub const ABOUT_MENU_OPEN_LINK: About = [
    "Opens the provider's page in your browser.",
    "Changes made there apply at the provider.",
    NO_DEFAULT,
];
pub const ABOUT_MENU_COPY: About = [
    "Copies the sign-in command.",
    "Run it in a terminal; nothing changes until you do.",
    NO_DEFAULT,
];
pub const ABOUT_MENU_TEST_KEY: About = [
    "Asks the service whether the stored key still works.",
    "The result is shown on the account; the key stays as it is.",
    NO_DEFAULT,
];
pub const ABOUT_MENU_REPLACE_KEY: About =
    ["Stores a new key for this account.", "The old key is no longer used.", NO_DEFAULT];
pub const ABOUT_MENU_AUTOMATIC: About = [
    "Decides whether GitVane may pick this paid account by itself.",
    "Only when chosen means a run has to name it.",
    NO_DEFAULT,
];
pub const ABOUT_MENU_LIMIT: About = [
    "Sets how much a single run may spend with this key.",
    "A run stops when it reaches the limit.",
    NO_DEFAULT,
];
pub const ABOUT_MENU_RENAME: About =
    ["Changes the name of this account.", "Only the name changes.", NO_DEFAULT];
pub const ABOUT_MENU_CONCURRENCY: About = [
    "Changes how many runs this account may work on at once.",
    "Runs beyond that wait.",
    NO_DEFAULT,
];
pub const ABOUT_MENU_ORDER: About = [
    "Moves this account up or down.",
    "The order decides which account is tried first.",
    NO_DEFAULT,
];
pub const ABOUT_MENU_REMOVE: About = [
    "Removes this account and its stored sign-in from GitVane.",
    "You are asked to confirm first.",
    NO_DEFAULT,
];
pub const ABOUT_REPOSITORY_PATH: About =
    ["The folder this repository lives in.", SHOWN, NO_DEFAULT];
pub const ABOUT_REPOSITORY_BRANCH: About =
    ["The branch that is checked out now.", SHOWN, NO_DEFAULT];
pub const ABOUT_REPOSITORY_REMOTES: About =
    ["The remotes this repository fetches from and pushes to.", SHOWN, NO_DEFAULT];
pub const ABOUT_REPOSITORY_STRUCTURAL_MERGE: About = [
    "Merges code in this repository by its structure, which resolves more conflicts than comparing lines.",
    "Off compares lines only; it affects this repository.",
    ON,
];
pub const ABOUT_REPOSITORY_LFS_ADDRESS: About = [
    "The other address you allowed for large files of this repository.",
    "Forgetting it makes GitVane ask again before using it.",
    NO_DEFAULT,
];
pub const ABOUT_REPOSITORY_REMOTE: About = [
    "The provider account connected to this remote.",
    "Disconnecting stops pull requests and checks for it.",
    "No account is connected until you connect one.",
];
pub const ABOUT_REPOSITORY_TRACKER: About = [
    "An issue tracker linked to this repository.",
    "Removing the link stops ticket links and cards for it.",
    "No tracker is linked until you link one.",
];
pub const ABOUT_REPOSITORY_ACCESS: About = [
    "GitVane may only open folders you chose in the system folder picker.",
    "Revoke under Settings, Repository access, with the repository closed. Choose the folder again to restore it.",
    "Access never expires by itself.",
];
pub const ABOUT_REPOSITORY_ACCESS_FOLDER: About = [
    "A folder you chose in the system folder picker. GitVane may read and change it.",
    "Revoke takes the access back; the files on disk stay as they are.",
    NO_DEFAULT,
];
pub const ABOUT_AGENT_ON_THIS_COMPUTER: About = [
    "It can read and change your files, use your keys and your network, change GitVane's settings and approve its own requests.",
    "A separate worktree only avoids mix-ups; a program it leaves in the background can keep running after Stop.",
    "Nothing is chosen until you choose; your approvals protect you reliably only in a microVM.",
];
pub const ABOUT_AGENT_IN_MICRO_VM: About = [
    "The agent runs in a small virtual machine on a copy of this repository's files.",
    "Choosing it needs virtualization on this computer and a download.",
    "Nothing is chosen until you choose.",
];
pub const ABOUT_AGENT_NOT_ALLOWED: About = [
    "No agent starts in this repository.",
    "If agents are running, GitVane asks before it stops them.",
    "Nothing is chosen until you choose.",
];
pub const ABOUT_AGENT_NOTES: About = [
    "Lets an agent add notes on code here; members of a linked space see them with the agent's name. It changes and removes only notes of its own run.",
    "On works once you have added a note yourself. Without a microVM the agent can act as you and write notes even when this is off.",
    OFF,
];
pub const ABOUT_PROVIDER_WEB: About = [
    "A search runs at the model service and can carry repository content out. On affects only Codex signed in with a plan; Claude and runs paid by key never search.",
    "With a plan GitVane only tells the program not to search; it does not read the traffic. Antigravity is not covered by this switch.",
    OFF,
];
pub const ABOUT_REVIEW_USE_DEFAULT: About = [
    "Uses the automatic review settings of the application for this repository.",
    "Off lets this repository have its own.",
    ON,
];
pub const ABOUT_REVIEW_REQUESTED: About = [
    "Prepares private notes when someone asks you to review a pull request; drafts are left out.",
    "The agent reads every file of the repository and sends what it reads to the account's service.",
    "Reviews per day and the account's limits cap the runs. Off by default.",
];
pub const ABOUT_REVIEW_OWN: About = [
    "Prepares private notes on your own pull requests, drafts included, after opening and each push.",
    "The agent reads every file of the repository and sends what it reads to the account's service.",
    "Reviews per day and the account's limits cap the runs. Off by default.",
];
pub const ABOUT_REVIEW_STRICTNESS: About = [
    "What is worth a note.",
    "Likely bugs only, also design, or also style.",
    "The default is likely bugs.",
];
pub const ABOUT_REVIEW_ACCOUNT: About = [
    "The model account that runs and pays the prepared reviews.",
    "A chosen account is the only one used; automatic picks one and switches after a limit.",
    "The default is automatic.",
];
pub const ABOUT_REVIEW_MODEL: About = [
    "The model used for prepared reviews.",
    "A change counts for reviews prepared afterwards.",
    "Empty by default, which uses the model of the account.",
];
pub const ABOUT_REVIEW_DAILY_LIMIT: About = [
    "The most prepared reviews per day for each repository.",
    "A higher number allows more agent runs.",
    "The default is 10.",
];
pub const ABOUT_REVIEW_HIDDEN_KINDS: About = [
    "Kinds of notes you marked as not useful are not shown again.",
    "Forgetting them shows those kinds again.",
    "No kind is hidden until you mark one.",
];
pub const ABOUT_UPDATE_AUTOMATIC: About = [
    "Asks GitHub for new releases at start and daily, without an account or your data.",
    "Off asks only when you press Check now. Nothing downloads or installs by itself.",
    ON,
];
pub const ABOUT_UPDATE_CHANNEL: About = [
    "Which releases are offered to you.",
    "Stable offers finished versions, beta also pre-releases, always the higher version.",
    "The default follows the version you installed.",
];
pub const ABOUT_UPDATE_CHECK: About = [
    "Shows when the release list was last read.",
    "Check now reads it again.",
    "It is also read by itself while automatic checks are on.",
];
pub const ABOUT_CLI_LINK: About = [
    "Makes GitVane's command line tool available in your terminal.",
    "Setting it up adds a link; removing it deletes only that link.",
    "It is not set up until you do it.",
];
pub const ABOUT_GITVANE_ACCOUNT: About = [
    "Your GitVane account, used for shared spaces and the account relay.",
    "Signing out stops both for this device.",
    "You are signed out until you connect.",
];
pub const ABOUT_DANGER_RESET: About = [
    "Removes every setting this repository overrides.",
    "The repository then follows the global values.",
    "It asks before it does so.",
];
pub const ABOUT_ACCOUNT_SCOPE: About = [
    "How much access a sign-in asks the provider for. GitVane opens your browser and keeps the token in the system keychain.",
    "Less access limits what GitVane can do for you. A build without sign-in connects with a token instead.",
    PRESELECTED,
];
pub const ABOUT_ACCOUNT_KIND: About =
    ["The service this connection talks to.", FOLLOWS, PRESELECTED];
pub const ABOUT_ACCOUNT_HOSTING: About = [
    "Whether the service is the public one or your own server.",
    "Your own server needs its addresses.",
    "The default is the public service.",
];
pub const ABOUT_ACCOUNT_TOKEN_KIND: About =
    ["The kind of access token you enter.", "Choose the kind your provider issued.", PRESELECTED];
pub const ABOUT_AI_SERVICE: About = [
    "What answers AI help requests: nothing, a server on this computer or one of your accounts.",
    "Off sends nothing anywhere. The line below names where requests go; Changed elsewhere means Save overwrites another window's choice.",
    "The default is off.",
];
pub const ABOUT_CODE_MEANING: About = [
    "Code search also finds code by meaning, using the service chosen on this page.",
    "With a model account, code from your repositories and your searches leave this computer and may cost money.",
    "The default is off.",
];
pub const ABOUT_AI_ACCOUNT: About = [
    "The model account that answers AI help requests.",
    "What you send goes to that account's service.",
    NO_DEFAULT,
];
pub const ABOUT_AI_ASSIGNMENT: About = [
    "Whether all functions share one model or each has its own.",
    "Per function shows one model field for each.",
    "The default is one shared model.",
];
pub const ABOUT_MODEL_LANE_CLAUDE: About = [
    "Runs Claude Code.",
    "Anthropic bills each run to this key.",
    "The key is kept in the system keychain, not in GitVane's settings.",
];
pub const ABOUT_MODEL_LANE_GEMINI: About = [
    "Runs Antigravity, also for runs you do not start.",
    "Google bills each run to this key, apart from a subscription.",
    "The key is kept in the system keychain, not in GitVane's settings.",
];
pub const ABOUT_MODEL_LANE_OPENROUTER: About = [
    "Runs Codex with a model you name; pick a model with tools.",
    "OpenRouter bills each run to this key.",
    "The key stays in the system keychain.",
];
pub const ABOUT_MODEL_LANE_COMPATIBLE: About = [
    "Runs Codex against your own service address.",
    super::MODEL_ENDPOINT_HELP,
    "The key stays in the system keychain.",
];
pub const ABOUT_MODEL_LANE_OPENAI: About = [
    "Runs Codex.",
    "OpenAI bills each run to this key.",
    "The key is kept in the system keychain, not in GitVane's settings.",
];
pub const ABOUT_MODEL_CONCURRENCY: About = [
    "How many runs may use this account at the same time.",
    "Further runs wait or take another account.",
    "The preset number is the default.",
];
pub const ABOUT_LAYER_SOURCE: About = [
    "What a new layer is built from. Layers you build or change are unsupported and unverified.",
    FOLLOWS,
    PRESELECTED,
];

pub const fn setting_about(id: SettingId) -> &'static About {
    match id {
        SettingId::AutomaticFetchScope => &[
            "Which repositories GitVane fetches in the background.",
            "Off fetches nothing; All covers every repository you have open or listed.",
            "The default is the active repository.",
        ],
        SettingId::AutomaticFetchInterval => &[
            "How long GitVane waits between two successful automatic fetches.",
            "A shorter time shows remote changes sooner and uses the network more.",
            "The default is 15 minutes.",
        ],
        SettingId::AutomaticFetchPrune => &[
            "Removes remote-tracking branches that are gone on the remote while fetching in the background.",
            "Off keeps them until you prune yourself.",
            OFF,
        ],
        SettingId::RestoreSessionOnLaunch => &[
            "Opens the tabs you had open when you last closed GitVane.",
            "Off starts without them.",
            OFF,
        ],
        SettingId::AskBeforeMultilinePaste => &[
            "Asks before a paste of several lines reaches the built-in terminal.",
            "Off sends it at once; text with hidden or control characters still asks.",
            ON,
        ],
        SettingId::FeedbackEmail => &[
            "The address GitVane fills into the feedback form.",
            "It is only sent with a report when you choose to identify it.",
            EMPTY,
        ],
        SettingId::FeedbackIdentified => &[
            "Attaches your email address to the feedback reports you send.",
            "Off sends reports anonymously.",
            OFF,
        ],
        SettingId::ShowPointer => &[
            "In shared programmes, other members see your pointer, selection and typing, and you see theirs.",
            "On shares them; devices connect directly when they can, so members can see each other's IP address.",
            "The default is to ask you first.",
        ],
        SettingId::TeamRelay => &[
            "The server that carries traffic between devices that cannot connect directly. It sees your IP address, which devices talk, when and how much, but not the content.",
            "Account uses your GitVane account's relay, Own your address, Off none. Signing out in the app applies at once. Signing out with gv while the app runs, signing in or changing this applies after a restart.",
            "The default is the account relay.",
        ],
        SettingId::TeamRelayUrl => &[
            "The address of your own relay, used when Relay is set to Own.",
            "An https address without user name or password; a change applies after a restart.",
            "Empty by default, which means no relay.",
        ],
        SettingId::ShareWeeklyTotals => &[
            "Sends weekly figures about this device's agent runs to the spaces its repositories are linked to: per agent and repository the runs, results and duration, never titles, paths, user names or prompts.",
            "On starts with the last four finished weeks and every member of the space sees them. Off or unlinking removes them, but earlier ones stay readable in the document's history.",
            OFF,
        ],
        SettingId::NotifyChecks => &[
            "Desktop notices, only while the window is not in front, about checks of your pull requests, of those waiting for your review and of branches you push.",
            "You can choose none, failed checks only or every check.",
            OFF,
        ],
        SettingId::NotifyAgentWaiting => &[
            "A desktop notice when a run of this window or an open repository asks for your decision.",
            "Only while the window is not in front; off shows the question only inside GitVane.",
            OFF,
        ],
        SettingId::NotifyAgentFinished => &[
            "A desktop notice when an agent run of any repository on this computer completes.",
            QUIET,
            OFF,
        ],
        SettingId::NotifyAgentFailed => &[
            "A desktop notice when an agent run of any repository on this computer fails.",
            QUIET,
            OFF,
        ],
        SettingId::NotifyNightBuild => {
            &["One desktop summary of the scheduled programme builds.", QUIET, OFF]
        }
        SettingId::NotifyReviewRequested => {
            &["A desktop notice when someone asks you to review a pull request.", QUIET, OFF]
        }
        SettingId::NotifyReviewReceived => &[
            "A desktop notice when your pull request is approved or changes are requested.",
            QUIET,
            OFF,
        ],
        SettingId::NotifyTitles => &[
            "Adds pull request titles and run names to desktop notices.",
            "On can show them on a locked screen.",
            OFF,
        ],
        SettingId::NotifyQuietHours => &[
            "Holds desktop notices during the hours below and shows them afterwards.",
            "Off shows notices at any time.",
            OFF,
        ],
        SettingId::NotifyQuietFrom => &[
            "The time the quiet hours start, written as HH:MM.",
            "It only counts while Quiet hours is on.",
            "The default is 22:00.",
        ],
        SettingId::NotifyQuietUntil => &[
            "The time the quiet hours end, written as HH:MM.",
            "It only counts while Quiet hours is on.",
            "The default is 07:00.",
        ],
        SettingId::NotifyNightSummaryAt => &[
            "The time of the morning summary of programme builds, written as HH:MM.",
            "It only counts while Night build summary is on.",
            "The default is 08:00.",
        ],
        SettingId::Density => &[
            "How tall rows are in lists and the commit graph.",
            "Compact shows more rows, spacious is easier to hit.",
            "The default is comfortable.",
        ],
        SettingId::Theme => &[
            "Whether GitVane is light or dark.",
            "System follows your operating system.",
            "The default is system.",
        ],
        SettingId::Accent => &[
            "The colour of highlights, links and selected items.",
            AT_ONCE,
            "The default is violet.",
        ],
        SettingId::SyntaxScheme => &[
            "The colours of code in diffs, files and the built-in editor.",
            AT_ONCE,
            "The default is classic.",
        ],
        SettingId::SyntaxColors => &[
            "Your own colour for one kind of syntax element in one language.",
            "A colour set here wins over the scheme; reset removes it.",
            NO_DEFAULT,
        ],
        SettingId::FontSizePx => {
            &["The base size of the interface text.", AT_ONCE, "The default is 13 pixels."]
        }
        SettingId::ScalePercent => {
            &["Zooms the whole interface.", AT_ONCE, "The default is 100 percent."]
        }
        SettingId::GraphHoverLineage => &[
            "Which commits stay bright while the pointer is over a commit in the graph.",
            "You can keep its ancestors, its descendants, both, or turn the effect off.",
            "The default is ancestors.",
        ],
        SettingId::MarkAgentCommits => &[
            "Shows an icon on commits written by agent runs on this computer.",
            "A commit without the icon does not mean that a person wrote it.",
            OFF,
        ],
        SettingId::DiffLayout => &[
            "Whether a diff shows old and new lines in one column or side by side.",
            AT_ONCE,
            "The default is unified.",
        ],
        SettingId::DiffScope => &[
            "Whether changes show one file at a time or all files in one scrolling list.",
            "It applies to working changes and to commits.",
            "The default is one file at a time.",
        ],
        SettingId::AfterReviewSubmit => &[
            "What happens after you submit a review.",
            "Open the next pull request, close the review or keep it open.",
            "The default is to open the next one.",
        ],
        SettingId::ReviewOrder => &[
            "Rules that decide in which order a review lists its files.",
            "A rule pairs related files, such as source and test, so a review reads them in sequence. * matches any name.",
            NO_DEFAULT,
        ],
        SettingId::DependencyNetworkMode => &[
            "Offline checks your dependencies on this computer with a downloaded public list. No package name leaves it.",
            "Online also asks the package registries for versions.",
            "The default is offline.",
        ],
        SettingId::EnabledEcosystems => &[
            "Which package ecosystems are scanned for dependencies.",
            "A switched-off ecosystem is not scanned.",
            "npm, Cargo, NuGet, PyPI, Go, Maven, Conan, vcpkg and SBOM are on by default.",
        ],
        SettingId::SyncCadenceHours => &[
            "How often advisory data is fetched again.",
            "A smaller number finds new advisories sooner.",
            "The default is 24 hours.",
        ],
        SettingId::CorpusBudgetBytes => &[
            "How much disk the stored advisory data may use.",
            "A smaller budget keeps less data.",
            "The default is 1 GiB.",
        ],
        SettingId::DefaultIntegration => &[
            "What GitVane does when you integrate a branch.",
            "Fast-forward or merge, always merge, or rebase.",
            "The default is fast-forward or merge.",
        ],
        SettingId::ShowIntegrationChoiceMenu => &[
            "Offers the other ways of integrating next to the default one.",
            "Off shows only the default.",
            ON,
        ],
        SettingId::OfflineQuotaBytes => &[
            "How much disk offline pull request copies may use.",
            "A smaller quota keeps fewer pull requests offline.",
            "The default is 2 GiB.",
        ],
        SettingId::ShowEngineMetrics => &[
            "Shows timings of the storage engine in the status bar.",
            "It is meant for finding slowness.",
            OFF,
        ],
        SettingId::KeyboardBindings => &[
            "The key combination of every shortcut.",
            "Select a shortcut and press keys to record a new one; reset brings the original back.",
            "Every shortcut starts with its built-in keys.",
        ],
        SettingId::ReviewerCli => {
            &["The agent program used for review runs.", NEXT_RUN, "The default is Codex."]
        }
        SettingId::FeatureCli => {
            &["The agent program used for feature runs.", NEXT_RUN, "The default is Codex."]
        }
        SettingId::ConflictCli => {
            &["The agent program used for conflict runs.", NEXT_RUN, "The default is Codex."]
        }
        SettingId::CodexModel => &[
            "The model the Codex CLI uses.",
            NEXT_RUN,
            "Empty by default, which uses the program's own model.",
        ],
        SettingId::ClaudeCodeModel => &[
            "The model the Claude Code CLI uses.",
            NEXT_RUN,
            "Empty by default, which uses the program's own model.",
        ],
        SettingId::AntigravityModel => &[
            "The model the Antigravity CLI uses.",
            NEXT_RUN,
            "Empty by default, which uses the program's own model.",
        ],
        SettingId::MaxConcurrentAgents => &[
            "How many agent runs may work at the same time.",
            "Further runs wait their turn.",
            "The default is 4.",
        ],
        SettingId::ContinueWithOtherAccountAtLimit => &[
            "What a run in a virtual machine does when its subscription reaches a limit.",
            "On, it continues with another account of the same tool. Off, it waits until the limit resets.",
            "Off by default. API key accounts and runs on this computer are not affected.",
        ],
        SettingId::NetworkPolicy => &[
            "Which network access agent runs in a microVM have.",
            "Off gives none, the allow list only the listed destinations.",
            "The default is the allow list.",
        ],
        SettingId::MicrovmScratchRoot => &[
            "The folder for the temporary disks of virtual machines.",
            "A change counts after you restart GitVane.",
            "Empty by default, which uses the folder GitVane manages.",
        ],
        SettingId::CpuCount => {
            &["How many virtual processors a run gets.", VM_ONLY, "The default is 2."]
        }
        SettingId::MemoryBytes => {
            &["How much memory a run gets.", VM_ONLY, "The default is 1 GiB."]
        }
        SettingId::RuntimeSeconds => &[
            "The longest time one run may take.",
            "A run that reaches it is stopped; up to 30 minutes of waiting for your approval do not count.",
            "The default is one hour.",
        ],
        SettingId::OutputBytes => {
            &["The most output one run may produce.", VM_ONLY, "The default is 64 MiB."]
        }
        SettingId::WorktreeParentTemplate => &[
            "The folder new worktrees are created in; {repo} and {branch} are replaced by their names.",
            "With {branch} the path is the worktree folder itself. Worktrees of remote repositories ignore it.",
            "Empty by default, which creates them beside the repository folder.",
        ],
        SettingId::WorktreeBranchPrefix => &[
            "Text put in front of the name of a branch that a new worktree creates.",
            "It applies to worktrees you create afterwards.",
            "Empty by default, which keeps the name you give a branch.",
        ],
        SettingId::StructuralMerge => &[
            "Merges code by its structure, which resolves more conflicts than comparing lines.",
            "Off compares lines only.",
            ON,
        ],
        SettingId::PullRequestsAutomaticSync => &[
            "Keeps the pull requests of this repository up to date in the background.",
            "Off updates them only when you refresh; it applies when the list is loaded next.",
            ON,
        ],
    }
}
pub const fn signing_about(key: SigningKey) -> &'static About {
    match key {
        SigningKey::Format => &[
            "The kind of signature put on commits and tags.",
            "OpenPGP, SSH and X.509 need matching keys.",
            "Git uses OpenPGP when nothing is set.",
        ],
        SigningKey::Key => &[
            "The key identifier or public key file used to sign.",
            "It applies to the next commit or tag.",
            NO_DEFAULT,
        ],
        SigningKey::CommitSign => {
            &["Signs every commit you make.", "Off makes unsigned commits.", OFF]
        }
        SigningKey::TagSign => &["Signs every tag you make.", "Off makes unsigned tags.", OFF],
        SigningKey::GpgProgram => &[
            "The program that creates OpenPGP signatures; X.509 uses gpgsm.",
            "Set it when yours is not found by name.",
            "Git uses gpg when nothing is set.",
        ],
        SigningKey::SshProgram => &[
            "The program that creates SSH signatures.",
            "Set it when yours is not found by name.",
            "Git uses ssh-keygen when nothing is set.",
        ],
    }
}
pub const fn tool_about(group: ToolGroup) -> &'static About {
    match group {
        ToolGroup::Read => &[
            "Lets an agent see status, changes and files of its run's own copy and search it.",
            ASK_TOOL,
            TOOL_CHANGE,
        ],
        ToolGroup::Worktree => &[
            "Lets an agent suggest how to resolve a conflict in its run's own copy.",
            ASK_TOOL,
            TOOL_CHANGE,
        ],
        ToolGroup::Reviews => {
            &["Lets an agent draft a suggestion for a review.", ASK_TOOL, TOOL_CHANGE]
        }
        ToolGroup::Tickets => &[
            "Lets an agent suggest links between tickets in a team document.",
            ASK_TOOL,
            TOOL_CHANGE,
        ],
        ToolGroup::Delivery => {
            &["Lets an agent suggest the commit that is handed over to you.", ASK_TOOL, TOOL_CHANGE]
        }
    }
}
pub const fn capability_about(capability: CompanionCapability) -> &'static About {
    match capability {
        CompanionCapability::SubmitReviews => &[
            "This companion may approve pull requests and request changes.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::WriteReviews => &[
            "This companion may write, answer and submit review comments.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::ManagePullRequests => &[
            "This companion may rerun checks and change reviewers, labels and draft state.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::MergePullRequests => &[
            "This companion may merge pull requests; Face ID is asked each time.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::ChangeRepository => &[
            "This companion may stage, commit, stash and switch branches.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::SyncRepository => &[
            "This companion may fetch, pull and push the current branch, never force push.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::RewriteRepository => &[
            "This companion may delete, discard, rebase and restack; Face ID is asked each time.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::OverwriteRemote => &[
            "This companion may overwrite the remote after a rejected push; it needs fetch, pull and push too, and Face ID each time.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::StartAgents => &[
            "This companion may start, pause, resume and stop agent runs and flows; Face ID for each start.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::WriteIssues => &[
            "This companion may comment on issues and change their state.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::DecideApprovals => {
            &["This companion may approve or reject waiting flows.", PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::DecideToolCalls => &[
            "This companion may allow or deny single tool calls and read their arguments.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::ReadToolOutput => &[
            "This companion may read what agent tools returned, file contents included.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::SteerRuns => &[
            "This companion may send instructions to running agents.",
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::CancelRuns => {
            &["This companion may cancel agent runs.", PHONE_CHANGE, PHONE_DEFAULT]
        }
    }
}
pub const fn account_field_about(field: AccountField, kind: IntegrationKind) -> &'static About {
    match field {
        AccountField::Token if matches!(kind, IntegrationKind::GitLab) => &[
            "A token with the api scope, to read repositories and submit reviews.",
            "It is kept in the system keychain.",
            "When editing, empty keeps the stored token.",
        ],
        AccountField::Token if matches!(kind, IntegrationKind::GitHub) => &[
            "A token with repository read access and permission to submit reviews.",
            "It is kept in the system keychain.",
            "When editing, empty keeps the stored token.",
        ],
        AccountField::Token if matches!(kind, IntegrationKind::Forgejo) => &[
            "A token with read:user, write:repository and write:issue.",
            "It is kept in the system keychain. The API address is the web address plus /api/v1.",
            "When editing, empty keeps the stored token.",
        ],
        AccountField::ApiOrigin => &[
            "The address of the server's programming interface.",
            "Change it for a self-hosted server.",
            NO_DEFAULT,
        ],
        AccountField::WebOrigin => {
            &["The address of the server's web pages.", "Links you open go there.", NO_DEFAULT]
        }
        AccountField::Token => &[
            "The access token GitVane signs in with.",
            "It is kept in the system keychain.",
            "When editing, empty keeps the stored token.",
        ],
        AccountField::Proxy => &[
            "A proxy server for connections to this account.",
            "Empty connects directly or as the system says.",
            EMPTY,
        ],
        AccountField::TrustedRoot => &[
            "An extra certificate to trust for this server.",
            "Needed for a server with its own certificate authority.",
            EMPTY,
        ],
        AccountField::BaseUrl => &[
            "The address of the tracker.",
            "It cannot be changed for a stored connection.",
            NO_DEFAULT,
        ],
        AccountField::Email => &[
            "The address of your account at the tracker.",
            "It is used together with the token to sign in.",
            NO_DEFAULT,
        ],
        AccountField::Label => &[
            "The name this connection has in GitVane.",
            "It changes only what you see.",
            NO_DEFAULT,
        ],
    }
}
pub const fn ai_help_field_about(field: AiHelpFormField) -> &'static About {
    match field {
        AiHelpFormField::Address => &[
            "The address of the model server on this computer.",
            "AI help sends its requests there.",
            NO_DEFAULT,
        ],
        AiHelpFormField::SharedModel => {
            &["The model used for all AI help functions.", AFTER_SAVE, NO_DEFAULT]
        }
        AiHelpFormField::MessageModel => {
            &["The model that writes commit messages.", AFTER_SAVE, NO_DEFAULT]
        }
        AiHelpFormField::ExplainModel => {
            &["The model that explains changes.", AFTER_SAVE, NO_DEFAULT]
        }
        AiHelpFormField::SplitModel => {
            &["The model that suggests how to split changes.", AFTER_SAVE, NO_DEFAULT]
        }
    }
}
pub const fn model_field_about(field: ModelField) -> &'static About {
    match field {
        ModelField::Label => {
            &["The name this account has in GitVane.", "It changes only what you see.", NO_DEFAULT]
        }
        ModelField::Url => &[
            "The address of the service that answers the requests.",
            "Requests and the key go to this address.",
            NO_DEFAULT,
        ],
        ModelField::Model => &["The model this account asks for.", NEXT_RUN, NO_DEFAULT],
        ModelField::Key => &[
            "The API key of the service, billed by that service.",
            "It is kept in the system keychain; a new key replaces the stored one.",
            NO_DEFAULT,
        ],
        ModelField::LimitUsd => &[
            "The most one run may spend with this account, in US dollars.",
            "A run ends when the cost the service reports reaches it.",
            "The stored limit is shown here.",
        ],
        ModelField::LimitTokens => &[
            "The most tokens one run may use; cache reads count a tenth, and no cost is reported.",
            "A run ends at this many; the request that crosses it still finishes.",
            "The stored limit is shown here.",
        ],
    }
}
pub const fn layer_field_about(field: LayerField) -> &'static About {
    match field {
        LayerField::Name => {
            &["The name of the new layer.", "You pick the layer by this name.", NO_DEFAULT]
        }
        LayerField::Packages => &[
            "The packages built into the layer.",
            "Nixpkgs attribute names, separated by spaces; runs that use the layer get them.",
            EMPTY,
        ],
        LayerField::Flake => &[
            "A Nix flake that describes the layer.",
            "A nixpkgs flake attribute; the base revision is pinned by itself.",
            EMPTY,
        ],
    }
}
pub const fn menu_about(command: &ManagedCommand) -> &'static About {
    match command {
        ManagedCommand::SetModelEnabled { .. } => &ABOUT_MENU_ENABLE,
        ManagedCommand::SignInModel { .. }
        | ManagedCommand::BeginAntigravityTerms { account: Some(_), sign_in: true } => {
            &ABOUT_MENU_SIGN_IN
        }
        ManagedCommand::BeginAntigravityTerms { sign_in: false, .. } => &ABOUT_MENU_TERMS,
        ManagedCommand::DownloadAntigravity => &ABOUT_MENU_DOWNLOAD_ANTIGRAVITY,
        ManagedCommand::SignOutModel(_) => &ABOUT_MENU_SIGN_OUT,
        ManagedCommand::OpenLink(_) => &ABOUT_MENU_OPEN_LINK,
        ManagedCommand::CopyText(..) => &ABOUT_MENU_COPY,
        ManagedCommand::TestModelKey(_) => &ABOUT_MENU_TEST_KEY,
        ManagedCommand::BeginReplaceModelKey(_) => &ABOUT_MENU_REPLACE_KEY,
        ManagedCommand::SetModelAutomatic { .. } => &ABOUT_MENU_AUTOMATIC,
        ManagedCommand::BeginModelLimit { .. } => &ABOUT_MENU_LIMIT,
        ManagedCommand::BeginRenameModel { .. } => &ABOUT_MENU_RENAME,
        ManagedCommand::SetModelConcurrency { .. } => &ABOUT_MENU_CONCURRENCY,
        ManagedCommand::ReorderModels { .. } => &ABOUT_MENU_ORDER,
        ManagedCommand::BeginRemoveModel { .. } => &ABOUT_MENU_REMOVE,
        ManagedCommand::Disconnect(_)
        | ManagedCommand::RemoveTracker(_)
        | ManagedCommand::RemoveLeftoverCredentials(_)
        | ManagedCommand::BeginRemoveTracker(_)
        | ManagedCommand::BeginEditTracker(_)
        | ManagedCommand::RemoveModel { .. }
        | ManagedCommand::RenameModel { .. }
        | ManagedCommand::AddModel { .. }
        | ManagedCommand::ReplaceModelKey { .. }
        | ManagedCommand::SetModelLimit { .. }
        | ManagedCommand::ConnectModel(_)
        | ManagedCommand::BeginAntigravityTerms { account: None, sign_in: true }
        | ManagedCommand::ConfirmAntigravityTerms { .. }
        | ManagedCommand::AcceptAntigravityTerms
        | ManagedCommand::CancelModelLogin(_)
        | ManagedCommand::BeginAddModelKey
        | ManagedCommand::SubmitModelCode { .. }
        | ManagedCommand::SetModelMenu(_)
        | ManagedCommand::ActivateLayer(_)
        | ManagedCommand::RemoveLayer(_)
        | ManagedCommand::BuildLayer { .. }
        | ManagedCommand::RefreshLayers
        | ManagedCommand::FetchGuestLayer(_)
        | ManagedCommand::RemoveGuestLayer(_)
        | ManagedCommand::RemoveAllGuestLayers
        | ManagedCommand::PruneGuestLayers
        | ManagedCommand::RefreshGuestLayers
        | ManagedCommand::RefreshStorage
        | ManagedCommand::BeginRevokeConsent { .. }
        | ManagedCommand::RevokeConsent(_)
        | ManagedCommand::PairCompanion
        | ManagedCommand::SettleCompanion { .. }
        | ManagedCommand::AllowCompanion { .. }
        | ManagedCommand::BeginRevokeCompanion { .. }
        | ManagedCommand::RevokeCompanion(_)
        | ManagedCommand::ManageCompanion(_)
        | ManagedCommand::ShowCompanionPairing(_)
        | ManagedCommand::ShowCompanionDetails(_)
        | ManagedCommand::Fetch(_)
        | ManagedCommand::Push(_)
        | ManagedCommand::SetAiHelpSettings(_)
        | ManagedCommand::RevokeAiHelpConsent { .. } => &ABOUT_ROW_MODEL_ACCOUNT,
    }
}

pub const fn page_about(page: ManagedPage) -> &'static About {
    match page {
        ManagedPage::GitAccounts => &[
            "Your GitHub, GitLab and Forgejo accounts and YouTrack and Jira trackers.",
            "Connecting enables pull requests, checks and tickets; removing one stops them.",
            "Nothing is connected until you connect it.",
        ],
        ManagedPage::TeamSpace => &[
            "Spaces share reviews, programmes and notes on code with your team, end-to-end encrypted; the relay cannot read them.",
            "Linking a repository shares them with every member; removing a device ends its access.",
            "Nothing is shared until you link it.",
        ],
        ManagedPage::ModelProviders => &[
            "The subscriptions and API keys agents run with. The menu of an account enables it, orders it, limits its parallel runs and spending and says whether it is picked automatically.",
            "A disabled account is not used; the order decides which one is tried first.",
            "A new account is enabled.",
        ],
        ManagedPage::AiHelp => &[
            "Short answers from a model for commit messages, explanations and splitting changes.",
            "Saving a service turns it on; GitVane asks before content leaves this computer.",
            "AI help is off.",
        ],
        ManagedPage::GuestImage => &[
            "The system image agent runs in a microVM start from.",
            "Fetching downloads it once and it stays unchanged; removing frees the disk space.",
            "It is not downloaded until you fetch it.",
        ],
        ManagedPage::UserLayers => &[
            "Your own tools added to the guest image; the image itself never changes.",
            "Activating a layer makes its packages available to new runs.",
            "No layer is active until you choose one.",
        ],
        ManagedPage::EngineRemotes => &[
            "The remotes and remote computers GitVane works with.",
            "Fetch and push act on the current branch; revoking an approval asks again next time.",
            "Nothing is approved until you approve it.",
        ],
        ManagedPage::RepositoryAccess => &[
            "The folders GitVane may open on this computer.",
            "Revoke takes access back; choose the folder again to restore it.",
            "Access never expires by itself.",
        ],
        ManagedPage::Companion => &[
            "Companions, such as a phone, that follow your repositories, agent runs and approvals.",
            "Each permission of a companion can be switched on or off under Manage.",
            "A newly paired companion can only read.",
        ],
        ManagedPage::About => &[
            "The installed version, where GitVane keeps its data and how much it uses.",
            "Refreshing reads the sizes again.",
            SHOWN,
        ],
    }
}
pub const RULES_ABOUT: About = [
    "Rules that are on are added to new runs that write, review or resolve conflicts, here or in a microVM, not to planning runs. GitVane keeps them for this repository, not in a file.",
    "You see them in the run's instructions; runs that already exist do not change. Do not put passwords or tokens into them.",
    "There are no rules until you add one.",
];
pub const RULE_SWITCH_ABOUT: About = [
    "Whether new runs get this sentence.",
    "Off keeps the sentence here but leaves it out.",
    "A new rule is on.",
];
pub const RULE_FIELD_ABOUT: About = [
    "One sentence in your own words, for example: Run the tests before you finish.",
    "Do not enter secrets. Name the variable that holds them instead.",
    "Empty for a new rule.",
];
pub const SKILLS_ABOUT: About = [
    "A skill is a SKILL.md file in .gitvane/skills/<name>/ or .claude/skills/<name>/. Add, change or delete it in the repository.",
    "A skill that is on is added to new runs. It goes off when its text changes, because anyone who can change the repository can change it.",
    "Off until you switch it on.",
];
pub const SKILL_SWITCH_ABOUT: About = [
    "Whether new runs get this skill.",
    "On adds the text shown under View, for as long as the file stays unchanged. A changed or deleted file is off. Links, hidden characters, other than plain text or over 12 KiB are not usable.",
    "Off by default.",
];
pub const MCP_ABOUT: About = [
    "Writing runs on this computer with Claude Code or Codex get the servers that are on, also those of a flow. Antigravity runs only in a microVM.",
    "Not passed to runs in a microVM or to review or conflict runs. Servers from .mcp.json in the repository are listed here.",
    "Off until you switch it on.",
];
pub const SERVER_SWITCH_ABOUT: About = [
    "Whether writing runs, also those of a flow, get this server.",
    "Switching on shows the exact command or address and asks. Any change switches it off again. A name, command, address or variable that is not allowed makes it unusable.",
    "Off by default.",
];
pub const SERVER_NAME_ABOUT: About = [
    "The name agent programs show for this server's tools.",
    "Letters, digits, - and _, up to 40. Not claude, codex, gitvane..., __ or a trailing _.",
    "There is no default.",
];
pub const SERVER_TARGET_ABOUT: About = [
    "A program name such as npx, a full path outside the repository, or an https:// address.",
    "The server starts outside the repository.",
    "There is no default.",
];
pub const SERVER_ARGUMENTS_ABOUT: About = [
    "One argument per line. Leave empty for an address. Never enter passwords or tokens here.",
    "No relative paths, no paths inside the repository and no ${.",
    "Empty by default.",
];
pub const SERVER_VARIABLES_ABOUT: About = [
    "Names only, separated by spaces. The values are read from GitVane's environment when a run starts. Very short values are not hidden in stored output.",
    "For an address, one name: Codex sends its value as the bearer token, Claude Code runs send none.",
    "Empty by default.",
];

pub const ABOUT_REACH_OFF: About =
    [super::COMPANION_ENDPOINT_OFF, "Pairing a companion makes this computer reachable.", SHOWN];
pub const ABOUT_REACH_NO_RELAY: About = [
    super::COMPANION_REACH_NO_RELAY,
    "Details shows the fingerprint, addresses and relay. Listening starts when you pair a companion.",
    SHOWN,
];
pub const ABOUT_REACH_NOT_OFFERED: About = [
    super::COMPANION_REACH_NOT_OFFERED,
    "Details shows the fingerprint, addresses and relay. Listening starts when you pair a companion.",
    SHOWN,
];
pub const ABOUT_REACH_UNREACHABLE: About = [
    super::COMPANION_REACH_UNREACHABLE,
    "Details shows the fingerprint, addresses and relay. Listening starts when you pair a companion.",
    SHOWN,
];
pub const ABOUT_REACH_RELAY: About = [
    super::COMPANION_REACH_RELAY,
    "Details shows the fingerprint, addresses and relay. Listening starts when you pair a companion.",
    SHOWN,
];
pub const ABOUT_REACH_RELAY_DOWN: About = [
    super::COMPANION_REACH_RELAY_DOWN,
    "Details shows the fingerprint, addresses and relay. Listening starts when you pair a companion.",
    SHOWN,
];

pub const fn credential_about(reason: CredentialStoreUnavailableReason) -> &'static About {
    match reason {
        CredentialStoreUnavailableReason::Slow => &[
            super::ACCOUNT_CREDENTIAL_WAITING,
            "Disconnect removes the account, so you can connect it again.",
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::PromptPending => &[
            super::ACCOUNT_CREDENTIAL_PROMPT_CLOSED,
            "Disconnect removes the account, so you can connect it again.",
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Locked => &[
            super::ACCOUNT_CREDENTIAL_LOCKED,
            "Disconnect removes the account, so you can connect it again.",
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Denied => &[
            super::ACCOUNT_CREDENTIAL_DENIED,
            "Disconnect removes the account, so you can connect it again.",
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::ServiceMissing => &[
            super::ACCOUNT_CREDENTIAL_SERVICE_MISSING,
            "Disconnect removes the account, so you can connect it again.",
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Unopenable => &[
            super::ACCOUNT_CREDENTIAL_UNOPENABLE,
            "Disconnect removes the account, so you can connect it again.",
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Unrecognised => &[
            super::ACCOUNT_CREDENTIAL_UNRECOGNISED,
            "Disconnect removes the account, so you can connect it again.",
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Unfinished => &[
            super::ACCOUNT_CREDENTIAL_UNFINISHED,
            "Disconnect removes the account, so you can connect it again.",
            NO_DEFAULT,
        ],
    }
}

pub const fn delivery_about(reason: NotificationRejection) -> &'static About {
    match reason {
        NotificationRejection::NoService => {
            &[super::NOTIFICATION_NO_SERVICE, "The next notification asks the system again.", SHOWN]
        }
        NotificationRejection::PermissionRefused => {
            &[super::NOTIFICATION_REFUSED, "The next notification asks the system again.", SHOWN]
        }
        NotificationRejection::TargetUnknown => &[
            super::NOTIFICATION_UNKNOWN_PLACE,
            "The next notification asks the system again.",
            SHOWN,
        ],
        NotificationRejection::LockUnavailable => &[
            super::NOTIFICATION_LOCK_UNAVAILABLE,
            "The next notification asks the system again.",
            SHOWN,
        ],
    }
}

pub const ABOUT_GROUP_ACCOUNTS: About = [
    "The GitHub, GitLab and Forgejo accounts connected to GitVane.",
    "A connected account loads repository issues and pull requests.",
    "No account is connected until you connect one.",
];

pub const ABOUT_GROUP_AI_CHOICES: About = [
    "What you answered when GitVane asked to send a repository to a service.",
    "Forget consent makes GitVane ask again.",
    "Nothing is saved until you answer once.",
];

pub const ABOUT_GROUP_SPACES: About = [
    "A space shares reviews and notes between the devices of its members.",
    "Create one, or join with an invitation from a member.",
    "This device has no space until you create or join one.",
];

pub const ABOUT_GROUP_KEPT: About = [
    "Worktrees agent runs left behind because something is only there.",
    "Open shows the folder. Discard is offered once it holds nothing of its own.",
    "Clean worktrees are removed by themselves.",
];

pub const ABOUT_GROUP_SIGNING: About = [
    "The signing settings Git really uses in this repository, and where each comes from.",
    "Nothing changes here; the fields above do.",
    "Without your own setting the Git default counts.",
];

pub const ABOUT_GROUP_REMOTE_NOTICE: About = [
    "Access to a remote repository is decided on the remote computer.",
    "Change it there.",
    "This page only tells you where.",
];

pub const ABOUT_GROUP_REMOTE_AGENTS: About = [
    super::AGENT_ACCESS_REMOTE_NOTICE,
    "The choice made there counts for runs there.",
    "Agents are not allowed until you choose.",
];

pub const ABOUT_GROUP_ENDPOINT: About = [
    super::REPO_SETTINGS_ENDPOINT_UNAVAILABLE,
    "Open the repository on the computer that holds it.",
    "This page only tells you where.",
];

pub const ABOUT_GROUP_REMOTES: About = [
    "The addresses this repository fetches from and pushes to.",
    "Add a remote in the repository view.",
    "A new repository has none.",
];

pub const ABOUT_SHORTCUT: About = [
    "The keys that run this command.",
    "Record new keys, return to the default or clear them.",
    "Each command starts with its default keys.",
];

pub const ABOUT_SYNTAX_COLOR: About = [
    "The colour of this kind of code in diffs and file views.",
    "Pick a swatch or type a hex value; reset returns to the theme.",
    "The theme decides until you choose.",
];

pub const ABOUT_ECOSYSTEM: About = [
    "Whether GitVane reads the manifests of this package system.",
    "Off leaves its dependencies out of checks and advisories.",
    "On by default.",
];

pub const ABOUT_GROUP_SPACE: About = [
    "A team space and the devices that share it.",
    "A recovery code opens it again when every device is lost.",
    "A new space asks you to keep one.",
];

pub const ABOUT_ROW_AI_TEST: About = [
    "Sends a short request to the saved service and model.",
    "It may cost money with a paid account; save changes first.",
    "Nothing is tested until you press Test.",
];

pub const ABOUT_ROW_AGENT_PROVIDER: About = [
    "Agents need at least one enabled Codex or Claude Code account to talk to a model.",
    NO_DEFAULT,
    NEXT_RUN,
];
pub const ABOUT_ROW_AGENT_IMAGE: About = [
    "The guest image agents boot from, with a Codex or Claude Code layer on it.",
    NO_DEFAULT,
    NEXT_RUN,
];
pub const ABOUT_ROW_AGENT_MAILBOX: About = [
    "Accept: a new message is handed to the recipient as soon as it arrives.",
    "Hold: a new message waits under Held until you release it.",
    "Refuse: a new message is not delivered, and its sender is told so.",
];
pub const ABOUT_ROW_AGENT_PROGRAM: About = [
    "Agents on this computer run as the Codex or Claude Code command line tool.",
    "Install at least one of them so GitVane can find it.",
    NEXT_RUN,
];
pub const ABOUT_ROW_AGENT_DENIED: About = [
    "This repository does not allow agents to run.",
    "Change this in Repository settings > Agents.",
    AT_ONCE,
];
pub const ABOUT_ROW_AGENT_SNAPSHOT: About = [
    "The prepared environment runs start from, built from the environment file at HEAD.",
    "Refresh reads its state again. Rebuild prepares it anew from that file.",
    NEXT_RUN,
];
pub const ABOUT_ROW_AGENT_CACHE: About = [
    "The disk space the stored environment snapshots take.",
    "Prune removes stored snapshots to free that space; they are prepared again when needed.",
    AT_ONCE,
];
pub const ABOUT_ROW_AGENT_HOSTS: About = [
    "The setup commands and network hosts the repository asks for.",
    "Nothing runs and nothing is reachable until you approve this exact file.",
    NEXT_RUN,
];
pub const ABOUT_ROW_AGENT_POOL: About = [
    "How many agent runs the model accounts can work on at once.",
    "Read-only here. Accounts are edited in Settings.",
    NEXT_RUN,
];

pub const ABOUT_PREVIEW_COMPOSE: About = [
    "The compose file of the pull request whose services start with the preview.",
    "A file named for local or development use is chosen by itself.",
    "Files for production, CI or tests are never chosen by themselves.",
];
pub const ABOUT_PREVIEW_DOCKERFILE: About = [
    "The Dockerfile that builds an image no registry holds.",
    "A build command in the project that names this image is used by itself.",
    "From a registry downloads the image instead.",
];
pub const ABOUT_PREVIEW_START_SCRIPT: About = [
    "A script of the project that starts the backend services and fills them with data.",
    "It runs inside the preview machine, and only after you approve the preview.",
    "A single matching script is chosen by itself. None starts the services without one.",
];
pub const ABOUT_PREVIEW_VALUES: About = [
    "Variables the compose file needs that the repository does not set.",
    "Create makes random passwords, secrets and salts; a file supplies the rest.",
    "They stay in the keychain, and the code of this pull request can read them.",
];
pub const ABOUT_PREVIEW_VALUE: About = [
    "A variable a service needs to start.",
    "Its content is never shown or written into the repository.",
    "Only pull requests you save this for receive it.",
];
