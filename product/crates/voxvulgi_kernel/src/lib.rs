//! Sourcebook kernel (WP-0359, VV-0359-TD): the small shared types every Sourcebook crate uses.
//!
//! No engine, no store client, no file work: ids, time, typed errors, the store port trait the
//! host implements over the engine, the additive-schema guard, the lock-order assertion, the
//! process-wide save gate, command descriptors and journal entry drafts; WP-0362: the notes' time
//! shape and day bounds (`when`); WP-0372: free text stored exactly (`text`); WP-0373: the hosts
//! VoxVulgi never fetches (`domains`).

pub mod command;
pub mod domains;
pub mod error;
pub mod fetch_port;
pub mod ids;
pub mod journal_entry;
pub mod lock_order;
pub mod save_gate;
pub mod schema;
pub mod store;
pub mod store_ext;
pub mod text;
pub mod time;
pub mod when;

pub use command::{CommandDescriptor, Effect};
pub use error::{ErrorCode, SbError};
pub use fetch_port as fetch;
pub use ids::{ItemId, OperationId, SaveId};
pub use journal_entry::{subject_of, value_kind_for_field, EntryDraft, EntryKind, UnknownKind};
pub use lock_order::{LockLevel, LockToken, LockViolation};
pub use save_gate::{CancelFlag, HoldReport, SaveGate, SaveGuard};
pub use store::{StoreError, StorePort};
pub use time::{now_ms, EpochMs, MAX_EXACT_INTEGER};
