//! Tools promoted into one MCP session: whatever `mcpm_list_tools` matched becomes part of that
//! session's `tools/list` and callable as `<server>__<tool>`, without being pinned for everyone.

/// Tools one session keeps promoted; beyond this the least recently used one is dropped.
pub const MAX_PER_SESSION: usize = 40;
/// Matches promoted by one listing.
pub const MAX_PER_LISTING: usize = 15;
/// A single queried server matching no more than this is promoted whole.
pub const SMALL_SERVER: usize = 25;

struct Entry {
    server: String,
    tool: String,
    used: u64,
}

/// Bounded LRU set. Iteration keeps insertion order, so using a tool does not reshuffle the
/// client's tool list.
#[derive(Default)]
pub struct Promoted {
    entries: Vec<Entry>,
    clock: u64,
}

impl Promoted {
    /// Adds or refreshes `tools`; true when the set of promoted tools changed.
    pub fn promote(&mut self, tools: &[(String, String)]) -> bool {
        let mut changed = false;
        for (server, tool) in tools {
            if self.touch(server, tool) {
                continue;
            }
            self.clock += 1;
            self.entries.push(Entry {
                server: server.clone(),
                tool: tool.clone(),
                used: self.clock,
            });
            changed = true;
        }
        while self.entries.len() > MAX_PER_SESSION {
            let Some(oldest) = (0..self.entries.len()).min_by_key(|&i| self.entries[i].used) else {
                break;
            };
            self.entries.remove(oldest);
        }
        changed
    }

    /// Marks a promoted tool as just used; false when it is not promoted.
    pub fn touch(&mut self, server: &str, tool: &str) -> bool {
        let Some(e) = self
            .entries
            .iter_mut()
            .find(|e| e.server == server && e.tool == tool)
        else {
            return false;
        };
        self.clock += 1;
        e.used = self.clock;
        true
    }

    /// `(server, tool)` pairs, oldest promotion first.
    pub fn list(&self) -> Vec<(String, String)> {
        self.entries
            .iter()
            .map(|e| (e.server.clone(), e.tool.clone()))
            .collect()
    }
}

/// Which matches of a listing to promote. `matches` is `(server, tool)` in listing order.
/// Nothing is promoted for an unfiltered listing, or for a big server listed without a query
/// (picking some of its tools would be arbitrary).
pub fn select(
    server: Option<&str>,
    query: Option<&str>,
    mut matches: Vec<(String, String)>,
) -> Vec<(String, String)> {
    let query = query.map(str::to_lowercase).filter(|q| !q.is_empty());
    if server.is_some() && matches.len() <= SMALL_SERVER {
        return matches;
    }
    let Some(q) = query else {
        return Vec::new();
    };
    // Tools whose name matches go before those that only mention it in their description.
    matches.sort_by_key(|(_, tool)| !tool.to_lowercase().contains(&q));
    matches.truncate(MAX_PER_LISTING);
    matches
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(n: usize) -> Vec<(String, String)> {
        (0..n).map(|i| ("s".into(), format!("t{i}"))).collect()
    }

    #[test]
    fn lru_is_bounded_and_keeps_order() {
        let mut p = Promoted::default();
        assert!(p.promote(&pairs(MAX_PER_SESSION)));
        assert!(!p.promote(&pairs(2)), "already promoted");
        assert!(p.touch("s", "t2"));
        assert!(p.promote(&[("s".into(), "new".into())]));
        let names: Vec<String> = p.list().into_iter().map(|(_, t)| t).collect();
        assert_eq!(names.len(), MAX_PER_SESSION);
        // t0..t2 were used after t3, so t3 is the one dropped.
        assert_eq!(names[..4], ["t0", "t1", "t2", "t4"]);
        assert_eq!(names.last().unwrap(), "new");
        assert!(!p.touch("s", "t3"));
    }

    #[test]
    fn selection() {
        let one = Some("s");
        assert_eq!(select(one, None, pairs(SMALL_SERVER)).len(), SMALL_SERVER);
        assert!(select(one, None, pairs(SMALL_SERVER + 1)).is_empty());
        assert!(select(None, None, pairs(3)).is_empty(), "unfiltered");
        assert!(select(None, Some(""), pairs(3)).is_empty());
        assert_eq!(select(None, Some("t"), pairs(3)).len(), 3);
        assert_eq!(select(None, Some("t"), pairs(99)).len(), MAX_PER_LISTING);
        let mut matches = pairs(30);
        matches.push(("s".into(), "Screenshot".into()));
        assert_eq!(select(one, Some("screen"), matches)[0].1, "Screenshot");
    }
}
