pub(crate) const UNDO_LIMIT: usize = 200;

pub struct Undo<T> {
    past: Vec<T>,
    future: Vec<T>,
    limit: Option<usize>,
}

impl<T> Default for Undo<T> {
    fn default() -> Self {
        Self { past: Vec::new(), future: Vec::new(), limit: Some(UNDO_LIMIT) }
    }
}

impl<T> Undo<T> {
    pub fn unlimited() -> Self {
        Self { limit: None, ..Self::default() }
    }

    pub fn len(&self) -> usize {
        self.past.len()
    }

    pub fn is_empty(&self) -> bool {
        self.past.is_empty()
    }

    /// How many steps there are to undo, and to redo.
    pub fn depth(&self) -> (usize, usize) {
        (self.len(), self.future.len())
    }

    pub fn push(&mut self, before: T) {
        if self.limit == Some(self.past.len()) {
            self.past.remove(0);
        }
        self.past.push(before);
        self.future.clear();
    }

    pub fn travel(&mut self, current: T, backwards: bool) -> Result<T, T> {
        let (from, to) = if backwards { (&mut self.past, &mut self.future) } else { (&mut self.future, &mut self.past) };
        let Some(snapshot) = from.pop() else { return Err(current) };
        to.push(current);
        Ok(snapshot)
    }

    pub fn undo(&mut self, cur: &mut T) -> bool {
        let Some(prev) = self.past.pop() else { return false };
        self.future.push(std::mem::replace(cur, prev));
        true
    }

    pub fn redo(&mut self, cur: &mut T) -> bool {
        let Some(next) = self.future.pop() else { return false };
        self.past.push(std::mem::replace(cur, next));
        true
    }
}

impl<T: PartialEq> Undo<T> {
    pub fn record(&mut self, before: T, after: &T) {
        if before != *after {
            self.push(before);
        }
    }
}
