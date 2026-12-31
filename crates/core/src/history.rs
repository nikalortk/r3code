//! The places the user was at, as a browser keeps them.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Back,
    Forward,
}

/// It always has a current place. Two neighbours are never the same, so every step leads elsewhere.
#[derive(Clone, Debug)]
pub struct History<T> {
    places: Vec<T>,
    current: usize,
}

impl<T: Clone + PartialEq> History<T> {
    pub fn new(place: T) -> Self {
        Self { places: vec![place], current: 0 }
    }

    pub fn current(&self) -> &T {
        &self.places[self.current]
    }

    /// Goes to a new place. What was ahead is forgotten.
    pub fn push(&mut self, place: T) {
        if *self.current() != place {
            self.places.truncate(self.current + 1);
            self.places.push(place);
            self.current += 1;
        }
    }

    pub fn can_go(&self, direction: Direction) -> bool {
        self.next(direction).is_some()
    }

    /// Returns whether there was somewhere to go.
    pub fn go(&mut self, direction: Direction) -> bool {
        let next = self.next(direction);
        self.current = next.unwrap_or(self.current);
        next.is_some()
    }

    fn next(&self, direction: Direction) -> Option<usize> {
        match direction {
            Direction::Back => self.current.checked_sub(1),
            Direction::Forward => Some(self.current + 1).filter(|next| *next < self.places.len()),
        }
    }

    /// Every visit to `old` now leads to `new`.
    pub fn replace(&mut self, old: &T, new: &T) {
        let mut places: Vec<T> = Vec::with_capacity(self.places.len());
        let mut current = 0;
        for (index, place) in self.places.drain(..).enumerate() {
            let place = if place == *old { new.clone() } else { place };
            if places.last() != Some(&place) {
                places.push(place);
            }
            if index == self.current {
                current = places.len() - 1;
            }
        }
        (self.places, self.current) = (places, current);
    }
}

#[cfg(test)]
mod tests {
    use super::{Direction::*, *};

    #[test]
    fn steps_lead_back_and_forward() {
        let mut history = History::new('a');
        assert!(!history.can_go(Back) && !history.can_go(Forward));
        assert!(!history.go(Back));
        history.push('b');
        history.push('b');
        history.push('c');
        assert!(history.go(Back));
        assert_eq!(history.current(), &'b');
        assert!(history.go(Back));
        assert_eq!(history.current(), &'a');
        assert!(!history.can_go(Back) && history.can_go(Forward));
        assert!(history.go(Forward));
        // Opening what is already open keeps the way forward.
        history.push('b');
        assert!(history.can_go(Forward));
        history.push('d');
        assert!(!history.can_go(Forward));
        assert!(history.go(Back));
        assert_eq!(history.current(), &'b');
    }

    #[test]
    fn replaced_places_leave_no_step_to_the_same_place() {
        let mut history = History::new('a');
        for place in ['x', 'b', 'x', 'c'] {
            history.push(place);
        }
        history.go(Back);
        history.replace(&'x', &'b');
        assert_eq!(history.places, ['a', 'b', 'c']);
        assert_eq!(history.current(), &'b');
        history.replace(&'c', &'d');
        assert!(history.go(Forward));
        assert_eq!(history.current(), &'d');
    }
}
