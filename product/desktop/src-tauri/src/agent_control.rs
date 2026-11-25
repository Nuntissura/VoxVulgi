//! Product-owned, token-authenticated agent operations; no arbitrary IPC or SQL execution.
use super::*;
use serde_json::Value;

const CATALOG: &str = include_str!("../../src/lib/agentManual.json");


pub(super) fn catalog() -> Value {
    serde_json::from_str(CATALOG).expect("embedded agent manual must be valid JSON")
}


#[cfg(test)]
mod tests {

    use super::*;

    #[test] fn catalog_and_dispatch_are_explicit() {
        let c=catalog(); assert_eq!(c["schema_version"],1);
        for name in ["jobs.list","jobs.inspect","jobs.overview","downloads.presets","downloads.pacing","downloads.enqueue","jobs.retry","jobs.cancel","downloads.restart_current","operation.get","jobs.purge_terminal_history"] {
            assert!(c["commands"].as_array().unwrap().iter().any(|v|v["name"]==name));
        }
    }

}
