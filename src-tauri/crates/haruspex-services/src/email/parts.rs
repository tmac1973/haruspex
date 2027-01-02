//! Files staged for an outgoing message: pictures shown inline and
//! attachments.
//!
//! The webview sends each file once, as raw bytes (`email_part_stage`, with
//! its name and type in headers), and gets an id. `email_send` names the ids
//! it uses; they are dropped once the message is sent, or when the review
//! dialog discards the draft (`email_part_drop`). A failed send keeps them,
//! so Send can be clicked again.

use crate::sync_util::LockExt;
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use serde::Deserialize;

use super::body::{clean_name, FilePart};

/// The most a message's files may add up to, raw. Base64 makes that about
/// 24 MB on the wire, under Gmail's 25 MB.
pub const MAX_MESSAGE_BYTES: usize = 18 * 1024 * 1024;
/// The most all staged files may hold at once (several drafts, or ones
/// never sent nor discarded), for each owner.
const MAX_STAGED_BYTES: usize = 3 * MAX_MESSAGE_BYTES;
/// How long a staged file is kept: a browser page may go without discarding
/// its draft.
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);

/// A staged file an outgoing message uses.
#[derive(Clone, Debug, Deserialize, ts_rs::TS)]
#[ts(export)]
#[serde(rename_all = "camelCase")]
pub struct PartRef {
    /// The id `email_part_stage` returned.
    pub id: String,
    /// Set for a picture the HTML shows as `cid:<cid>`; absent for an
    /// attachment.
    #[serde(default)]
    #[ts(optional)]
    pub cid: Option<String>,
}

/// A message's files: inline pictures with their Content-IDs, then attachments.
pub type Resolved = (Vec<(String, FilePart)>, Vec<FilePart>);

struct Staged {
    /// The server user it is for; none in the window and on a server with no
    /// users. Nobody else's message can carry it.
    owner: Option<String>,
    at: Instant,
    part: FilePart,
}

#[derive(Default)]
struct Store {
    parts: HashMap<String, Staged>,
}

impl Store {
    fn held(&self, owner: Option<&str>) -> usize {
        self.parts
            .values()
            .filter(|s| s.owner.as_deref() == owner)
            .map(|s| s.part.bytes.len())
            .sum()
    }

    /// Drop what was staged longer than [`KEEP`] before `now`.
    fn sweep(&mut self, now: Instant) {
        self.parts
            .retain(|_, s| now.saturating_duration_since(s.at) < KEEP);
    }

    fn stage(
        &mut self,
        owner: Option<&str>,
        name: &str,
        mime: &str,
        bytes: Vec<u8>,
    ) -> Result<String, String> {
        if bytes.len() > MAX_MESSAGE_BYTES {
            return Err(format!(
                "{name} is over {} MB, more than an email can carry",
                MAX_MESSAGE_BYTES / 1024 / 1024
            ));
        }
        let now = Instant::now();
        self.sweep(now);
        if self.held(owner) + bytes.len() > MAX_STAGED_BYTES {
            return Err(
                "Too many files are waiting to be sent. Send or discard a draft first.".into(),
            );
        }
        let id = format!("part-{}", uuid::Uuid::new_v4());
        self.parts.insert(
            id.clone(),
            Staged {
                owner: owner.map(str::to_string),
                at: now,
                part: FilePart {
                    name: clean_name(name),
                    mime: mime.trim().to_string(),
                    bytes,
                },
            },
        );
        Ok(id)
    }

    /// The files of `owner`'s that `refs` names, split into inline and
    /// attached, or why not.
    fn resolve(&self, owner: Option<&str>, refs: &[PartRef]) -> Result<Resolved, String> {
        let mut inline = Vec::new();
        let mut attached = Vec::new();
        let mut total = 0usize;
        for r in refs {
            let part = self
                .parts
                .get(&r.id)
                .filter(|s| s.owner.as_deref() == owner)
                .map(|s| &s.part)
                .ok_or("A file for this message is no longer here. Add it again.")?;
            total += part.bytes.len();
            match &r.cid {
                Some(cid) => inline.push((cid.clone(), part.clone())),
                None => attached.push(part.clone()),
            }
        }
        if total > MAX_MESSAGE_BYTES {
            return Err(format!(
                "The files add up to more than {} MB, more than an email can carry",
                MAX_MESSAGE_BYTES / 1024 / 1024
            ));
        }
        Ok((inline, attached))
    }

    fn drop_ids(&mut self, owner: Option<&str>, ids: &[String]) {
        for id in ids {
            if self
                .parts
                .get(id)
                .is_some_and(|s| s.owner.as_deref() == owner)
            {
                self.parts.remove(id);
            }
        }
    }
}

fn store() -> MutexGuard<'static, Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(Mutex::default).lock_or_recover()
}

/// The files of `owner`'s that a message names, split into inline pictures
/// and attachments.
pub fn resolve(owner: Option<&str>, refs: &[PartRef]) -> Result<Resolved, String> {
    store().resolve(owner, refs)
}

/// Forget the files a sent message of `owner`'s used.
pub fn forget(owner: Option<&str>, refs: &[PartRef]) {
    let ids: Vec<String> = refs.iter().map(|r| r.id.clone()).collect();
    store().drop_ids(owner, &ids);
}

/// Hold a file for a message `owner` is writing, named `name` with MIME type
/// `mime`; its id for [`PartRef`].
pub fn stage(
    owner: Option<&str>,
    name: &str,
    mime: &str,
    bytes: Vec<u8>,
) -> Result<String, String> {
    if lettre::message::header::ContentType::parse(mime).is_err() {
        return Err(format!("{mime:?} is not a MIME type"));
    }
    store().stage(owner, name, mime, bytes)
}

/// Forget staged files of `owner`'s: a draft was discarded.
pub fn drop_ids(owner: Option<&str>, ids: &[String]) {
    store().drop_ids(owner, ids);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(id: &str, cid: Option<&str>) -> PartRef {
        PartRef {
            id: id.into(),
            cid: cid.map(str::to_string),
        }
    }

    #[test]
    fn staged_files_come_back_inline_or_attached() {
        let mut s = Store::default();
        let pic = s.stage(None, "map.png", "image/png", vec![1, 2]).unwrap();
        let doc = s
            .stage(None, "../trip.pdf", "application/pdf", vec![3])
            .unwrap();
        let (inline, attached) = s
            .resolve(None, &[r(&pic, Some("p1")), r(&doc, None)])
            .unwrap();
        assert_eq!(inline[0].0, "p1");
        assert_eq!(inline[0].1.name, "map.png");
        assert_eq!(attached[0].name, "_trip.pdf");
        s.drop_ids(None, std::slice::from_ref(&pic));
        assert!(s.resolve(None, &[r(&pic, None)]).is_err());
        assert!(s.resolve(None, &[r(&doc, None)]).is_ok());
    }

    #[test]
    fn an_unknown_id_is_an_error() {
        assert!(Store::default()
            .resolve(None, &[r("part-9", None)])
            .is_err());
    }

    #[test]
    fn a_message_over_the_limit_is_refused() {
        let mut s = Store::default();
        let half = MAX_MESSAGE_BYTES / 2 + 1;
        let a = s
            .stage(None, "a.bin", "application/octet-stream", vec![0; half])
            .unwrap();
        let b = s
            .stage(None, "b.bin", "application/octet-stream", vec![0; half])
            .unwrap();
        assert!(s.resolve(None, &[r(&a, None)]).is_ok());
        assert!(s.resolve(None, &[r(&a, None), r(&b, None)]).is_err());
        assert!(s
            .stage(
                None,
                "c.bin",
                "application/octet-stream",
                vec![0; MAX_MESSAGE_BYTES + 1]
            )
            .is_err());
    }

    #[test]
    fn the_store_holds_only_so_much_at_once() {
        let mut s = Store::default();
        for _ in 0..3 {
            s.stage(
                None,
                "a.bin",
                "application/octet-stream",
                vec![0; MAX_MESSAGE_BYTES],
            )
            .unwrap();
        }
        assert!(s
            .stage(None, "b.bin", "application/octet-stream", vec![0; 1])
            .is_err());
    }

    /// On a server with users an id someone else learns is no use to them,
    /// and one person's drafts don't use up another's room.
    #[test]
    fn a_staged_file_is_its_owners_alone() {
        let mut s = Store::default();
        let id = s
            .stage(Some("ann"), "a.pdf", "application/pdf", vec![1])
            .unwrap();
        for other in [Some("bob"), None] {
            assert!(s.resolve(other, &[r(&id, None)]).is_err());
            s.drop_ids(other, std::slice::from_ref(&id));
        }
        assert!(s.resolve(Some("ann"), &[r(&id, None)]).is_ok());
        for _ in 0..3 {
            let full = vec![0; MAX_MESSAGE_BYTES];
            s.stage(Some("bob"), "b.bin", "application/octet-stream", full)
                .unwrap();
        }
        assert!(s
            .stage(Some("bob"), "c.txt", "text/plain", vec![0])
            .is_err());
        assert!(s.stage(Some("ann"), "c.txt", "text/plain", vec![0]).is_ok());
    }

    #[test]
    fn a_staged_file_goes_after_a_day() {
        let mut s = Store::default();
        let id = s.stage(None, "a.txt", "text/plain", vec![1]).unwrap();
        let now = Instant::now();
        s.sweep(now + KEEP / 2);
        assert!(s.resolve(None, &[r(&id, None)]).is_ok());
        s.sweep(now + KEEP * 2);
        assert!(s.resolve(None, &[r(&id, None)]).is_err());
    }
}
