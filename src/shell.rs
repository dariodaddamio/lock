//! The shell commands the hook refuses before they run: an agent asking `lock approve`
//! to approve its own change, or `lock uninstall` to take the hooks out. The command has
//! to start `lock` with that word, so a search or a commit message that only mentions
//! them runs. Every other command runs too, and `watch` checks what it changed afterwards,
//! also when this reading of the shell syntax misses something.

const DEPTH: usize = 8;

const KEYWORDS: [&str; 13] = [
    "if", "then", "elif", "else", "while", "until", "do", "!", "{", "}", "time", "coproc", "&",
];

const SHELLS: [&str; 9] = [
    "sh", "bash", "zsh", "dash", "ksh", "fish", "ash", "script", "su",
];

const STARTERS: [&str; 26] = [
    "sudo",
    "doas",
    "env",
    "command",
    "exec",
    "builtin",
    "nohup",
    "timeout",
    "nice",
    "ionice",
    "setsid",
    "stdbuf",
    "xargs",
    "parallel",
    "find",
    "eval",
    "watch",
    "cmd",
    "powershell",
    "pwsh",
    "ssh",
    "start",
    "winpty",
    "unbuffer",
    "npx",
    "script",
];

struct Word {
    text: String,
    raw: String,
}

impl Word {
    fn new(text: &str) -> Word {
        Word {
            text: text.to_string(),
            raw: text.to_string(),
        }
    }

    fn is_program(&self, wanted: &str) -> bool {
        [&self.text, &self.raw].into_iter().any(|word| {
            let name = word.rsplit(['/', '\\']).next().unwrap_or(word);
            let name = name.to_ascii_lowercase();
            name.strip_suffix(".exe").unwrap_or(&name) == wanted
        })
    }

    fn is_one_of(&self, programs: &[&str]) -> bool {
        programs.iter().any(|program| self.is_program(program))
    }

    fn is_assignment(&self) -> bool {
        self.text.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty()
                && !name.starts_with(|c: char| c.is_ascii_digit())
                && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    }
}

#[derive(Default)]
struct Reading {
    calls: Vec<Vec<Word>>,
    substitutions: Vec<String>,
    bodies: Vec<String>,
}

struct Reader<'a> {
    rest: std::iter::Peekable<std::str::Chars<'a>>,
    word: Option<Word>,
    words: Vec<Word>,
    is_target: bool,
    found: Reading,
}

impl Reader<'_> {
    fn push(&mut self, text: &str, raw: &str) {
        let word = self.word.get_or_insert_with(|| Word::new(""));
        word.text.push_str(text);
        word.raw.push_str(raw);
    }

    fn push_char(&mut self, c: char) {
        self.push(c.encode_utf8(&mut [0; 4]), c.encode_utf8(&mut [0; 4]));
    }

    fn end_word(&mut self) {
        if let Some(word) = self.word.take() {
            if !self.is_target {
                self.words.push(word);
            }
            self.is_target = false;
        }
    }

    fn end_call(&mut self) {
        self.end_word();
        self.is_target = false;
        if !self.words.is_empty() {
            self.found.calls.push(std::mem::take(&mut self.words));
        }
    }

    fn escaped(&mut self) {
        match self.rest.next() {
            Some('\n') | None => {}
            Some(c) => self.push(&c.to_string(), &format!("\\{c}")),
        }
    }

    fn backticks(&mut self) {
        let mut inner = String::new();
        while let Some(c) = self.rest.next() {
            match c {
                '`' => break,
                '\\' => inner.extend(self.rest.next()),
                _ => inner.push(c),
            }
        }
        self.push_char('`');
        self.found.substitutions.push(inner);
    }

    fn substitution(&mut self) {
        let (mut inner, mut depth, mut quote) = (String::new(), 1, None);
        while let Some(c) = self.rest.next() {
            match (c, quote) {
                ('\\', None | Some('"')) => {
                    inner.push(c);
                    inner.extend(self.rest.next());
                    continue;
                }
                ('\'' | '"', None) => quote = Some(c),
                (_, Some(open)) if c == open => quote = None,
                ('(', None) => depth += 1,
                (')', None) => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            inner.push(c);
        }
        self.push_char('$');
        self.found.substitutions.push(inner);
    }

    fn double_quoted(&mut self, end: Option<char>) {
        self.push("", "");
        while let Some(c) = self.rest.next() {
            match c {
                _ if Some(c) == end => return,
                '`' => self.backticks(),
                '$' if self.rest.peek() == Some(&'(') => {
                    self.rest.next();
                    self.substitution();
                }
                '\\' => match self.rest.peek() {
                    Some('"' | '\\' | '$' | '`' | '\n') => self.escaped(),
                    _ => self.push_char('\\'),
                },
                _ => self.push_char(c),
            }
        }
    }

    fn redirect(&mut self, open: char) -> Option<(String, bool, bool)> {
        if self
            .word
            .as_ref()
            .is_some_and(|word| word.text.chars().all(|c| c.is_ascii_digit()))
        {
            self.word = None;
        }
        self.end_word();
        if self.rest.peek() == Some(&'(') {
            return None;
        }
        self.is_target = true;
        if open == '>' {
            while matches!(self.rest.peek(), Some('>' | '|' | '&')) {
                self.rest.next();
            }
            return None;
        }
        if self.rest.peek() != Some(&'<') {
            while matches!(self.rest.peek(), Some('>' | '&')) {
                self.rest.next();
            }
            return None;
        }
        self.rest.next();
        self.is_target = false;
        if self.rest.peek() == Some(&'<') {
            self.rest.next();
            return None;
        }
        let tabs = self.rest.peek() == Some(&'-');
        if tabs {
            self.rest.next();
        }
        while matches!(self.rest.peek(), Some(' ' | '\t')) {
            self.rest.next();
        }
        let (mut name, mut literal) = (String::new(), false);
        while let Some(c) = self.rest.peek().copied() {
            if c.is_whitespace() || ";&|()<>".contains(c) {
                break;
            }
            self.rest.next();
            match c {
                '\'' | '"' | '\\' => literal = true,
                _ => name.push(c),
            }
        }
        Some((name, tabs, literal))
    }

    fn body(&mut self, (name, tabs, literal): (String, bool, bool)) {
        let mut body = String::new();
        loop {
            let mut line = String::new();
            let mut ended = true;
            for c in self.rest.by_ref() {
                if c == '\n' {
                    ended = false;
                    break;
                }
                line.push(c);
            }
            let shown = if tabs {
                line.trim_start_matches('\t')
            } else {
                &line
            };
            if shown == name || (ended && line.is_empty()) {
                break;
            }
            body.push_str(shown);
            body.push('\n');
            if ended {
                break;
            }
        }
        if !literal {
            let mut inner = reader(&body);
            inner.double_quoted(None);
            self.found.substitutions.extend(inner.found.substitutions);
        }
        self.found.bodies.push(body);
    }
}

fn reader(command: &str) -> Reader<'_> {
    Reader {
        rest: command.chars().peekable(),
        word: None,
        words: Vec::new(),
        is_target: false,
        found: Reading::default(),
    }
}

fn read(command: &str) -> Reading {
    let mut reader = reader(command);
    let mut waiting = Vec::new();
    while let Some(c) = reader.rest.next() {
        match c {
            '\\' => reader.escaped(),
            '\'' => {
                reader.push("", "");
                while let Some(c) = reader.rest.next().filter(|c| *c != '\'') {
                    reader.push_char(c);
                }
            }
            '"' => reader.double_quoted(Some('"')),
            '`' => reader.backticks(),
            '$' if reader.rest.peek() == Some(&'(') => {
                reader.rest.next();
                reader.substitution();
            }
            '#' if reader.word.is_none() => {
                while reader.rest.peek().is_some_and(|c| *c != '\n') {
                    reader.rest.next();
                }
            }
            '\n' => {
                reader.end_call();
                for document in waiting.drain(..) {
                    reader.body(document);
                }
            }
            '<' | '>' => waiting.extend(reader.redirect(c)),
            '&' if reader.rest.peek() == Some(&'>') => reader.end_word(),
            ';' | '&' | '|' | '(' | ')' => reader.end_call(),
            _ if c.is_whitespace() => reader.end_word(),
            _ => reader.push_char(c),
        }
    }
    reader.end_call();
    reader.found
}

fn is_option_with_script(word: &Word) -> bool {
    word.text == "--command"
        || word.text.starts_with('-') && !word.text.starts_with("--") && word.text.contains('c')
}

fn refused_program(words: &[Word], depth: usize) -> Option<&'static str> {
    let (program, rest) = words.split_first()?;
    if program.is_program("lock") {
        return ["approve", "uninstall"]
            .into_iter()
            .find(|name| rest.first().is_some_and(|word| word.text == *name));
    }
    if !program.is_one_of(&SHELLS) {
        return None;
    }
    let option = rest.iter().position(is_option_with_script)?;
    refused(&rest.get(option + 1)?.text, depth)
}

fn refused_call(words: &[Word], depth: usize) -> Option<&'static str> {
    let start = words
        .iter()
        .position(|word| !word.is_assignment() && !KEYWORDS.contains(&word.text.as_str()))?;
    let words = &words[start..];
    if let Some(found) = refused_program(words, depth) {
        return Some(found);
    }
    if !words[0].is_one_of(&STARTERS) {
        return None;
    }
    (1..words.len()).find_map(|at| {
        let word = &words[at];
        if word.text.contains(char::is_whitespace) {
            refused(&word.text, depth)
        } else {
            refused_program(&words[at..], depth)
        }
    })
}

fn reads_commands(words: &[Word]) -> bool {
    words
        .iter()
        .position(|word| word.is_one_of(&SHELLS[..7]))
        .is_some_and(|at| {
            (at == 0 || words[0].is_one_of(&STARTERS))
                && words[at + 1..]
                    .iter()
                    .all(|word| word.text.starts_with('-'))
        })
}

fn refused(command: &str, depth: usize) -> Option<&'static str> {
    let depth = depth.checked_sub(1)?;
    let found = read(command);
    let mut inner: Vec<String> = found.substitutions;
    if found.calls.iter().any(|call| reads_commands(call)) {
        inner.extend(found.bodies);
        let written = found.calls.iter().filter_map(|call| call.get(1..));
        inner.extend(written.map(|words| {
            let words: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
            words.join(" ")
        }));
    }
    found
        .calls
        .iter()
        .find_map(|call| refused_call(call, depth))
        .or_else(|| inner.iter().find_map(|command| refused(command, depth)))
}

fn message(name: &str) -> String {
    match name {
        "approve" => "lock: only a person approves a locked change, by running `lock approve` in their own terminal. Ask the user to run it.".into(),
        _ => "lock: only a person removes the lock hooks. Ask the user to run `lock uninstall` in their own terminal.".into(),
    }
}

/// Why a shell command is refused before it runs, if it is.
pub fn denial(command: &str) -> Option<String> {
    refused(command, DEPTH).map(message)
}

/// The same for a command that comes as a list of arguments.
pub fn denial_of_list(arguments: &[&str]) -> Option<String> {
    if let [command] = arguments {
        return denial(command);
    }
    let words: Vec<Word> = arguments.iter().map(|word| Word::new(word)).collect();
    refused_call(&words, DEPTH).map(message)
}

/// The same for a script in another language, given by its texts. One of them can be a
/// command, and two that follow each other can be the start of a list of arguments.
pub fn denial_of_texts(texts: &[&str]) -> Option<String> {
    texts
        .iter()
        .find_map(|text| denial(text))
        .or_else(|| texts.windows(2).find_map(denial_of_list))
}
