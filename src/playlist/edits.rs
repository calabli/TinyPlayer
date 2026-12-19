//! Queue edits preserve the current entry, pending requests and shuffle traversal.
use super::*;

/// Advancing for a removal can promote another row, consume Play Next and
/// wrap shuffle. Save IDs and permutations, without copying media paths.
#[derive(Debug)]
pub(super) struct Removal {
    id: EntryId,
    promoted: Option<(EntryId, usize)>,
    order: Vec<usize>,
    next_up: Option<EntryId>,
    repeat_after_insert: Option<EntryId>,
    repeat_queue: std::collections::VecDeque<EntryId>,
    mode: LoopMode,
}

impl Playlist {
    // A later explicit request outranks the priority saved before deletion.
    pub(super) fn remember_priority(&mut self) {
        if let Some(before) = &mut self.removed {
            before.next_up = self.next_up;
        }
    }

    /// Removes item `i`. Returns true if the playing item was removed.
    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.items.len() {
            return false;
        }
        if self.current == Some(i) {
            self.remove_current();
            return true;
        }
        self.erase(i);
        false
    }

    fn erase(&mut self, i: usize) {
        self.edited();
        let removed = self.items.remove(i);
        self.forget_ids(|id| id == removed.id);
        self.current = self.current.filter(|&c| c != i).map(|c| c - usize::from(c > i));
        self.order.retain(|&entry| entry != i);
        for entry in &mut self.order {
            *entry -= usize::from(*entry > i);
        }
    }

    /// Takes the playing item out and moves on as Next would: a queued item
    /// first, then shuffle order, wrapping with list loop. Returns the index
    /// the item had when it was taken out, and where the item that plays now
    /// is, or None when nothing is left to play.
    pub fn remove_current(&mut self) -> Option<(usize, Option<usize>)> {
        let cur = self.current?;
        let before = Removal {
            id: self.items[cur].id,
            promoted: self.next_up().filter(|_| !self.shuffle).map(|i| (self.items[i].id, i)),
            order: self.order.clone(),
            next_up: self.next_up,
            repeat_after_insert: self.repeat_after_insert,
            repeat_queue: self.repeat_queue.clone(),
            mode: self.loop_mode,
        };
        let mut next = self.next(false);
        let old = if before.promoted.is_some_and(|(_, i)| i < cur) { cur - 1 } else { cur };
        // Wrapping around in shuffle deals a new order, which can start with
        // the very item being taken out: the one after it plays instead.
        if next == Some(old) && self.shuffle && self.items.len() > 1 {
            let pos = (self.order_pos(old) + 1) % self.items.len();
            next = Some(self.order_at(pos));
            self.current = next;
        }
        self.erase(old);
        self.removed = Some(before);
        let playing = match next {
            Some(n) if n != old => self.current,
            _ => None,
        };
        Some((old, playing))
    }

    /// A background move may finish after a different queue was opened.
    pub fn restore_item(&mut self, generation: u64, index: usize, path: String) -> Option<usize> {
        if self.generation != generation {
            return None;
        }
        let Some(before) = self.removed.take() else {
            return Some(self.insert(index, Item::new(path)));
        };
        let mut item = Item::new(path);
        item.id = before.id;
        let at = self.insert(index, item);
        if self.items[at].id != before.id {
            return Some(at);
        }
        if let Some((id, original)) = before.promoted
            && let Some(now) = self.index_of(id)
        {
            self.relocate(now, original);
        }
        self.order = before.order;
        self.current = self.index_of(before.id);
        self.next_up = before.next_up;
        if before.mode == self.loop_mode {
            self.repeat_queue = before.repeat_queue;
            self.repeat_after_insert = before.repeat_after_insert;
        }
        self.current
    }

    /// Puts `item` back at index `i` (or at the end), such as a video taken
    /// back from the recycle bin. Returns where it went.
    pub fn insert(&mut self, i: usize, item: Item) -> usize {
        let key = path_key(&item.path);
        if let Some(existing) = self.items.iter().position(|row| path_key(&row.path) == key) {
            return existing;
        }
        let i = i.min(self.items.len());
        self.edited();
        self.items.insert(i, item);
        self.current = self.current.map(|e| e + usize::from(e >= i));
        if self.shuffle {
            for entry in &mut self.order {
                *entry += usize::from(*entry >= i);
            }
            let at = self.current.map_or(self.order.len(), |c| self.order_pos(c));
            self.order.insert(at, i);
        }
        i
    }

    /// Puts `paths` (folders opened up) right after the current item, in this
    /// order, so they play once it ends; when shuffling too. With nothing
    /// current they go at the end. Returns how many went in.
    ///
    /// A path already in the list moves to its new place instead of
    /// appearing twice; the playing item stays where it is.
    pub fn insert_after_current(&mut self, paths: &[String]) -> usize {
        let mut new = dedup(expand(paths));
        if let Some(c) = self.current {
            let playing = path_key(&self.items[c].path);
            new.retain(|p| path_key(p) != playing);
        }
        let n = new.len();
        if n == 0 {
            return 0;
        }
        self.edited();
        let keys: HashSet<String> = new.iter().map(|p| path_key(p)).collect();
        self.retain_items(|item| !keys.contains(&path_key(&item.path)));
        let at = self.current.map_or(self.items.len(), |c| c + 1);
        self.items.splice(at..at, new.into_iter().map(Item::new));
        let shift = |e: usize| if e >= at { e + n } else { e };
        self.current = self.current.map(shift);
        if self.current.is_some() && self.loop_mode == LoopMode::One {
            for index in (at..at + n).rev() {
                self.repeat_queue.push_front(self.items[index].id);
            }
        }
        if self.shuffle {
            for i in &mut self.order {
                *i = shift(*i);
            }
            let pos = self.current.map_or(self.order.len(), |c| self.order_pos(c) + 1);
            self.order.splice(pos..pos, at..at + n);
        }
        n
    }

    /// Drops the items `keep` says no to, never the playing one, and keeps
    /// every index (and the shuffle order) pointing at the same items. A
    /// queued item that goes is no longer queued.
    fn retain_items(&mut self, mut keep: impl FnMut(&Item) -> bool) {
        let mut new_index = Vec::with_capacity(self.items.len());
        let mut kept = 0;
        let mut i = 0;
        let current = self.current;
        let mut removed = HashSet::new();
        self.items.retain(|item| {
            let stay = current == Some(i) || keep(item);
            if !stay {
                removed.insert(item.id);
            }
            new_index.push(stay.then_some(kept));
            kept += usize::from(stay);
            i += 1;
            stay
        });
        self.forget_ids(|id| removed.contains(&id));
        self.current = self.current.and_then(|e| new_index[e]);
        self.order = self.order.iter().filter_map(|&e| new_index[e]).collect();
    }

    /// Moves item `from` so it ends up at index `to`.
    pub fn move_item(&mut self, from: usize, to: usize) {
        let n = self.items.len();
        if from >= n || to >= n || from == to {
            return;
        }
        self.edited();
        self.relocate(from, to);
    }

    pub(super) fn relocate(&mut self, from: usize, to: usize) {
        self.positions.take();
        let item = self.items.remove(from);
        self.items.insert(to, item);
        let remap = |c| {
            if c == from {
                to
            } else if from < c && c <= to {
                c - 1
            } else if to <= c && c < from {
                c + 1
            } else {
                c
            }
        };
        self.current = self.current.map(remap);
        for i in &mut self.order {
            *i = remap(*i);
        }
    }

    /// Sort the displayed queue while retaining the current entry, queued
    /// override and the existing randomized traversal by entry identity.
    pub fn sort(&mut self, mut compare: impl FnMut(&Item, &Item) -> Ordering) {
        if self.items.len() < 2 {
            return;
        }
        self.edited();
        let mut items: Vec<_> = self.items.drain(..).enumerate().collect();
        items.sort_by(|(_, a), (_, b)| compare(a, b));
        let mut new_index = vec![0; items.len()];
        self.items.extend(items.into_iter().enumerate().map(|(new, (old, item))| {
            new_index[old] = new;
            item
        }));
        self.current = self.current.map(|i| new_index[i]);
        for i in &mut self.order {
            *i = new_index[*i];
        }
    }
}
