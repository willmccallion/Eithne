//! What a line asks for.

use alloc::ffi::CString;
use alloc::vec::Vec;

/// A program or builtin to run, and where its input and output go.
pub struct Command {
    pub name: CString,
    pub arguments: Vec<CString>,
    /// The file that it reads instead of its standard input.
    pub input: Option<CString>,
    /// The file that it writes to instead of its standard output.
    pub output: Option<Output>,
}

pub struct Output {
    pub path: CString,
    pub mode: OutputMode,
}

#[derive(Clone, Copy)]
pub enum OutputMode {
    Replace,
    Append,
}

/// Why a line makes no sense.
pub enum SyntaxError {
    MissingCommand,
    MissingFile,
    NulCharacter,
}

impl SyntaxError {
    pub const fn message(&self) -> &'static str {
        match self {
            Self::MissingCommand => "a command is missing",
            Self::MissingFile => "a file name is missing",
            Self::NulCharacter => "a word contains a NUL character",
        }
    }
}

/// Split a line into the commands of its pipeline. An empty line has none.
pub fn parse(line: &str) -> Result<Vec<Command>, SyntaxError> {
    if line.trim().is_empty() {
        return Ok(Vec::new());
    }
    line.split('|').map(parse_command).collect()
}

fn parse_command(text: &str) -> Result<Command, SyntaxError> {
    let mut tokens = Tokens { rest: text };
    let mut words = Vec::new();
    let mut input = None;
    let mut output = None;
    while let Some(token) = tokens.next() {
        match token {
            Token::Word(word) => words.push(to_c_string(word)?),
            Token::Input => input = Some(tokens.next_path()?),
            Token::Output(mode) => {
                let path = tokens.next_path()?;
                output = Some(Output { path, mode });
            }
        }
    }
    if words.is_empty() {
        return Err(SyntaxError::MissingCommand);
    }
    Ok(Command {
        name: words.remove(0),
        arguments: words,
        input,
        output,
    })
}

fn to_c_string(word: &str) -> Result<CString, SyntaxError> {
    CString::new(word).map_err(|_| SyntaxError::NulCharacter)
}

#[derive(Clone, Copy)]
enum Token<'a> {
    Word(&'a str),
    Input,
    Output(OutputMode),
}

/// Operators, where a longer one comes before one that it starts with.
const OPERATORS: [(&str, Token<'static>); 3] = [
    ("<", Token::Input),
    (">>", Token::Output(OutputMode::Append)),
    (">", Token::Output(OutputMode::Replace)),
];

/// Splits the text of a command into words and operators.
struct Tokens<'a> {
    rest: &'a str,
}

impl Tokens<'_> {
    fn next_path(&mut self) -> Result<CString, SyntaxError> {
        match self.next() {
            Some(Token::Word(word)) => to_c_string(word),
            _ => Err(SyntaxError::MissingFile),
        }
    }
}

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        self.rest = self.rest.trim_start();
        for (operator, token) in OPERATORS {
            if let Some(rest) = self.rest.strip_prefix(operator) {
                self.rest = rest;
                return Some(token);
            }
        }
        let end = self.rest.find([' ', '<', '>']).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        self.rest = rest;
        (!word.is_empty()).then_some(Token::Word(word))
    }
}
