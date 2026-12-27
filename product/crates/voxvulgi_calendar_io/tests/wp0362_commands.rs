//! WP-0362 (VV-0362-TD-046, A35, A36): the command table (13 reads, 15 writes, input limits under
//! the bridge's 128 KiB) and the link rule of pasted links; Safe Mode refuses every calendar write
//! but `notes.set`. Moved from the in-src test of `commands.rs` (decision mt02-split).

use voxvulgi_calendar_io::{check_link, DESCRIPTORS, SAFE_MODE_SENTENCE};
use voxvulgi_kernel::Effect;

#[test]
fn wp0362_descriptor_counts_and_links() {
    let reads: Vec<&str> = DESCRIPTORS.iter().filter(|d| d.effect == Effect::Read).map(|d| d.name).collect();
    let writes: Vec<&str> = DESCRIPTORS.iter().filter(|d| d.effect == Effect::Write).map(|d| d.name).collect();
    assert_eq!((reads.len(), writes.len()), (13, 15));
    for name in ["resolve", "grid", "page", "strip", "event.get", "parse", "unplaced.days", "unplaced.page", "nearest", "import.preview", "attach_batch.preview", "notes.status", "attachment.read"] {
        assert!(reads.contains(&format!("sourcebook.calendar.{name}").as_str()), "{name}");
    }
    for name in ["import.start", "import.retire", "event.define", "event.confirm", "event.retire", "placement.set", "sync", "attach_batch.start", "notes.set", "notes.refresh", "notes.match", "attachment.part", "attachment.add", "attachment.set", "undo"] {
        assert!(writes.contains(&format!("sourcebook.calendar.{name}").as_str()), "{name}");
    }
    assert!(DESCRIPTORS.iter().all(|d| d.name.starts_with("sourcebook.calendar.") && d.max_input_bytes <= 96 * 1024 + usize::from(d.name.ends_with("attachment.part")) * 31 * 1024 && d.summary.ends_with('.')));
    assert_eq!(SAFE_MODE_SENTENCE, "Calendar changes need normal mode.");
    let base = ["https", "://x.example/a?b=1"].concat();
    assert_eq!(check_link(&base).unwrap(), base);
    assert!(check_link(&["HTTP", "://x.example"].concat()).is_ok());
    for bad in ["hello", "ftp://x", "https://", "https://a b", "mailto:x", "javascript:alert(1)", "two https://a https://b"] {
        assert!(check_link(bad).is_err(), "{bad}");
    }
    assert!(check_link(&format!("https://{}", "a".repeat(2_041))).is_err());
}
