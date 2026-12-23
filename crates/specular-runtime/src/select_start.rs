//! Select and Start pressed together as one more button (`LaunchSpec::select_start`).
//!
//! Nobody presses two buttons in the same frame, and a game that sees the first one alone acts on
//! it (Start pauses most games). So the first is held back for up to `HOLD` frames: if the other
//! joins it, the game sees neither; if not, it gets the press after all, a little late, and both
//! are plain buttons until they are released.

use specular_core::input::Button;

use crate::joypad_bit;

/// How many frames Select or Start alone is held back (about 100 ms).
const HOLD: u8 = 6;

/// The buttons a game gets each frame, from the ones held. All are `joypad_bit`s.
pub struct SelectStart {
    pair: u16,
    /// Both shoulder buttons. With them, Select and Start reach the game as they are: the four
    /// together restart many DS games.
    shoulders: u16,
    /// What the two pressed together stand for.
    action: u16,
    state: State,
}

#[derive(Clone, Copy)]
enum State {
    /// Neither is held.
    Idle,
    /// One is held, and has been held back for `frames`.
    Waiting { button: u16, frames: u8 },
    /// One was released while held back: the game gets it for `frames` more, as long as it was held.
    Late { button: u16, frames: u8 },
    /// They are plain buttons until both are released.
    Plain,
    /// They were pressed together: neither reaches the game until both are released.
    Together,
}

impl SelectStart {
    /// `button` is pressed for the game while Select and Start are held together. None if games
    /// don't get that button (`joypad_bit`).
    pub fn new(button: Button) -> Option<Self> {
        let bits = |a, b| Some(joypad_bit(a)? | joypad_bit(b)?);
        Some(Self { pair: bits(Button::Select, Button::Start)?, shoulders: bits(Button::L1, Button::R1)?, action: joypad_bit(button)?, state: State::Idle })
    }

    /// The buttons the game gets this frame, `held` being held. To be called once a frame.
    pub fn frame(&mut self, held: u16) -> u16 {
        let (pair, others) = (held & self.pair, held & !self.pair);
        self.state = match self.state {
            State::Waiting { button, frames } | State::Late { button, frames } if pair == 0 && frames > 0 => State::Late { button, frames: frames - 1 },
            _ if pair == 0 => State::Idle,
            _ if held & self.shoulders == self.shoulders => State::Plain,
            State::Plain => State::Plain,
            State::Together => State::Together,
            _ if pair == self.pair => State::Together,
            State::Waiting { frames: HOLD, .. } => State::Plain,
            State::Waiting { frames, .. } => State::Waiting { button: pair, frames: frames + 1 },
            State::Idle | State::Late { .. } => State::Waiting { button: pair, frames: 1 },
        };
        match self.state {
            State::Idle | State::Waiting { .. } => others,
            State::Late { button, .. } => others | button,
            State::Plain => held,
            State::Together => others | if pair == self.pair { self.action } else { 0 },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SELECT: u16 = 1 << 2;
    const START: u16 = 1 << 3;
    const A: u16 = 1 << 8;
    const SHOULDERS: u16 = 1 << 10 | 1 << 11;
    const ACTION: u16 = 1 << 15;

    /// What the game gets, frame by frame, for the buttons held in each.
    fn given(held: &[u16]) -> Vec<u16> {
        let mut s = SelectStart::new(Button::F2).unwrap();
        held.iter().map(|&h| s.frame(h)).collect()
    }

    #[test]
    fn the_two_together_are_the_action_and_neither_reaches_the_game() {
        assert_eq!(given(&[START, START | SELECT, START | SELECT, SELECT, SELECT, 0, 0]), [0, ACTION, ACTION, 0, 0, 0, 0]);
        // Other buttons aren't touched, and it works again once both are released.
        assert_eq!(given(&[A | START | SELECT, A, SELECT, SELECT | START]), [A | ACTION, A, 0, ACTION]);
    }

    #[test]
    fn one_alone_reaches_the_game_late_and_is_then_a_plain_button() {
        assert_eq!(given(&[START; 8]), [0, 0, 0, 0, 0, 0, START, START]);
        let mut held = [START; 7].to_vec();
        held.extend([START | SELECT, 0, START]); // pressed again at once, it is held back again
        assert_eq!(given(&held)[6..], [START, START | SELECT, 0, 0]);
    }

    #[test]
    fn a_short_press_of_one_is_given_after_its_release() {
        assert_eq!(given(&[START, START, 0, 0, 0]), [0, 0, START, START, 0]);
    }

    #[test]
    fn with_both_shoulder_buttons_the_game_gets_all_four_until_the_two_are_released() {
        let held = [SHOULDERS | START | SELECT, START | SELECT, START, 0, START | SELECT];
        assert_eq!(given(&held), [SHOULDERS | START | SELECT, START | SELECT, START, 0, ACTION]);
    }
}
