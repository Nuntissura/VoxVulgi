//! Operation ids of saves this process has seen (WP-0363 MT-01 S2, decision split-first), moved
//! as they were from the host's `lib.rs`; the host re-exports `Operations`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use voxvulgi_kernel::CancelFlag;

/// Operation ids of saves this process has seen, for `sourcebook.operation.cancel`.
#[derive(Default)]
pub struct Operations {
    table: Mutex<(BTreeMap<String, (&'static str, CancelFlag)>, std::collections::VecDeque<String>)>,
}

impl Operations {
    const KEEP: usize = 512;

    pub fn set(&self, op: &str, state: &'static str, cancel: &CancelFlag) {
        if let Ok(mut table) = self.table.lock() {
            let (map, order) = &mut *table;
            if map.insert(op.to_owned(), (state, cancel.clone())).is_none() {
                order.push_back(op.to_owned());
                while order.len() > Self::KEEP {
                    if let Some(old) = order.pop_front() {
                        map.remove(&old);
                    }
                }
            }
        }
    }

    pub fn cancel(&self, op: &str) -> (bool, &'static str) {
        let Ok(table) = self.table.lock() else { return (false, "unknown") };
        match table.0.get(op) {
            Some((state @ "waiting", flag)) => {
                flag.cancel();
                (true, state)
            }
            Some((state, _)) => (false, state),
            None => (false, "unknown"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wp0359_operations_cancel_only_waiting() {
        let ops = Operations::default();
        let flag = CancelFlag::new();
        ops.set("a", "waiting", &flag);
        assert_eq!(ops.cancel("a"), (true, "waiting"));
        assert!(flag.is_cancelled());
        ops.set("b", "running", &CancelFlag::new());
        assert_eq!(ops.cancel("b"), (false, "running"));
        assert_eq!(ops.cancel("zzz"), (false, "unknown"));
        for i in 0..600 {
            ops.set(&format!("op{i}"), "done", &CancelFlag::new());
        }
        assert_eq!(ops.cancel("a"), (false, "unknown"), "old operations are forgotten");
        assert_eq!(ops.cancel("op599"), (false, "done"));
    }
}
