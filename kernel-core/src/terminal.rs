//! Where text appears on a screen, and how it looks there.

use crate::ansi::{Command, Parameters, Parser};

/// How many colors have a bright version.
const DARK_COLORS: u8 = 8;

/// One of the 16 colors of a terminal, of which the last 8 are bright.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteColor(u8);

impl PaletteColor {
    /// The color of the screen at the start.
    pub const BLACK: Self = Self(0);
    /// The color of text at the start.
    pub const WHITE: Self = Self(7);

    /// Which color it is, in the order of the ANSI standard.
    #[must_use]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    const fn brightened(self) -> Self {
        Self(self.0 % DARK_COLORS + DARK_COLORS)
    }
}

/// How a character looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Style {
    /// The color of the character itself.
    pub foreground: PaletteColor,
    /// The color around it.
    pub background: PaletteColor,
}

/// A place for one character, counted from the top left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cell {
    /// How many lines are above it.
    pub row: usize,
    /// How many characters are to the left of it.
    pub column: usize,
}

/// Something that looks different on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// There is a character in this cell now.
    Character(Cell, u8, Style),
    /// Every line moved up by one, and the last one is empty.
    ScrollUp(PaletteColor),
    /// The whole screen has this color.
    Clear(PaletteColor),
}

/// Keeps track of the cursor and the style.
#[derive(Debug)]
pub struct Terminal {
    rows: usize,
    columns: usize,
    cursor: Cell,
    style: Style,
    is_bold: bool,
    parser: Parser,
}

impl Terminal {
    const PLAIN: Style = Style {
        foreground: PaletteColor::WHITE,
        background: PaletteColor::BLACK,
    };

    /// An empty terminal, or `None` if there is no space for any character.
    #[must_use]
    pub const fn new(rows: usize, columns: usize) -> Option<Self> {
        if rows == 0 || columns == 0 {
            return None;
        }
        Some(Self {
            rows,
            columns,
            cursor: Cell { row: 0, column: 0 },
            style: Self::PLAIN,
            is_bold: false,
            parser: Parser::new(),
        })
    }

    /// Takes the next byte of text, and calls `draw` with what it changes.
    pub fn write(&mut self, byte: u8, mut draw: impl FnMut(Change)) {
        if let Some(command) = self.parser.push(byte) {
            self.run(command, &mut draw);
        }
        if self.cursor.row == self.rows {
            draw(Change::ScrollUp(self.style.background));
            self.cursor.row -= 1;
        }
    }

    fn run(&mut self, command: Command, draw: &mut impl FnMut(Change)) {
        match command {
            Command::Print(character) => {
                draw(Change::Character(
                    self.cursor,
                    character,
                    self.visible_style(),
                ));
                self.advance();
            }
            Command::NewLine => self.start_line(),
            Command::CarriageReturn => self.cursor.column = 0,
            Command::Backspace => self.cursor.column = self.cursor.column.saturating_sub(1),
            Command::SetStyle(parameters) => self.set_style(&parameters),
            Command::ClearScreen => {
                draw(Change::Clear(self.style.background));
                self.cursor = Cell { row: 0, column: 0 };
            }
            Command::MoveCursor { row, column } => {
                self.cursor = Cell {
                    row: row.min(self.rows - 1),
                    column: column.min(self.columns - 1),
                }
            }
        }
    }

    const fn advance(&mut self) {
        self.cursor.column += 1;
        if self.cursor.column == self.columns {
            self.start_line();
        }
    }

    const fn start_line(&mut self) {
        self.cursor.column = 0;
        self.cursor.row += 1;
    }

    /// The style of new characters. Bold ones have a brighter color.
    const fn visible_style(&self) -> Style {
        if self.is_bold {
            Style {
                foreground: self.style.foreground.brightened(),
                ..self.style
            }
        } else {
            self.style
        }
    }

    fn set_style(&mut self, parameters: &Parameters) {
        for parameter in parameters.iter() {
            let color = |first| PaletteColor((parameter - first) as u8);
            match parameter {
                0 => {
                    self.style = Self::PLAIN;
                    self.is_bold = false;
                }
                1 => self.is_bold = true,
                30..=37 => self.style.foreground = color(30),
                40..=47 => self.style.background = color(40),
                90..=97 => self.style.foreground = color(90).brightened(),
                100..=107 => self.style.background = color(100).brightened(),
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::vec::Vec;

    use super::{Cell, Change, PaletteColor, Style, Terminal};

    const ROWS: usize = 2;
    const COLUMNS: usize = 3;

    fn changes(text: &str) -> Vec<Change> {
        let mut terminal = Terminal::new(ROWS, COLUMNS).unwrap();
        let mut changes = Vec::new();
        for byte in text.bytes() {
            terminal.write(byte, |change| changes.push(change));
        }
        changes
    }

    fn last_character(text: &str) -> (Cell, Style) {
        let mut characters = changes(text).into_iter().filter_map(|change| match change {
            Change::Character(cell, _, style) => Some((cell, style)),
            _ => None,
        });
        characters.next_back().unwrap()
    }

    /// The row and the column of the last character of `text`.
    fn last_cell(text: &str) -> (usize, usize) {
        let (cell, _) = last_character(text);
        (cell.row, cell.column)
    }

    /// The colors of and around the last character of `text`.
    fn last_colors(text: &str) -> (usize, usize) {
        let (_, style) = last_character(text);
        (style.foreground.index(), style.background.index())
    }

    #[test]
    fn a_terminal_needs_space_for_a_character() {
        assert!(Terminal::new(0, 1).is_none());
        assert!(Terminal::new(1, 0).is_none());
    }

    #[test]
    fn characters_appear_next_to_each_other() {
        let style = Style {
            foreground: PaletteColor::WHITE,
            background: PaletteColor::BLACK,
        };
        let character = |column, byte| Change::Character(Cell { row: 0, column }, byte, style);
        assert_eq!(changes("ab"), [character(0, b'a'), character(1, b'b')]);
    }

    #[test]
    fn control_characters_move_the_cursor() {
        assert_eq!(last_cell("ab\nc"), (1, 0));
        assert_eq!(last_cell("ab\rc"), (0, 0));
        assert_eq!(last_cell("ab\x08c"), (0, 1));
        assert_eq!(last_cell("\x08c"), (0, 0));
    }

    #[test]
    fn long_lines_go_on_in_the_next_row() {
        assert_eq!(last_cell("abcd"), (1, 0));
    }

    #[test]
    fn text_past_the_last_row_scrolls() {
        let scrolled = Change::ScrollUp(PaletteColor::BLACK);
        assert_eq!(changes("\n\n"), [scrolled]);
        assert_eq!(changes("\nabc").last(), Some(&scrolled));
        assert_eq!(last_cell("\n\nd"), (1, 0));
    }

    #[test]
    fn the_cursor_stays_on_the_screen() {
        assert_eq!(last_cell("\x1b[2;2Ha"), (1, 1));
        assert_eq!(last_cell("\x1b[99;99Ha"), (1, 2));
    }

    #[test]
    fn clearing_moves_to_the_start() {
        assert_eq!(changes("\x1b[2J"), [Change::Clear(PaletteColor::BLACK)]);
        assert_eq!(last_cell("\nab\x1b[2Jc"), (0, 0));
    }

    #[test]
    fn styles_last_until_they_are_reset() {
        assert_eq!(last_colors("\x1b[31;44mab"), (1, 4));
        assert_eq!(last_colors("\x1b[91;104ma"), (9, 12));
        assert_eq!(last_colors("\x1b[1;31;44m\x1b[0ma"), (7, 0));
    }

    #[test]
    fn bold_text_is_brighter_whatever_comes_first() {
        assert_eq!(last_colors("\x1b[1;34ma"), (12, 0));
        assert_eq!(last_colors("\x1b[34;1ma"), (12, 0));
        assert_eq!(last_colors("\x1b[1;92ma"), (10, 0));
    }
}
