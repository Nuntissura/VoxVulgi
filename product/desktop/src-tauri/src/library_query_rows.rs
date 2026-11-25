
// These projections can scan large parts of the library. Admit one at a time
// before taking a database reader so queue operations retain reader capacity.
pub(crate) static LIBRARY_PROJECTION: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

