mod beside_git;
mod bookmarks;
mod change;
mod comparison;
mod history;
mod ignores;
mod operations;
mod places;
mod read;
mod references;
mod removal;
mod repository;
mod rewrite;
mod settings;
mod working_copy;
mod workspaces;

use shared_errors::Error;

pub use bookmarks::{JujutsuBookmarkChange, JujutsuExchange, JujutsuLease};
pub use change::{JujutsuChange, JujutsuChanged};
pub use comparison::{JujutsuChangedFile, JujutsuComparison, JujutsuFileContents, MAX_FILE_BYTES};
pub use history::{JujutsuHistory, JujutsuRevision, WORKING_COPY_REVISION};
pub use operations::{JujutsuStep, JujutsuSteps};
pub use references::JujutsuReference;
pub use removal::{JujutsuLeftover, JujutsuRemovalSteps};
pub use repository::JujutsuRepository;
pub use rewrite::{JujutsuPart, JujutsuRewrite, JujutsuSplit};
pub use working_copy::JujutsuStatus;
pub use workspaces::JujutsuWorkspace;

pub type Checkpoint<'a> = &'a dyn Fn() -> Result<(), Error>;
