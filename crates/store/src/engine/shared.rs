use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
};

use shared_errors::Error;

use super::{Engine, table::ENGINE_SUBJECT};
use crate::error::store_failure;

static OPEN_ENGINES: Mutex<BTreeMap<PathBuf, Weak<Engine>>> = Mutex::new(BTreeMap::new());

pub(crate) fn open_shared(
    path: &Path,
    open: impl FnOnce(&Path) -> Result<Engine, Error>,
) -> Result<Arc<Engine>, Error> {
    let mut engines = OPEN_ENGINES
        .lock()
        .map_err(|error| store_failure("open", ENGINE_SUBJECT, &error.to_string()))?;
    engines.retain(|_, engine| engine.strong_count() > 0);
    if let Some(engine) = engines.get(path).and_then(Weak::upgrade) {
        return Ok(engine);
    }
    let engine = Arc::new(open(path)?);
    engines.insert(path.to_path_buf(), Arc::downgrade(&engine));
    Ok(engine)
}
