mod comparison;
mod history;
mod ignores;
mod read;
mod references;
mod repository;
mod working_copy;

use shared_errors::Error;

pub use comparison::{JujutsuChangedFile, JujutsuComparison, JujutsuFileContents, MAX_FILE_BYTES};
pub use history::{JujutsuHistory, JujutsuRevision, WORKING_COPY_REVISION};
pub use references::JujutsuReference;
pub use repository::JujutsuRepository;
pub use working_copy::JujutsuStatus;

pub type Checkpoint<'a> = &'a dyn Fn() -> Result<(), Error>;
