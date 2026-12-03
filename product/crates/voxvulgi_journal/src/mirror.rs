//! The mirror copy (VV-0356-TD-022, E4): a background thread copies whole lines from the
//! primary's tail into the same segment names in the mirror folder and compares by last seq.
//! It reads the primary and never writes it.

use crate::file::{read_range, segment_name, tail_line, Journal};
use crate::line::{decode_line, line_sha256};
use crate::status::{write_status_file, MirrorStatus, StatusFile};
use crate::JournalError;
use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

const PIECE: u64 = 4 * 1024 * 1024;

impl Journal {
    /// Copy the lines the mirror lacks, within `budget`; report how far behind it is.
    pub fn mirror_catch_up(&self, budget: Duration) -> Result<MirrorStatus, JournalError> {
        let started = Instant::now();
        let _one_at_a_time = self.mirror.lock().unwrap_or_else(|p| p.into_inner());
        let mirror_dir = self.config.mirror_dir.clone();
        let unavailable = |e: std::io::Error| JournalError::Unavailable { dir: mirror_dir.clone(), reason: e.to_string() };
        fs::create_dir_all(&mirror_dir).map_err(unavailable)?;
        let (segments, last) = {
            let p = self.lock();
            (p.segments.clone(), p.last.clone())
        };
        let mut last_written: Option<u32> = None;
        'segments: for segment in &segments {
            let name = segment_name(segment.number);
            let mirror_path = mirror_dir.join(&name);
            let primary_path = self.config.primary_dir.join(&name);
            let mirror_len = fs::metadata(&mirror_path).map(|m| m.len()).unwrap_or(0);
            if mirror_len > 0 {
                last_written = Some(segment.number);
            }
            if mirror_len > segment.bytes {
                return Err(JournalError::Corrupt { segment: name, line: 0, reason: "the mirror segment is longer than the primary".into() });
            }
            if mirror_len == segment.bytes {
                continue;
            }
            if mirror_len > 0 {
                let (tail, complete) = tail_line(&mirror_path).map_err(unavailable)?;
                let tail = tail.unwrap_or_default();
                let at = complete - tail.len() as u64;
                let primary = read_range(&primary_path, at, tail.len() as u64).map_err(unavailable)?;
                if complete != mirror_len || primary != tail {
                    return Err(JournalError::Corrupt { segment: name, line: 0, reason: "the mirror differs from the primary".into() });
                }
            }
            let mut out = OpenOptions::new().write(true).create(true).truncate(false).open(&mirror_path).map_err(unavailable)?;
            out.seek(SeekFrom::Start(mirror_len)).map_err(unavailable)?;
            let mut offset = mirror_len;
            let mut wrote = false;
            while offset < segment.bytes {
                if started.elapsed() >= budget {
                    if wrote {
                        out.sync_data().map_err(unavailable)?;
                    }
                    break 'segments;
                }
                let piece = read_range(&primary_path, offset, PIECE.min(segment.bytes - offset)).map_err(unavailable)?;
                self.read_bytes.fetch_add(piece.len() as u64, Ordering::Relaxed);
                let Some(end) = piece.iter().rposition(|b| *b == b'\n') else {
                    return Err(JournalError::Corrupt { segment: name, line: 0, reason: "no whole line to copy".into() });
                };
                out.write_all(&piece[..=end]).map_err(unavailable)?;
                offset += end as u64 + 1;
                wrote = true;
                last_written = Some(segment.number);
            }
            out.sync_data().map_err(unavailable)?;
        }
        let (mirror_last_seq, mirror_last_sha) = match last_written {
            Some(number) => match tail_line(&mirror_dir.join(segment_name(number))).map_err(unavailable)? {
                (Some(bytes), _) => {
                    let line = decode_line(&bytes).map_err(|e| match e {
                        JournalError::Corrupt { reason, .. } => JournalError::Corrupt { segment: segment_name(number), line: 0, reason },
                        other => other,
                    })?;
                    (line.seq, Some(line_sha256(&bytes)))
                }
                (None, _) => (0, None),
            },
            None => (0, None),
        };
        self.mirror_last_seq.store(mirror_last_seq, Ordering::SeqCst);
        let primary_last_seq = last.as_ref().map(|a| a.seq).unwrap_or(0);
        let behind = primary_last_seq.saturating_sub(mirror_last_seq);
        let equal_tail_sha = behind == 0 && mirror_last_sha.as_deref() == last.as_ref().map(|a| a.sha256.as_str());
        if let Some(sha) = &mirror_last_sha {
            let _ = write_status_file(&mirror_dir, &StatusFile { last_seq: mirror_last_seq, last_sha: sha.clone(), last_checkpoint_seq: 0 });
        }
        Ok(MirrorStatus { primary_last_seq, mirror_last_seq, behind, equal_tail_sha })
    }
}

#[cfg(test)]
mod tests {
    use crate::file::{segment_name, JournalConfig};
    use crate::test_support::{note, test_dir};
    use crate::{Journal, JournalError};
    use std::fs;
    use std::time::Duration;

    #[test]
    fn wp0359_mirror_catches_up_and_compares() {
        let dir = test_dir("mirror");
        let mut cfg = JournalConfig::new(dir.join("primary"), dir.join("mirror"));
        cfg.segment_max_bytes = 3_000;
        let journal = Journal::open(cfg).unwrap();
        for i in 0..30 {
            journal.append(&[note(&format!("m{i}"), 1, "mirror me")]).unwrap();
        }
        // a zero budget copies nothing and reports the gap
        let none = journal.mirror_catch_up(Duration::ZERO).unwrap();
        assert_eq!((none.primary_last_seq, none.mirror_last_seq, none.behind, none.equal_tail_sha), (30, 0, 30, false));
        let status = journal.mirror_catch_up(Duration::from_secs(10)).unwrap();
        assert_eq!((status.mirror_last_seq, status.behind, status.equal_tail_sha), (30, 0, true));
        assert_eq!(journal.status().mirror_last_seq, 30);
        let primary_segments = journal.status().segments;
        assert!(primary_segments > 1);
        for number in 1..=primary_segments as u32 {
            let name = segment_name(number);
            assert_eq!(fs::read(dir.join("mirror").join(&name)).unwrap(), fs::read(dir.join("primary").join(&name)).unwrap(), "{name}");
        }
        // more lines: caught up again by seq
        for i in 0..7 {
            journal.append(&[note(&format!("n{i}"), 1, "more")]).unwrap();
        }
        let behind = journal.status();
        assert_eq!(behind.last_seq - behind.mirror_last_seq, 7);
        let again = journal.mirror_catch_up(Duration::from_secs(10)).unwrap();
        assert_eq!((again.mirror_last_seq, again.behind, again.equal_tail_sha), (37, 0, true));
        // a mirror that differs from the primary is reported, not overwritten
        let last = dir.join("mirror").join(segment_name(journal.status().segments as u32));
        let mut bytes = fs::read(&last).unwrap();
        bytes.extend_from_slice(b"{}\n");
        fs::write(&last, &bytes).unwrap();
        assert!(matches!(journal.mirror_catch_up(Duration::from_secs(10)), Err(JournalError::Corrupt { .. })));
        assert_eq!(fs::read(&last).unwrap(), bytes, "the mirror is left as it is");
        // a changed byte in the mirror's last line is found before more lines are copied
        let segments = journal.status().segments;
        let n = bytes.len() - 3;
        bytes.truncate(n);
        let i = n - 3;
        bytes[i] = if bytes[i] == b'1' { b'2' } else { b'1' };
        fs::write(&last, &bytes).unwrap();
        journal.append(&[note("x", 1, "1")]).unwrap();
        if journal.status().segments == segments {
            assert!(matches!(journal.mirror_catch_up(Duration::from_secs(10)), Err(JournalError::Corrupt { .. })));
        }
    }
}
