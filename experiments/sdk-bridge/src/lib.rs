//! Minimal design experiment for the Rust side. One gate per pending interaction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    pub generation: u64,
    pub attempt: String,
    pub request: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Waiting,
    AnswerSent,
    Acknowledged,
    Stopping,
    Completed,
    Declined,
    Cancelled,
    Unknown,
}

#[derive(Debug)]
pub struct Gate {
    key: Key,
    state: State,
}

impl Gate {
    pub fn new(key: Key) -> Self {
        Self {
            key,
            state: State::Waiting,
        }
    }

    pub fn state(&self) -> State {
        self.state
    }

    // Reserve before writing to the transport. An I/O failure may be ambiguous.
    pub fn reserve_answer(&mut self, key: &Key) -> bool {
        if self.key != *key || self.state != State::Waiting {
            return false;
        }
        self.state = State::AnswerSent;
        true
    }

    pub fn acknowledge(&mut self, key: &Key) -> bool {
        if self.key != *key || self.state != State::AnswerSent {
            return false;
        }
        self.state = State::Acknowledged;
        true
    }

    pub fn stop(&mut self) -> bool {
        if self.state != State::Waiting {
            return false;
        }
        self.state = State::Stopping;
        true
    }

    pub fn finish(&mut self, state: State) -> bool {
        match (self.state, state) {
            (State::Acknowledged, State::Completed | State::Declined)
            | (State::Stopping, State::Cancelled) => {
                self.state = state;
                true
            }
            _ => false,
        }
    }

    pub fn disconnect(&mut self) {
        if matches!(
            self.state,
            State::Waiting | State::AnswerSent | State::Acknowledged | State::Stopping
        ) {
            self.state = State::Unknown;
        }
    }
}
