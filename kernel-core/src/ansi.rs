//! Finds the commands in text that is meant for an ANSI terminal.

const ESCAPE: u8 = 0x1B;
const BACKSPACE: u8 = 0x08;

/// How many numbers of a sequence are kept. The rest is ignored.
const PARAMETERS_MAX: usize = 8;

/// What a terminal has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// Show a character and move past it.
    Print(u8),
    /// Move to the start of the next line.
    NewLine,
    /// Move to the start of the line.
    CarriageReturn,
    /// Move back by one character.
    Backspace,
    /// Change how the characters after this look.
    SetStyle(Parameters),
    /// Delete everything that is shown.
    ClearScreen,
    /// Move to a place that is counted from 0.
    MoveCursor {
        /// How many lines are above it.
        row: usize,
        /// How many characters are to the left of it.
        column: usize,
    },
}

/// The numbers in an escape sequence. A missing number is 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parameters {
    values: [u16; PARAMETERS_MAX],
    /// How many numbers end before the one that is being read.
    finished: usize,
}

impl Parameters {
    const EMPTY: Self = Self {
        values: [0; PARAMETERS_MAX],
        finished: 0,
    };

    /// The numbers in their order. There is always at least one.
    pub fn iter(&self) -> impl Iterator<Item = u16> {
        self.values.iter().copied().take(self.finished + 1)
    }

    fn with_digit(mut self, digit: u8) -> Self {
        if let Some(value) = self.values.get_mut(self.finished) {
            *value = value.saturating_mul(10).saturating_add(digit.into());
        }
        self
    }

    const fn with_separator(mut self) -> Self {
        self.finished = self.finished.saturating_add(1);
        self
    }

    /// What a sequence with these numbers means if it ends in `last`.
    fn into_command(self, last: u8) -> Option<Command> {
        let [first, second, ..] = self.values;
        match last {
            b'm' => Some(Command::SetStyle(self)),
            b'J' if first == 2 => Some(Command::ClearScreen),
            b'H' => Some(Command::MoveCursor {
                row: usize::from(first).saturating_sub(1),
                column: usize::from(second).saturating_sub(1),
            }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum State {
    Text,
    AfterEscape,
    InSequence(Parameters),
}

/// Reads text byte by byte.
#[derive(Debug)]
pub struct Parser {
    state: State,
}

impl Parser {
    /// A parser at the start of a text.
    #[must_use]
    pub const fn new() -> Self {
        Self { state: State::Text }
    }

    /// Takes the next byte, and returns the command that it completes.
    ///
    /// Sequences that are not supported are skipped.
    pub fn push(&mut self, byte: u8) -> Option<Command> {
        let (state, command) = match self.state {
            State::Text if byte == ESCAPE => (State::AfterEscape, None),
            State::Text => (State::Text, Some(text_command(byte))),
            State::AfterEscape if byte == b'[' => (State::InSequence(Parameters::EMPTY), None),
            State::AfterEscape => (State::Text, None),
            State::InSequence(parameters) => match byte {
                b'0'..=b'9' => (State::InSequence(parameters.with_digit(byte - b'0')), None),
                b';' => (State::InSequence(parameters.with_separator()), None),
                b'@'..=b'~' => (State::Text, parameters.into_command(byte)),
                _ => (State::InSequence(parameters), None),
            },
        };
        self.state = state;
        command
    }
}

impl Default for Parser {
    fn default() -> Self {
        Self::new()
    }
}

const fn text_command(byte: u8) -> Command {
    match byte {
        b'\n' => Command::NewLine,
        b'\r' => Command::CarriageReturn,
        BACKSPACE => Command::Backspace,
        _ => Command::Print(byte),
    }
}

#[cfg(test)]
mod tests {
    use std::vec;
    use std::vec::Vec;

    use super::{Command, Parser};

    fn parse(text: &str) -> Vec<Command> {
        let mut parser = Parser::new();
        text.bytes().filter_map(|byte| parser.push(byte)).collect()
    }

    fn style_numbers(text: &str) -> Vec<u16> {
        match parse(text)[..] {
            [Command::SetStyle(parameters)] => parameters.iter().collect(),
            ref commands => panic!("{commands:?} is not one style"),
        }
    }

    #[test]
    fn text_is_printed_and_control_characters_move_the_cursor() {
        assert_eq!(
            parse("a\n\r\x08"),
            [
                Command::Print(b'a'),
                Command::NewLine,
                Command::CarriageReturn,
                Command::Backspace,
            ]
        );
    }

    #[test]
    fn styles_have_all_their_numbers() {
        assert_eq!(style_numbers("\x1b[1;34m"), [1, 34]);
    }

    #[test]
    fn missing_numbers_are_zero() {
        assert_eq!(style_numbers("\x1b[m"), [0]);
        assert_eq!(style_numbers("\x1b[;1m"), [0, 1]);
    }

    #[test]
    fn too_many_or_too_large_numbers_do_no_harm() {
        assert_eq!(
            style_numbers("\x1b[1;2;3;4;5;6;7;8;9;10m"),
            [1, 2, 3, 4, 5, 6, 7, 8]
        );
        assert_eq!(style_numbers("\x1b[99999999m"), [u16::MAX]);
    }

    #[test]
    fn cursor_positions_are_counted_from_one_in_the_text() {
        let at = |row, column| vec![Command::MoveCursor { row, column }];
        assert_eq!(parse("\x1b[3;5H"), at(2, 4));
        assert_eq!(parse("\x1b[H"), at(0, 0));
    }

    #[test]
    fn only_clearing_the_whole_screen_is_supported() {
        assert_eq!(parse("\x1b[2J"), [Command::ClearScreen]);
        assert_eq!(parse("\x1b[J"), []);
    }

    #[test]
    fn unknown_sequences_are_skipped_to_their_end() {
        assert_eq!(parse("\x1b[?25ha"), [Command::Print(b'a')]);
        assert_eq!(parse("\x1b7a"), [Command::Print(b'a')]);
    }
}
