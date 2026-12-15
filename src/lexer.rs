use std::fmt;
use std::iter::Peekable;
use std::str::Chars;

#[derive(Debug, Clone, Copy)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl fmt::Display for Pos {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.line, self.col)
    }
}

#[derive(Debug)]
pub struct Error {
    pub pos: Pos,
    pub message: String,
    pub incomplete: bool,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Pos {
    pub fn error(self, message: impl Into<String>) -> Error {
        Error {
            pos: self,
            message: message.into(),
            incomplete: false,
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum Kind {
    Word(String),
    Number(String),
    Text(String),
    Symbol(&'static str),
    End,
}

#[derive(Debug)]
pub struct Token {
    pub kind: Kind,
    pub pos: Pos,
}

struct Lexer<'a> {
    chars: Peekable<Chars<'a>>,
    pos: Pos,
}

impl Lexer<'_> {
    fn bump(&mut self) -> Option<char> {
        let c = self.chars.next()?;
        if c == '\n' {
            self.pos.line += 1;
            self.pos.col = 1;
        } else {
            self.pos.col += 1;
        }
        Some(c)
    }

    fn take(&mut self, expected: char) -> bool {
        if self.chars.peek() == Some(&expected) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn digits(&mut self, text: &mut String) {
        while self.chars.peek().is_some_and(char::is_ascii_digit) {
            text.push(self.bump().unwrap());
        }
    }

    fn string(&mut self, quote: char, start: Pos) -> Result<Kind> {
        let mut text = String::new();
        while let Some(c) = self.bump() {
            match c {
                c if c == quote => return Ok(Kind::Text(text)),
                '\n' | '\r' => break,
                '\\' => text.push(match self.bump() {
                    Some('n') => '\n',
                    Some('t') => '\t',
                    Some('r') => '\r',
                    Some(c @ ('\\' | '\'' | '"')) => c,
                    _ => return Err(start.error("invalid string escape")),
                }),
                _ => text.push(c),
            }
        }
        Err(start.error("unterminated string"))
    }

    fn token(&mut self) -> Result<Token> {
        loop {
            let pos = self.pos;
            let Some(c) = self.bump() else {
                return Ok(Token {
                    kind: Kind::End,
                    pos,
                });
            };
            let kind = match c {
                c if c.is_whitespace() => continue,
                '/' if self.take('/') => {
                    while self.bump().is_some_and(|c| c != '\n') {}
                    continue;
                }
                '/' if self.take('*') => {
                    loop {
                        match self.bump() {
                            Some('*') if self.take('/') => break,
                            None => {
                                return Err(Error {
                                    incomplete: true,
                                    ..pos.error("unterminated block comment")
                                });
                            }
                            _ => {}
                        }
                    }
                    continue;
                }
                '\'' | '"' => self.string(c, pos)?,
                '0'..='9' => {
                    let mut text = c.to_string();
                    self.digits(&mut text);
                    if self.take('.') {
                        text.push('.');
                        self.digits(&mut text);
                    }
                    if self.take('e') || self.take('E') {
                        text.push('e');
                        if self.take('-') {
                            text.push('-');
                        } else {
                            self.take('+');
                        }
                        self.digits(&mut text);
                    }
                    Kind::Number(text)
                }
                c if c.is_alphabetic() || c == '_' || c == '$' => {
                    let mut name = c.to_string();
                    while self
                        .chars
                        .peek()
                        .is_some_and(|&c| c.is_alphanumeric() || c == '_' || c == '$')
                    {
                        name.push(self.bump().unwrap());
                    }
                    Kind::Word(name)
                }
                _ => Kind::Symbol(match c {
                    '(' => "(",
                    ')' => ")",
                    '{' => "{",
                    '}' => "}",
                    '[' => "[",
                    ']' => "]",
                    ';' => ";",
                    ',' => ",",
                    ':' => ":",
                    '?' => "?",
                    '.' => ".",
                    '+' | '-' if self.take(c) => {
                        return Err(pos.error("unsupported increment or decrement operator"));
                    }
                    '+' if self.take('=') => "+=",
                    '-' if self.take('=') => "-=",
                    '*' if self.take('=') => "*=",
                    '/' if self.take('=') => "/=",
                    '%' if self.take('=') => "%=",
                    '+' => "+",
                    '-' => "-",
                    '*' => "*",
                    '/' => "/",
                    '%' => "%",
                    '>' if self.take('=') => ">=",
                    '>' => ">",
                    '<' if self.take('=') => "<=",
                    '<' => "<",
                    '=' if self.take('=') => {
                        if self.take('=') {
                            "==="
                        } else {
                            return Err(pos.error("use === for strict equality"));
                        }
                    }
                    '!' if self.take('=') => {
                        if self.take('=') {
                            "!=="
                        } else {
                            return Err(pos.error("use !== for strict inequality"));
                        }
                    }
                    '=' => "=",
                    '!' => "!",
                    _ => return Err(pos.error(format!("unexpected character {c:?}"))),
                }),
            };
            return Ok(Token { kind, pos });
        }
    }
}

pub fn lex(source: &str) -> Result<Vec<Token>> {
    let mut lexer = Lexer {
        chars: source.chars().peekable(),
        pos: Pos { line: 1, col: 1 },
    };
    let mut tokens = Vec::new();
    loop {
        let tok = lexer.token()?;
        let end = tok.kind == Kind::End;
        tokens.push(tok);
        if end {
            return Ok(tokens);
        }
    }
}
