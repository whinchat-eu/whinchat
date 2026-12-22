//! Pages of the conversation list (`Capabilities::conversation_paging`) and the title search
//! over all conversations (`Capabilities::conversation_search`).
//!
//! A cursor is opaque to the interface: it hands back what the backend gave. The helpers here
//! serve the backends that get the whole list from the service in one answer (or from a local
//! store) and cut pages out of it: their cursor is the offset of the next page as decimal text.

use crate::error::{Error, ErrorKind, Result};
use crate::model::{AccountId, Conversation};

/// The most conversations one page holds; a larger `limit` is cut to this.
pub const MAX_PAGE: usize = 200;

/// The longest cursor a backend takes; a longer one is refused unread.
const MAX_CURSOR: usize = 512;

/// One page of the conversation list, newest first.
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ConversationPage {
    pub conversations: Vec<Conversation>,
    /// What to pass for the next page; `None` when this was the last one.
    pub next: Option<String>,
}

/// Checks a cursor that came from outside: not longer than a backend writes.
///
/// # Errors
/// `ErrorKind::InvalidInput` for a cursor that is too long.
pub fn check_cursor(cursor: Option<&str>) -> Result<Option<&str>> {
    match cursor {
        Some(c) if c.len() > MAX_CURSOR => Err(Error::new(
            ErrorKind::InvalidInput,
            "the page cursor is too long",
        )),
        other => Ok(other),
    }
}

/// The whole list a backend fetched for a first page, kept for the next pages: they are cut
/// from the same list (the offsets stay right) and cost the service no request while it is
/// fresh. Kept for the account that read it: another account never gets it.
#[derive(Default)]
pub struct PageSnapshot(std::sync::Mutex<Option<Kept>>);

type Kept = (std::time::Instant, AccountId, Vec<Conversation>);

impl PageSnapshot {
    /// How long the next pages use the kept list.
    pub const KEEP: std::time::Duration = std::time::Duration::from_secs(120);

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Kept>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The kept list of `account` for a later page (`cursor` is `Some`) while it is fresh;
    /// `None`: fetch.
    #[must_use]
    pub fn kept(&self, account: &AccountId, cursor: Option<&str>) -> Option<Vec<Conversation>> {
        cursor?;
        self.lock()
            .as_ref()
            .filter(|(at, who, _)| who == account && at.elapsed() < Self::KEEP)
            .map(|(_, _, l)| l.clone())
    }

    /// Keeps a freshly fetched list of `account`.
    pub fn keep(&self, account: &AccountId, list: &[Conversation]) {
        *self.lock() = Some((std::time::Instant::now(), account.clone(), list.to_vec()));
    }

    /// Forgets the list (sign-out).
    pub fn clear(&self) {
        *self.lock() = None;
    }
}

/// The page at `cursor` (an offset, see the module) of `list`, which is sorted already.
///
/// # Errors
/// `ErrorKind::InvalidInput` for a cursor that is not an offset this module wrote.
pub fn page_of(
    mut list: Vec<Conversation>,
    cursor: Option<&str>,
    limit: usize,
) -> Result<ConversationPage> {
    let start = match check_cursor(cursor)? {
        None => 0,
        Some(c) => c
            .parse::<usize>()
            .ok()
            .filter(|_| c.bytes().all(|b| b.is_ascii_digit()))
            .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "not a page cursor"))?,
    };
    let limit = limit.clamp(1, MAX_PAGE);
    let total = list.len();
    let start = start.min(total);
    let end = start.saturating_add(limit).min(total);
    list.truncate(end);
    let conversations = list.split_off(start);
    let next = (end < total).then(|| end.to_string());
    Ok(ConversationPage {
        conversations,
        next,
    })
}

/// The conversations of `list` whose title holds every word of `query` (case ignored), in the
/// order of `list`, at most `limit`. An empty query finds nothing.
#[must_use]
pub fn search_titles(list: Vec<Conversation>, query: &str, limit: usize) -> Vec<Conversation> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Vec::new();
    }
    list.into_iter()
        .filter(|c| {
            let title = c.title.to_lowercase();
            words.iter().all(|w| title.contains(w.as_str()))
        })
        .take(limit.clamp(1, MAX_PAGE))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ConversationId, ConversationKind};

    fn list(n: usize) -> Vec<Conversation> {
        (0..n)
            .map(|i| Conversation {
                id: ConversationId(format!("c{i}")),
                title: format!("Room {i}"),
                kind: ConversationKind::Group,
                last_activity_ms: None,
                preview: None,
                muted: false,
                unread: 0,
            })
            .collect()
    }

    fn ids(p: &ConversationPage) -> Vec<&str> {
        p.conversations.iter().map(|c| c.id.0.as_str()).collect()
    }

    #[test]
    fn the_pages_cover_the_list_once() {
        let mut cursor: Option<String> = None;
        let mut seen = Vec::new();
        loop {
            let p = page_of(list(7), cursor.as_deref(), 3).unwrap();
            seen.extend(ids(&p).into_iter().map(str::to_string));
            match p.next {
                Some(n) => cursor = Some(n),
                None => break,
            }
        }
        let want: Vec<String> = (0..7).map(|i| format!("c{i}")).collect();
        assert_eq!(seen, want);
    }

    #[test]
    fn an_exact_fit_has_no_further_page() {
        let p = page_of(list(3), None, 3).unwrap();
        assert_eq!(ids(&p), ["c0", "c1", "c2"]);
        assert_eq!(p.next, None);
        assert!(page_of(Vec::new(), None, 3).unwrap().next.is_none());
    }

    #[test]
    fn a_cursor_past_the_end_is_an_empty_last_page() {
        let p = page_of(list(3), Some("99"), 3).unwrap();
        assert!(p.conversations.is_empty());
        assert_eq!(p.next, None);
    }

    #[test]
    fn hostile_cursors_are_refused() {
        for c in [
            "",
            "-1",
            "+1",
            " 1",
            "1 ",
            "x",
            "0x10",
            "1e3",
            "١",
            &"9".repeat(40),
        ] {
            let e = page_of(list(3), Some(c), 3).unwrap_err();
            assert_eq!(e.kind(), ErrorKind::InvalidInput, "{c:?}");
        }
        let long = "1".repeat(MAX_CURSOR + 1);
        assert_eq!(
            check_cursor(Some(&long)).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }

    #[test]
    fn the_limit_is_bounded() {
        assert_eq!(page_of(list(500), None, 0).unwrap().conversations.len(), 1);
        assert_eq!(
            page_of(list(500), None, usize::MAX)
                .unwrap()
                .conversations
                .len(),
            MAX_PAGE
        );
    }

    #[test]
    fn a_snapshot_serves_later_pages_of_its_account_only() {
        let (a, b) = (AccountId("a".into()), AccountId("b".into()));
        let snap = PageSnapshot::default();
        assert!(snap.kept(&a, Some("3")).is_none(), "nothing kept yet");
        snap.keep(&a, &list(5));
        assert!(snap.kept(&a, None).is_none(), "a first page always fetches");
        assert!(snap.kept(&b, Some("3")).is_none(), "another account");
        assert_eq!(snap.kept(&a, Some("3")).unwrap().len(), 5);
        snap.clear();
        assert!(snap.kept(&a, Some("3")).is_none());
    }

    #[test]
    fn the_title_search_needs_every_word() {
        let mut l = list(3);
        l[1].title = "Garden Club Weekly".into();
        let hits = search_titles(l.clone(), "club garden", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id.0, "c1");
        assert!(search_titles(l.clone(), "  ", 10).is_empty());
        assert_eq!(search_titles(l, "room", 1).len(), 1);
    }
}
