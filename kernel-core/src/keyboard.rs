//! Turns what a PS/2 keyboard reports into typed characters.
//!
//! The keyboard reports a scan code of set 1 for each key that is pressed or
//! released. The keys are where they are on a US keyboard.

use core::mem::take;

/// Announces that the next code is about a key that the first keyboards lacked.
const EXTENDED: u8 = 0xE0;
/// Set in the code of a key that is released.
const RELEASED: u8 = 1 << 7;

const LEFT_CTRL: u8 = 0x1D;
const LEFT_SHIFT: u8 = 0x2A;
const RIGHT_SHIFT: u8 = 0x36;
const LEFT_ALT: u8 = 0x38;
const EXTENDED_RIGHT_CTRL: u8 = 0x1D;
const EXTENDED_RIGHT_ALT: u8 = 0x38;
const EXTENDED_KEYPAD_ENTER: u8 = 0x1C;
const EXTENDED_KEYPAD_SLASH: u8 = 0x35;

/// The bits of an ASCII letter that Ctrl keeps.
const CONTROL_MASK: u8 = 0x1F;

const KEY_COUNT: usize = 0x3A;

/// What each key types, by its code. 0 is nothing.
const PLAIN: &[u8; KEY_COUNT] =
    b"\0\x1b1234567890-=\x08\tqwertyuiop[]\n\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";
const SHIFTED: &[u8; KEY_COUNT] =
    b"\0\x1b!@#$%^&*()_+\x08\tQWERTYUIOP{}\n\0ASDFGHJKL:\"~\0|ZXCVBNM<>?\0*\0 ";

/// Keys that change what the others type.
#[derive(Debug, Clone, Copy)]
struct Modifiers(u8);

impl Modifiers {
    const NONE: Self = Self(0);
    const LEFT_SHIFT: Self = Self(1 << 0);
    const RIGHT_SHIFT: Self = Self(1 << 1);
    const LEFT_CTRL: Self = Self(1 << 2);
    const RIGHT_CTRL: Self = Self(1 << 3);
    const LEFT_ALT: Self = Self(1 << 4);
    const RIGHT_ALT: Self = Self(1 << 5);

    const SHIFT: Self = Self::LEFT_SHIFT.with(Self::RIGHT_SHIFT);
    const CTRL: Self = Self::LEFT_CTRL.with(Self::RIGHT_CTRL);
    const ALT: Self = Self::LEFT_ALT.with(Self::RIGHT_ALT);

    const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    const fn has_any(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// The modifier that a key is, if it is one.
    const fn from_key(key: u8, is_extended: bool) -> Option<Self> {
        match (is_extended, key) {
            (false, LEFT_SHIFT) => Some(Self::LEFT_SHIFT),
            (false, RIGHT_SHIFT) => Some(Self::RIGHT_SHIFT),
            (false, LEFT_CTRL) => Some(Self::LEFT_CTRL),
            (false, LEFT_ALT) => Some(Self::LEFT_ALT),
            (true, EXTENDED_RIGHT_CTRL) => Some(Self::RIGHT_CTRL),
            (true, EXTENDED_RIGHT_ALT) => Some(Self::RIGHT_ALT),
            _ => None,
        }
    }
}

/// Keeps track of the keys that are held down.
#[derive(Debug)]
pub struct Keyboard {
    held: Modifiers,
    is_extended: bool,
}

impl Keyboard {
    /// A keyboard where no key is held down.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            held: Modifiers::NONE,
            is_extended: false,
        }
    }

    /// Takes the next scan code, and returns the character that it types.
    pub fn push(&mut self, scancode: u8) -> Option<u8> {
        if scancode == EXTENDED {
            self.is_extended = true;
            return None;
        }
        let is_extended = take(&mut self.is_extended);
        let is_released = scancode & RELEASED != 0;
        let key = scancode & !RELEASED;

        if let Some(modifier) = Modifiers::from_key(key, is_extended) {
            self.held = if is_released {
                self.held.without(modifier)
            } else {
                self.held.with(modifier)
            };
            return None;
        }
        if is_released || self.held.has_any(Modifiers::ALT) {
            return None;
        }
        let character = if is_extended {
            extended_character(key)
        } else {
            self.character(key)
        };
        character.map(|character| self.apply_ctrl(character))
    }

    fn character(&self, key: u8) -> Option<u8> {
        let characters = if self.held.has_any(Modifiers::SHIFT) {
            SHIFTED
        } else {
            PLAIN
        };
        let character = *characters.get(usize::from(key))?;
        (character != 0).then_some(character)
    }

    /// Ctrl with a letter types a control character, like in a terminal.
    const fn apply_ctrl(&self, character: u8) -> u8 {
        if self.held.has_any(Modifiers::CTRL) && character.is_ascii_alphabetic() {
            character & CONTROL_MASK
        } else {
            character
        }
    }
}

impl Default for Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

const fn extended_character(key: u8) -> Option<u8> {
    match key {
        EXTENDED_KEYPAD_ENTER => Some(b'\n'),
        EXTENDED_KEYPAD_SLASH => Some(b'/'),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::{EXTENDED, Keyboard, LEFT_ALT, LEFT_CTRL, LEFT_SHIFT, RELEASED, RIGHT_SHIFT};

    const KEY_1: u8 = 0x02;
    const KEY_A: u8 = 0x1E;
    const KEY_C: u8 = 0x2E;
    const EXTENDED_UP: u8 = 0x48;

    const fn release(key: u8) -> u8 {
        key | RELEASED
    }

    fn typed(scancodes: &[u8]) -> Vec<u8> {
        let mut keyboard = Keyboard::new();
        scancodes
            .iter()
            .filter_map(|&scancode| keyboard.push(scancode))
            .collect()
    }

    #[test]
    fn a_key_types_when_it_is_pressed() {
        assert_eq!(
            typed(&[KEY_A, release(KEY_A), KEY_1, release(KEY_1)]),
            b"a1"
        );
    }

    #[test]
    fn shift_works_until_it_is_released() {
        let scancodes = [LEFT_SHIFT, KEY_A, KEY_1, release(LEFT_SHIFT), KEY_A];
        assert_eq!(typed(&scancodes), b"A!a");
    }

    #[test]
    fn one_shift_key_is_enough() {
        let scancodes = [LEFT_SHIFT, RIGHT_SHIFT, release(LEFT_SHIFT), KEY_A];
        assert_eq!(typed(&scancodes), b"A");
    }

    #[test]
    fn ctrl_with_a_letter_types_a_control_character() {
        assert_eq!(
            typed(&[LEFT_CTRL, KEY_C, release(LEFT_CTRL), KEY_C]),
            b"\x03c"
        );
        assert_eq!(typed(&[LEFT_CTRL, LEFT_SHIFT, KEY_C]), b"\x03");
        assert_eq!(typed(&[LEFT_CTRL, KEY_1]), b"1");
    }

    #[test]
    fn the_right_ctrl_key_works_like_the_left_one() {
        let scancodes = [
            EXTENDED,
            LEFT_CTRL,
            KEY_C,
            EXTENDED,
            release(LEFT_CTRL),
            KEY_C,
        ];
        assert_eq!(typed(&scancodes), b"\x03c");
    }

    #[test]
    fn alt_combinations_type_nothing() {
        assert_eq!(typed(&[LEFT_ALT, KEY_C, release(LEFT_ALT), KEY_C]), b"c");
    }

    #[test]
    fn shift_codes_around_an_arrow_key_are_not_the_shift_key() {
        let scancodes = [EXTENDED, LEFT_SHIFT, EXTENDED, EXTENDED_UP, KEY_A];
        assert_eq!(typed(&scancodes), b"a");
        let scancodes = [LEFT_SHIFT, EXTENDED, release(LEFT_SHIFT), KEY_A];
        assert_eq!(typed(&scancodes), b"A");
    }

    #[test]
    fn the_keypad_types_enter_and_slash() {
        assert_eq!(typed(&[EXTENDED, 0x1C, EXTENDED, 0x35]), b"\n/");
    }

    #[test]
    fn keys_without_a_character_type_nothing() {
        assert_eq!(typed(&[0x00, 0x3B, 0x7F]), b"");
    }
}
