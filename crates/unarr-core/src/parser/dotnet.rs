//! .NET's regular expressions, written out for `fancy-regex`.
//!
//! A pattern is read as .NET 8 reads one (`RegexParser`): what it refuses is
//! refused, in its words, and what it reads otherwise than the engine is
//! spelled so that both read the same. A `[` within a class is a character,
//! `[a-z-[aeiou]]` takes a class away, `{,3}` is text, `\101` is an `A`,
//! a comment and the blanks of `(?x)` go.
//!
//! What still differs: the engine matches code points and .NET halves of
//! them, so an emoji is one character here, and half of one matches nothing;
//! and the engine takes `ſ` for an `s` and `ς` for a `Σ` in another case.

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::OnceLock;

/// Why there is no expression for a pattern.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// .NET refuses the pattern, with this message.
    Refused(String),
    /// .NET takes it, and the engine has nothing that does the same.
    Unsupported(String),
}

impl std::fmt::Display for Unread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unread::Refused(message) => f.write_str(message),
            Unread::Unsupported(what) => write!(f, "{what} not supported"),
        }
    }
}

/// `RegexOptions`, those a pattern can set.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    pub ignore_case: bool,
    pub multiline: bool,
    pub singleline: bool,
    pub explicit_capture: bool,
    pub ignore_whitespace: bool,
}

impl Options {
    pub const IGNORE_CASE: Options = Options {
        ignore_case: true,
        multiline: false,
        singleline: false,
        explicit_capture: false,
        ignore_whitespace: false,
    };

    /// Sets the option of a letter; whether there is one.
    pub fn set(&mut self, letter: char, on: bool) -> bool {
        let option = match letter {
            'i' => &mut self.ignore_case,
            'm' => &mut self.multiline,
            's' => &mut self.singleline,
            'n' => &mut self.explicit_capture,
            'x' => &mut self.ignore_whitespace,
            _ => return false,
        };
        *option = on;
        true
    }

    /// The flags that turn these options into `new`, for the engine, which
    /// is told of neither `n` nor `x`.
    fn flags_to(self, new: Options) -> String {
        let pairs = [
            ('i', self.ignore_case, new.ignore_case),
            ('m', self.multiline, new.multiline),
            ('s', self.singleline, new.singleline),
        ];
        let on: String = pairs.iter().filter(|p| !p.1 && p.2).map(|p| p.0).collect();
        let off: String = pairs.iter().filter(|p| p.1 && !p.2).map(|p| p.0).collect();
        if off.is_empty() {
            on
        } else {
            format!("{on}-{off}")
        }
    }
}

/// The expression that matches what .NET's `Regex(pattern, options)` does.
/// Its groups have no names, and its references are to the engine's numbers.
pub fn translate(pattern: &str, options: Options) -> Result<String, Unread> {
    // A reference can come before its group: the first reading counts them.
    let mut count = Reader::new(pattern, options, Groups::Counted);
    count.read()?;
    let mut reader = Reader::new(pattern, options, Groups::Known(count.slots()));
    reader.read()?;
    match reader.unsupported {
        Some(what) => Err(Unread::Unsupported(what)),
        None => Ok(reader.out),
    }
}

/// The same with the groups and the references as they are written, for
/// [`super::netregex`], which has its own names for them.
pub fn with_names(pattern: &str, options: Options) -> Result<String, Unread> {
    let mut reader = Reader::new(pattern, options, Groups::AsWritten);
    reader.read()?;
    Ok(reader.out)
}

enum Groups {
    /// They are being counted: any reference is taken.
    Counted,
    /// The engine's numbers of each group, by .NET number or name.
    Known(HashMap<String, Vec<usize>>),
    AsWritten,
}

/// What a quantifier applies to: where it starts in the output, and whether
/// it can take up any text.
struct Unit {
    start: usize,
    wide: bool,
}

#[derive(PartialEq)]
enum Kind {
    Group,
    /// A look-around, which takes up no text.
    Look,
    /// `(?(1)yes|no)`.
    Conditional,
    /// The condition of one, when it is an expression.
    Condition,
}

/// An open group, and what to go back to when it closes.
struct Open {
    kind: Kind,
    start: usize,
    close: &'static str,
    options: Options,
    wide: bool,
    branches: usize,
}

struct Reader<'p> {
    pattern: &'p str,
    chars: Vec<char>,
    pos: usize,
    out: String,
    options: Options,
    open: Vec<Open>,
    /// Whether the innermost group can take up text so far.
    wide: bool,
    /// The next group is a condition.
    condition: bool,
    groups: Groups,
    /// The capturing groups so far: .NET's number or name of each.
    captures: Vec<String>,
    unnamed: usize,
    unsupported: Option<String>,
}

/// `RegexCharClass.IsBoundaryWordChar`.
fn is_word(c: char) -> bool {
    static WORD: OnceLock<fancy_regex::Regex> = OnceLock::new();
    if c.is_ascii() {
        return c.is_ascii_alphanumeric() || c == '_';
    }
    WORD.get_or_init(|| {
        fancy_regex::Regex::new(r"[\p{L}\p{Mn}\p{Nd}\p{Pc}\x{200C}\x{200D}]").expect("a class")
    })
    .is_match(c.encode_utf8(&mut [0; 4]))
    .unwrap_or(false)
}

/// The character a quantifier or `|` would be, as text.
fn push_text(out: &mut String, c: char) {
    if matches!(
        c,
        '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$'
    ) {
        out.push('\\');
    }
    out.push(c);
}

fn push_in_class(out: &mut String, c: char) {
    if matches!(c, '[' | ']' | '&' | '~' | '-' | '^' | '\\') {
        out.push('\\');
    }
    out.push(c);
}

/// Half of a pair of UTF-16, which no text of the engine has: a code point
/// that is no character stands for it.
const HALF: char = '\u{10FFFF}';

impl<'p> Reader<'p> {
    fn new(pattern: &'p str, options: Options, groups: Groups) -> Reader<'p> {
        let flags = Options::default().flags_to(options);
        Reader {
            pattern,
            chars: pattern.chars().collect(),
            pos: 0,
            out: if flags.is_empty() {
                String::new()
            } else {
                format!("(?{flags})")
            },
            options,
            open: Vec::new(),
            wide: false,
            condition: false,
            groups,
            captures: Vec::new(),
            unnamed: 0,
            unsupported: None,
        }
    }

    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.pos + ahead).copied()
    }

    fn take_if(&mut self, wanted: char) -> bool {
        let found = self.peek(0) == Some(wanted);
        self.pos += usize::from(found);
        found
    }

    fn refused(&self, why: impl std::fmt::Display) -> Unread {
        Unread::Refused(format!(
            "Invalid pattern '{}' at offset {}. {why}",
            self.pattern, self.pos
        ))
    }

    /// `AssignNameSlots`: the names are numbered after the groups without
    /// one, in the numbers that are left.
    fn slots(&self) -> HashMap<String, Vec<usize>> {
        let mut slots: HashMap<String, Vec<usize>> = HashMap::new();
        let mut names = Vec::new();
        for (i, key) in self.captures.iter().enumerate() {
            let engine = slots.entry(key.clone()).or_default();
            if engine.is_empty() && !key.starts_with(|c: char| c.is_ascii_digit()) {
                names.push(key);
            }
            engine.push(i + 1);
        }
        let mut number = self.unnamed + 1;
        for name in names {
            while slots.contains_key(&number.to_string()) {
                number += 1;
            }
            let engine = slots[name].clone();
            slots.insert(number.to_string(), engine);
        }
        slots
    }

    /// The engine's numbers of a group; `None` when there is no such group.
    fn group(&self, key: &str) -> Option<Vec<usize>> {
        match &self.groups {
            Groups::Known(slots) => slots.get(key).cloned(),
            Groups::Counted | Groups::AsWritten => Some(Vec::new()),
        }
    }

    // -- the pattern

    fn read(&mut self) -> Result<(), Unread> {
        let mut quantified = false;
        loop {
            self.blank()?;
            let Some(c) = self.peek(0) else { break };
            if self.at_quantifier() {
                return Err(self.refused(if quantified {
                    format!("Nested quantifier '{c}'.")
                } else {
                    format!("Quantifier '{c}' following nothing.")
                }));
            }
            quantified = false;
            let unit = self.atom(c)?;
            let Some(unit) = unit else { continue };
            self.wide |= unit.wide;
            self.blank()?;
            if self.at_quantifier() {
                self.quantifier(unit)?;
                quantified = true;
            }
        }
        if self.open.is_empty() {
            Ok(())
        } else {
            Err(self.refused("Not enough )'s."))
        }
    }

    /// Blanks and comments (`ScanBlank`).
    fn blank(&mut self) -> Result<(), Unread> {
        loop {
            match self.peek(0) {
                Some('\t'..='\r' | ' ') if self.options.ignore_whitespace => self.pos += 1,
                Some('#') if self.options.ignore_whitespace => {
                    while self.peek(0).is_some_and(|c| c != '\n') {
                        self.pos += 1;
                    }
                }
                Some('(') if self.peek(1) == Some('?') && self.peek(2) == Some('#') => {
                    while self.peek(0).is_some_and(|c| c != ')') {
                        self.pos += 1;
                    }
                    if !self.take_if(')') {
                        return Err(self.refused("Unterminated (?#...) comment."));
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    /// One thing of the pattern; `None` for what no quantifier applies to.
    fn atom(&mut self, c: char) -> Result<Option<Unit>, Unread> {
        let start = self.out.len();
        self.pos += 1;
        let mut wide = true;
        match c {
            '(' => {
                self.group_open(start)?;
                return Ok(None);
            }
            ')' => return self.group_close(),
            '|' => {
                self.out.push('|');
                if let Some(open) = self.open.last_mut() {
                    open.branches += 1;
                }
                return Ok(None);
            }
            '[' => {
                let class = self.class()?;
                self.out.push_str(&class);
            }
            '\\' => wide = self.escape()?,
            '^' | '$' => {
                self.out.push(c);
                wide = false;
            }
            '.' => self.out.push('.'),
            _ => push_text(&mut self.out, c),
        }
        Ok(Some(Unit { start, wide }))
    }

    /// `IsTrueQuantifier`: a `{` that opens no quantifier is text.
    fn at_quantifier(&self) -> bool {
        match self.peek(0) {
            Some('*' | '+' | '?') => true,
            Some('{') => {
                let rest = &self.chars[self.pos + 1..];
                let digits = |from: &[char]| from.iter().take_while(|c| c.is_ascii_digit()).count();
                let min = digits(rest);
                match rest.get(min) {
                    Some('}') => min > 0,
                    Some(',') => min > 0 && rest.get(min + 1 + digits(&rest[min + 1..])) == Some(&'}'),
                    _ => false,
                }
            }
            _ => false,
        }
    }

    fn quantifier(&mut self, unit: Unit) -> Result<(), Unread> {
        let c = self.chars[self.pos];
        self.pos += 1;
        let (min, max) = match c {
            '*' => (0, None),
            '+' => (1, None),
            '?' => (0, Some(1)),
            _ => {
                let min = self.decimal()?;
                let max = match self.take_if(',') {
                    false => Some(min),
                    true if self.peek(0) == Some('}') => None,
                    true => Some(self.decimal()?),
                };
                self.pos += 1;
                (min, max)
            }
        };
        self.blank()?;
        let lazy = self.take_if('?');
        if max.is_some_and(|max| min > max) {
            return Err(self.refused("Illegal {x,y} with x > y."));
        }
        if !unit.wide {
            // The engine repeats nothing that takes up no text, and once
            // says as much as many times.
            if min == 0 {
                self.out.insert_str(unit.start, "(?:");
                self.out.push_str("|)");
            }
            return Ok(());
        }
        match (c, max) {
            ('{', Some(max)) if min == max => _ = write!(self.out, "{{{min}}}"),
            ('{', Some(max)) => _ = write!(self.out, "{{{min},{max}}}"),
            ('{', None) => _ = write!(self.out, "{{{min},}}"),
            _ => self.out.push(c),
        }
        if lazy {
            self.out.push('?');
        }
        Ok(())
    }

    fn decimal(&mut self) -> Result<u32, Unread> {
        let start = self.pos;
        while self.peek(0).is_some_and(|c| c.is_ascii_digit()) {
            self.pos += 1;
        }
        let digits: String = self.chars[start..self.pos].iter().collect();
        digits
            .parse::<i32>()
            .map(|n| n as u32)
            .map_err(|_| self.refused("Capture group numbers must be less than or equal to Int32.MaxValue."))
    }

    // -- groups

    fn name(&mut self) -> String {
        let start = self.pos;
        while self.peek(0).is_some_and(is_word) {
            self.pos += 1;
        }
        self.chars[start..self.pos].iter().collect()
    }

    /// The number or the name at the reader, as a key of the groups.
    fn group_key(&mut self) -> Result<Option<String>, Unread> {
        Ok(match self.peek(0) {
            Some(c) if c.is_ascii_digit() => Some(self.decimal()?.to_string()),
            Some(c) if is_word(c) => Some(self.name()),
            _ => None,
        })
    }

    fn undefined(&self, key: &str) -> Unread {
        if key.starts_with(|c: char| c.is_ascii_digit()) {
            self.refused(format!("Reference to undefined group number {key}."))
        } else {
            self.refused(format!("Reference to undefined group name '{key}'."))
        }
    }

    fn push_open(&mut self, start: usize, kind: Kind, close: &'static str, options: Options) {
        self.open.push(Open {
            kind,
            start,
            close,
            options,
            wide: std::mem::take(&mut self.wide),
            branches: 1,
        });
    }

    /// What follows a `(` (`ScanGroupOpen`).
    fn group_open(&mut self, start: usize) -> Result<(), Unread> {
        let options = self.options;
        let condition = std::mem::take(&mut self.condition);
        if self.peek(0) != Some('?') || self.peek(1) == Some(')') {
            if condition {
                self.out.push_str("(?=");
                self.push_open(start, Kind::Condition, "))", options);
            } else if options.explicit_capture {
                self.out.push_str("(?:");
                self.push_open(start, Kind::Group, ")", options);
            } else {
                self.unnamed += 1;
                self.captures.push(self.unnamed.to_string());
                self.out.push('(');
                self.push_open(start, Kind::Group, ")", options);
            }
            return Ok(());
        }
        self.pos += 1;
        let look = match (self.peek(0), self.peek(1)) {
            (Some('='), _) => Some("(?="),
            (Some('!'), _) => Some("(?!"),
            (Some('<'), Some('=')) => Some("(?<="),
            (Some('<'), Some('!')) => Some("(?<!"),
            _ => None,
        };
        if let Some(look) = look {
            self.pos += look.len() - 2;
            self.out.push_str(look);
            let (kind, close) = if condition {
                (Kind::Condition, "))")
            } else {
                (Kind::Look, ")")
            };
            self.push_open(start, kind, close, options);
            return Ok(());
        }
        match self.peek(0) {
            Some(c @ (':' | '>')) => {
                self.pos += 1;
                if condition {
                    let _ = write!(self.out, "(?=(?{c}");
                    self.push_open(start, Kind::Condition, ")))", options);
                } else {
                    let _ = write!(self.out, "(?{c}");
                    self.push_open(start, Kind::Group, ")", options);
                }
                Ok(())
            }
            Some(c @ ('<' | '\'')) => {
                self.pos += 1;
                self.named_group(if c == '<' { '>' } else { c })?;
                self.push_open(start, Kind::Group, ")", options);
                Ok(())
            }
            Some('(') => self.conditional(start),
            _ if condition => {
                self.pos += 1;
                Err(self.refused("Unrecognized grouping construct."))
            }
            _ => {
                let mut on = true;
                while let Some(c) = self.peek(0) {
                    match c {
                        '-' => on = false,
                        '+' => on = true,
                        _ if self.options.set(c.to_ascii_lowercase(), on) => {}
                        _ => break,
                    }
                    self.pos += 1;
                }
                let flags = options.flags_to(self.options);
                match self.peek(0) {
                    Some(')') => {
                        self.pos += 1;
                        if !flags.is_empty() {
                            let _ = write!(self.out, "(?{flags})");
                        }
                        Ok(())
                    }
                    Some(':') => {
                        self.pos += 1;
                        let _ = write!(self.out, "(?{flags}:");
                        self.push_open(start, Kind::Group, ")", options);
                        Ok(())
                    }
                    _ => {
                        self.pos = (self.pos + 1).min(self.chars.len());
                        Err(self.refused("Unrecognized grouping construct."))
                    }
                }
            }
        }
    }

    /// `(?<name>`, `(?<1>`, and the balancing `(?<name-other>` and
    /// `(?<-other>`, from the name on.
    fn named_group(&mut self, close: char) -> Result<(), Unread> {
        const NAME: &str = "Invalid group name: Group names must begin with a word character.";
        let key = self.group_key()?;
        if key.as_deref() == Some("0") {
            return Err(self.refused("Capture number cannot be zero."));
        }
        let mut other = None;
        if self.take_if('-') {
            let Some(key) = self.group_key()? else {
                return Err(self.refused(NAME));
            };
            if self.group(&key).is_none() {
                return Err(self.undefined(&key));
            }
            other = Some(key);
        }
        if (key.is_none() && other.is_none()) || (self.peek(0).is_some() && self.peek(0) != Some(close)) {
            return Err(self.refused(NAME));
        }
        if !self.take_if(close) {
            return Err(self.refused("Unrecognized grouping construct."));
        }
        if matches!(self.groups, Groups::AsWritten) {
            let (key, other) = (key.as_deref().unwrap_or(""), other.map(|o| format!("-{o}")));
            let _ = write!(self.out, "(?<{key}{}>", other.unwrap_or_default());
            return Ok(());
        }
        if other.is_some() {
            self.unsupported = Some("a balancing group is".into());
        }
        match key {
            Some(key) => {
                self.captures.push(key);
                self.out.push('(');
            }
            None => self.out.push_str("(?:"),
        }
        Ok(())
    }

    /// `(?(`, a condition on a group or on what follows.
    fn conditional(&mut self, start: usize) -> Result<(), Unread> {
        let options = self.options;
        let before = self.pos;
        self.pos += 1;
        let number = self.peek(0).is_some_and(|c| c.is_ascii_digit());
        if let Some(key) = self.group_key()? {
            let closed = self.take_if(')');
            let group = self.group(&key).filter(|_| closed);
            if let Some(engine) = group {
                match engine[..] {
                    [one] => _ = write!(self.out, "(?({one})"),
                    [] => _ = write!(self.out, "(?({key})"),
                    _ => {
                        self.unsupported = Some("a condition on a group that is there twice is".into());
                        self.out.push_str("(?(1)");
                    }
                }
                self.push_open(start, Kind::Conditional, ")", options);
                return Ok(());
            }
            if number {
                return Err(self.refused(if closed {
                    format!("Conditional alternation refers to an undefined group number {key}.")
                } else {
                    format!("Conditional alternation is missing a closing parenthesis after the group number {key}.")
                }));
            }
        }
        self.pos = before;
        if self.peek(1) == Some('?') {
            match (self.peek(2), self.peek(3)) {
                (Some('#'), _) => {
                    return Err(self.refused("Conditional alternation conditions cannot be comments."))
                }
                (Some('\''), _) => {
                    return Err(self
                        .refused("Conditional alternation conditions do not capture and cannot be named."))
                }
                (Some('<'), Some(c)) if !matches!(c, '=' | '!') => {
                    return Err(self
                        .refused("Conditional alternation conditions do not capture and cannot be named."))
                }
                _ => {}
            }
        }
        // The condition closes the second one.
        self.out.push_str("(?(");
        self.push_open(start, Kind::Conditional, ")", options);
        self.condition = true;
        Ok(())
    }

    fn group_close(&mut self) -> Result<Option<Unit>, Unread> {
        let Some(open) = self.open.pop() else {
            return Err(self.refused("Too many )'s."));
        };
        if open.kind == Kind::Conditional && open.branches > 2 {
            return Err(self.refused("Too many | in (?()|)."));
        }
        self.out.push_str(open.close);
        self.options = open.options;
        let wide = std::mem::replace(&mut self.wide, open.wide) && open.kind != Kind::Look;
        Ok((open.kind != Kind::Condition).then_some(Unit {
            start: open.start,
            wide,
        }))
    }

    // -- escapes

    /// What follows a `\`; whether it takes up text.
    fn escape(&mut self) -> Result<bool, Unread> {
        let Some(c) = self.peek(0) else {
            return Err(self.refused("Illegal \\ at end of pattern."));
        };
        match c {
            'b' | 'B' | 'A' | 'G' | 'Z' | 'z' => {
                self.pos += 1;
                let _ = write!(self.out, "\\{c}");
                return Ok(false);
            }
            'w' | 'W' | 'd' | 'D' | 's' | 'S' => {
                self.pos += 1;
                let _ = write!(self.out, "\\{c}");
            }
            'p' | 'P' => {
                self.pos += 1;
                let property = self.property(c == 'P')?;
                self.out.push_str(&property);
            }
            _ => match self.reference()? {
                Some(reference) => self.out.push_str(&reference),
                None => {
                    let c = self.character()?;
                    push_text(&mut self.out, c);
                }
            },
        }
        Ok(true)
    }

    /// `\1`, `\k<name>`, `\k'name'` and the old `\<name>` (from
    /// `ScanBasicBackslash`); `None` for what is a character.
    fn reference(&mut self) -> Result<Option<String>, Unread> {
        const MALFORMED: &str = "Malformed \\k<...> named back reference.";
        let start = self.pos;
        let k = self.take_if('k');
        let close = match self.peek(0) {
            Some('<') if self.peek(1).is_some() => Some('>'),
            Some('\'') if self.peek(1).is_some() => Some('\''),
            _ if k => return Err(self.refused(MALFORMED)),
            _ => None,
        };
        if let Some(close) = close {
            self.pos += 1;
            if let Some(key) = self.group_key()? {
                if self.take_if(close) {
                    if key == "0" {
                        // The whole match, which has not been captured yet.
                        return Ok(Some("(?!)".into()));
                    }
                    let Some(engine) = self.group(&key) else {
                        return Err(self.undefined(&key));
                    };
                    return Ok(Some(refer(&engine, || format!("\\k<{key}>"))));
                }
            }
        } else if self.peek(0).is_some_and(|c| matches!(c, '1'..='9')) {
            let key = self.decimal()?.to_string();
            if let Some(engine) = self.group(&key) {
                return Ok(Some(refer(&engine, || format!("\\{key}"))));
            }
            if key.len() == 1 {
                return Err(self.undefined(&key));
            }
        }
        self.pos = start;
        Ok(None)
    }

    /// `ScanCharEscape`.
    fn character(&mut self) -> Result<char, Unread> {
        let c = self.chars[self.pos];
        self.pos += 1;
        Ok(match c {
            '0'..='7' => {
                self.pos -= 1;
                let mut value = 0;
                for _ in 0..3 {
                    let Some(digit) = self.peek(0).and_then(|c| c.to_digit(8)) else {
                        break;
                    };
                    value = value * 8 + digit;
                    self.pos += 1;
                }
                char::from(value as u8)
            }
            'x' => char::from(self.hex(2)? as u8),
            'u' => {
                let unit = self.hex(4)?;
                let pair = (0xD800..0xDC00).contains(&unit)
                    && self.peek(0) == Some('\\')
                    && self.peek(1) == Some('u');
                if !pair {
                    return Ok(char::from_u32(unit).unwrap_or(HALF));
                }
                let after = self.pos;
                self.pos += 2;
                let low = self.hex(4)?;
                if !(0xDC00..0xE000).contains(&low) {
                    self.pos = after;
                    return Ok(HALF);
                }
                char::from_u32(0x10000 + ((unit - 0xD800) << 10) + (low - 0xDC00)).unwrap_or(HALF)
            }
            'a' => '\u{7}',
            'b' => '\u{8}',
            'e' => '\u{1B}',
            'f' => '\u{C}',
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\u{B}',
            'c' => {
                let Some(c) = self.peek(0) else {
                    return Err(self.refused("Missing control character."));
                };
                self.pos += 1;
                match c.to_ascii_uppercase() {
                    c @ '@'..='_' => char::from(c as u8 - b'@'),
                    _ => return Err(self.refused("Unrecognized control character.")),
                }
            }
            c if is_word(c) => return Err(self.refused(format!("Unrecognized escape sequence \\{c}."))),
            c => c,
        })
    }

    fn hex(&mut self, digits: usize) -> Result<u32, Unread> {
        let mut value = 0;
        for _ in 0..digits {
            let digit = self.peek(0).and_then(|c| c.to_digit(16));
            self.pos += usize::from(self.peek(0).is_some());
            let Some(digit) = digit else {
                return Err(self.refused("Insufficient or invalid hexadecimal digits."));
            };
            value = value * 16 + digit;
        }
        Ok(value)
    }

    /// `\p{Lu}` and `\p{IsCyrillic}`, from the brace on (`ParseProperty`).
    fn property(&mut self, negated: bool) -> Result<String, Unread> {
        if self.pos + 2 >= self.chars.len() {
            return Err(self.refused("Incomplete \\p{X} character escape."));
        }
        let braced = self.take_if('{');
        let start = self.pos;
        while braced && self.peek(0).is_some_and(|c| is_word(c) || c == '-') {
            self.pos += 1;
        }
        let name: String = self.chars[start..self.pos].iter().collect();
        if !braced || !self.take_if('}') {
            return Err(self.refused("Malformed \\p{X} character escape."));
        }
        if CATEGORIES.contains(&name.as_str()) {
            return Ok(format!("\\{}{{{name}}}", if negated { 'P' } else { 'p' }));
        }
        let Some((_, first, last)) = BLOCKS.iter().find(|(block, ..)| *block == name) else {
            return Err(self.refused(format!("Unknown property '{name}'.")));
        };
        let (first, last) = match (char::from_u32(*first), char::from_u32(*last)) {
            (Some(_), Some(_)) => (*first, *last),
            _ => (HALF as u32, HALF as u32),
        };
        let negate = if negated { "^" } else { "" };
        Ok(format!("[{negate}\\x{{{first:X}}}-\\x{{{last:X}}}]"))
    }

    // -- classes

    /// What follows a `[` (`ScanCharClass`), as the engine's class.
    fn class(&mut self) -> Result<String, Unread> {
        let mut class = String::from(if self.take_if('^') { "[^" } else { "[" });
        let mut taken_away = None;
        let mut range_from: Option<char> = None;
        let start = self.pos;
        loop {
            let first = self.pos == start;
            let Some(c) = self.peek(0) else {
                return Err(self.refused("Unterminated [] set."));
            };
            self.pos += 1;
            if c == ']' && !first {
                class.push(']');
                return Ok(match taken_away {
                    Some(inner) => format!("[{class}--{inner}]"),
                    None => class,
                });
            }
            let escaped = c == '\\' && self.peek(0).is_some();
            let c = match self.peek(0) {
                Some(e @ ('w' | 'W' | 'd' | 'D' | 's' | 'S' | 'p' | 'P')) if escaped => {
                    self.pos += 1;
                    if range_from.is_some() {
                        return Err(self.refused(format!("Cannot include class \\{e} in character range.")));
                    }
                    if matches!(e, 'p' | 'P') {
                        class.push_str(&self.property(e == 'P')?);
                    } else {
                        let _ = write!(class, "\\{e}");
                    }
                    continue;
                }
                Some('-') if escaped => {
                    self.pos += 1;
                    class.push_str("\\-");
                    continue;
                }
                _ if escaped => self.character()?,
                _ => c,
            };
            let subtracts = match range_from.take() {
                Some(from) if c == '[' && !escaped => {
                    push_in_class(&mut class, from);
                    true
                }
                Some(from) if from > c => {
                    return Err(self.refused("[x-y] range in reverse order."));
                }
                Some(from) => {
                    push_in_class(&mut class, from);
                    class.push('-');
                    push_in_class(&mut class, c);
                    false
                }
                None if self.peek(0) == Some('-') && self.peek(1).is_some_and(|c| c != ']') => {
                    range_from = Some(c);
                    self.pos += 1;
                    false
                }
                None if c == '-' && !escaped && !first && self.peek(0) == Some('[') => {
                    self.pos += 1;
                    true
                }
                None => {
                    push_in_class(&mut class, c);
                    false
                }
            };
            if subtracts {
                taken_away = Some(self.class()?);
                if self.peek(0).is_some_and(|c| c != ']') {
                    return Err(self.refused("A subtraction must be the last element in a character class."));
                }
            }
        }
    }
}

/// A reference to a group, which can be there more than once: to the last
/// that took part.
fn refer(engine: &[usize], as_written: impl Fn() -> String) -> String {
    match engine {
        [] => as_written(),
        [one] => format!("\\k<{one}>"),
        [before @ .., last] => format!("(?({last})\\k<{last}>|{})", refer(before, as_written)),
    }
}

/// The general categories `\p` takes.
const CATEGORIES: [&str; 37] = [
    "C", "Cc", "Cf", "Cn", "Co", "Cs", "L", "Ll", "Lm", "Lo", "Lt", "Lu", "M", "Mc", "Me", "Mn", "N", "Nd",
    "Nl", "No", "P", "Pc", "Pd", "Pe", "Pf", "Pi", "Po", "Ps", "S", "Sc", "Sk", "Sm", "So", "Z", "Zl", "Zp",
    "Zs",
];

/// The named blocks `\p` takes (`RegexCharClass.s_propTable`).
#[rustfmt::skip]
const BLOCKS: &[(&str, u32, u32)] = &[
    ("IsAlphabeticPresentationForms", 0xFB00, 0xFB4F), ("IsArabic", 0x0600, 0x06FF),
    ("IsArabicPresentationForms-A", 0xFB50, 0xFDFF), ("IsArabicPresentationForms-B", 0xFE70, 0xFEFF),
    ("IsArmenian", 0x0530, 0x058F), ("IsArrows", 0x2190, 0x21FF), ("IsBasicLatin", 0x0000, 0x007F),
    ("IsBengali", 0x0980, 0x09FF), ("IsBlockElements", 0x2580, 0x259F), ("IsBopomofo", 0x3100, 0x312F),
    ("IsBopomofoExtended", 0x31A0, 0x31BF), ("IsBoxDrawing", 0x2500, 0x257F),
    ("IsBraillePatterns", 0x2800, 0x28FF), ("IsBuhid", 0x1740, 0x175F), ("IsCJKCompatibility", 0x3300, 0x33FF),
    ("IsCJKCompatibilityForms", 0xFE30, 0xFE4F), ("IsCJKCompatibilityIdeographs", 0xF900, 0xFAFF),
    ("IsCJKRadicalsSupplement", 0x2E80, 0x2EFF), ("IsCJKSymbolsandPunctuation", 0x3000, 0x303F),
    ("IsCJKUnifiedIdeographs", 0x4E00, 0x9FFF), ("IsCJKUnifiedIdeographsExtensionA", 0x3400, 0x4DBF),
    ("IsCherokee", 0x13A0, 0x13FF), ("IsCombiningDiacriticalMarks", 0x0300, 0x036F),
    ("IsCombiningDiacriticalMarksforSymbols", 0x20D0, 0x20FF), ("IsCombiningHalfMarks", 0xFE20, 0xFE2F),
    ("IsCombiningMarksforSymbols", 0x20D0, 0x20FF), ("IsControlPictures", 0x2400, 0x243F),
    ("IsCurrencySymbols", 0x20A0, 0x20CF), ("IsCyrillic", 0x0400, 0x04FF), ("IsCyrillicSupplement", 0x0500, 0x052F),
    ("IsDevanagari", 0x0900, 0x097F), ("IsDingbats", 0x2700, 0x27BF), ("IsEnclosedAlphanumerics", 0x2460, 0x24FF),
    ("IsEnclosedCJKLettersandMonths", 0x3200, 0x32FF), ("IsEthiopic", 0x1200, 0x137F),
    ("IsGeneralPunctuation", 0x2000, 0x206F), ("IsGeometricShapes", 0x25A0, 0x25FF), ("IsGeorgian", 0x10A0, 0x10FF),
    ("IsGreek", 0x0370, 0x03FF), ("IsGreekExtended", 0x1F00, 0x1FFF), ("IsGreekandCoptic", 0x0370, 0x03FF),
    ("IsGujarati", 0x0A80, 0x0AFF), ("IsGurmukhi", 0x0A00, 0x0A7F), ("IsHalfwidthandFullwidthForms", 0xFF00, 0xFFEF),
    ("IsHangulCompatibilityJamo", 0x3130, 0x318F), ("IsHangulJamo", 0x1100, 0x11FF),
    ("IsHangulSyllables", 0xAC00, 0xD7AF), ("IsHanunoo", 0x1720, 0x173F), ("IsHebrew", 0x0590, 0x05FF),
    ("IsHighPrivateUseSurrogates", 0xDB80, 0xDBFF), ("IsHighSurrogates", 0xD800, 0xDB7F),
    ("IsHiragana", 0x3040, 0x309F), ("IsIPAExtensions", 0x0250, 0x02AF),
    ("IsIdeographicDescriptionCharacters", 0x2FF0, 0x2FFF), ("IsKanbun", 0x3190, 0x319F),
    ("IsKangxiRadicals", 0x2F00, 0x2FDF), ("IsKannada", 0x0C80, 0x0CFF), ("IsKatakana", 0x30A0, 0x30FF),
    ("IsKatakanaPhoneticExtensions", 0x31F0, 0x31FF), ("IsKhmer", 0x1780, 0x17FF), ("IsKhmerSymbols", 0x19E0, 0x19FF),
    ("IsLao", 0x0E80, 0x0EFF), ("IsLatin-1Supplement", 0x0080, 0x00FF), ("IsLatinExtended-A", 0x0100, 0x017F),
    ("IsLatinExtended-B", 0x0180, 0x024F), ("IsLatinExtendedAdditional", 0x1E00, 0x1EFF),
    ("IsLetterlikeSymbols", 0x2100, 0x214F), ("IsLimbu", 0x1900, 0x194F), ("IsLowSurrogates", 0xDC00, 0xDFFF),
    ("IsMalayalam", 0x0D00, 0x0D7F), ("IsMathematicalOperators", 0x2200, 0x22FF),
    ("IsMiscellaneousMathematicalSymbols-A", 0x27C0, 0x27EF), ("IsMiscellaneousMathematicalSymbols-B", 0x2980, 0x29FF),
    ("IsMiscellaneousSymbols", 0x2600, 0x26FF), ("IsMiscellaneousSymbolsandArrows", 0x2B00, 0x2BFF),
    ("IsMiscellaneousTechnical", 0x2300, 0x23FF), ("IsMongolian", 0x1800, 0x18AF), ("IsMyanmar", 0x1000, 0x109F),
    ("IsNumberForms", 0x2150, 0x218F), ("IsOgham", 0x1680, 0x169F), ("IsOpticalCharacterRecognition", 0x2440, 0x245F),
    ("IsOriya", 0x0B00, 0x0B7F), ("IsPhoneticExtensions", 0x1D00, 0x1D7F), ("IsPrivateUse", 0xE000, 0xF8FF),
    ("IsPrivateUseArea", 0xE000, 0xF8FF), ("IsRunic", 0x16A0, 0x16FF), ("IsSinhala", 0x0D80, 0x0DFF),
    ("IsSmallFormVariants", 0xFE50, 0xFE6F), ("IsSpacingModifierLetters", 0x02B0, 0x02FF), ("IsSpecials", 0xFFF0, 0xFFFF),
    ("IsSuperscriptsandSubscripts", 0x2070, 0x209F), ("IsSupplementalArrows-A", 0x27F0, 0x27FF),
    ("IsSupplementalArrows-B", 0x2900, 0x297F), ("IsSupplementalMathematicalOperators", 0x2A00, 0x2AFF),
    ("IsSyriac", 0x0700, 0x074F), ("IsTagalog", 0x1700, 0x171F), ("IsTagbanwa", 0x1760, 0x177F),
    ("IsTaiLe", 0x1950, 0x197F), ("IsTamil", 0x0B80, 0x0BFF), ("IsTelugu", 0x0C00, 0x0C7F), ("IsThaana", 0x0780, 0x07BF),
    ("IsThai", 0x0E00, 0x0E7F), ("IsTibetan", 0x0F00, 0x0FFF), ("IsUnifiedCanadianAboriginalSyllabics", 0x1400, 0x167F),
    ("IsVariationSelectors", 0xFE00, 0xFE0F), ("IsYiRadicals", 0xA490, 0xA4CF), ("IsYiSyllables", 0xA000, 0xA48F),
    ("IsYijingHexagramSymbols", 0x4DC0, 0x4DFF),
];

#[cfg(test)]
mod tests {
    use super::*;

    fn build(pattern: &str) -> Result<fancy_regex::Regex, String> {
        let engine = translate(pattern, Options::IGNORE_CASE).map_err(|e| e.to_string())?;
        fancy_regex::Regex::new(&engine).map_err(|e| format!("{engine}: {e}"))
    }

    /// Each was sent to the pinned Sonarr as a custom format, which answered
    /// with an error 500 (`make compare-unusual-data`).
    #[test]
    fn what_dotnet_refuses_is_refused() {
        for pattern in [
            r"(?P<n>\d)(?P=n)",
            r"(a)\2",
            r"\k<zz>",
            r"(?n)(a)\1",
            "(?z)a",
            "(?U)a+",
            "a++b",
            "a*+b",
            "(?R)",
            "(?|(a)|(b))",
            "(*FAIL)",
            r"\p{Cyrillic}+",
            r"\pL+",
            r"\p{Letter}",
            r"WEB\Kx",
            r"new\Rline",
            r"\h",
            r"\X",
            r"\Qa.b\E",
            r"\N",
            r"[a-\d]",
            "[z-a]",
            "[]",
            "[^]",
            r"under\_score",
            r"\y",
            "\\\u{e9}",
            "x265\\",
            "a{3,2}",
            "*a",
            "a**",
            "a{2}{3}",
            "(a",
            "a)",
            "[a",
            r"\x{78}265",
            r"\u{78}265",
            r"\x7",
        ] {
            assert!(
                matches!(translate(pattern, Options::IGNORE_CASE), Err(Unread::Refused(_))),
                "{pattern}"
            );
        }
        let message = translate("(", Options::default()).unwrap_err().to_string();
        assert_eq!(message, "Invalid pattern '(' at offset 1. Not enough )'s.");
    }

    /// `(pattern, a text it matches, a text it does not)`, as the pinned
    /// Sonarr answered.
    #[test]
    fn what_dotnet_accepts_matches_as_it_does() {
        for (pattern, yes, no) in [
            (r"(?<3>\d)\3\3", "x222x", "x221x"),
            (r"(?<n>a)(a)(b)\2", "aabb", "aaba"),
            (r"\x265|\170265", "x265", "265"),
            (r"\101", "bAb", "b1b"),
            ("(?n)(a)a", "aa", "a"),
            ("(?-i:web)rip", "webRIP", "WEBrip"),
            ("(?ix-ms) web rip # zz", "WebRip", "web rip"),
            ("(?<n>a)?(?(n)b|x265)", "aaab", "Istanbul"),
            ("(?(?=x)x265|WEB)", "web", "264"),
            ("(?=x)*265", "a265", "x264"),
            ("^*x265", "a.x265", "x264"),
            (r"new\cJline", "new\nline", "new.line"),
            (r"\0", "a\0", "a0"),
            (r"\.[a-z-[aeiou]]+\.", ".bcdfg.", ".aeiou."),
            (r"[\w-.]+265", "a-.265", " 265"),
            ("x[a&&b]x", "x&x", "xcx"),
            ("[[:digit:]]+p", "[:d:]p", "1080p"),
            ("[]a]dual", "]dual", "[dual"),
            (r"\p{IsCyrillic}+", "\u{43f}", "p"),
            ("x{,3}", "x{,3}", "xx"),
            (r"\bcaf\b", "caf.", "caf\u{e9}"),
        ] {
            let re = build(pattern).unwrap_or_else(|e| panic!("{pattern}: {e}"));
            assert!(re.is_match(yes).unwrap(), "{pattern} on {yes:?}, as {re}");
            assert!(!re.is_match(no).unwrap(), "{pattern} on {no:?}, as {re}");
        }
    }

    #[test]
    fn what_the_engine_cannot_do_is_not_refused() {
        let balanced = r"\((?>[^()]+|(?<o>\()|(?<-o>\)))*(?(o)(?!))\)";
        assert!(matches!(
            translate(balanced, Options::IGNORE_CASE),
            Err(Unread::Unsupported(_))
        ));
    }
}
