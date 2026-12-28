//! A finder's command line, as the shell would read it: a command, then the filter,
//! `| delta filter <terms>`.

use std::ops::Range;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::run::Refusal;

use crate::text_input::TextInput;

/// What the line shows in place of a command for rows piped to delta tui.
pub(crate) const STDIN: &str = "<stdin>";

/// The line as it is edited, with readline's keys, as every text input in delta tui is.
#[derive(Clone, Debug, Default)]
pub(crate) struct Line {
    pub(crate) input: TextInput,
    /// The chars selected: the first key that edits replaces them, or deletes them if it
    /// deletes, and any other key unselects them.
    pub(crate) selected: Option<Range<usize>>,
}

impl Line {
    /// `text`, the text cursor at `cursor`, with `selected` selected.
    pub(crate) fn new(text: String, cursor: usize, selected: Option<Range<usize>>) -> Self {
        let mut input = TextInput::default();
        input.value = text;
        input.move_to(cursor);
        Self { input, selected }
    }

    pub(crate) fn text(&self) -> &str {
        &self.input.value
    }

    pub(crate) fn position(&self) -> usize {
        self.input.position()
    }

    /// Put the text cursor at `position`, unselecting what is selected.
    pub(crate) fn move_to(&mut self, position: usize) {
        self.selected = None;
        self.input.move_to(position);
    }

    /// Edit the line as `key` says; whether its text changed.
    pub(crate) fn key(&mut self, key: KeyEvent) -> bool {
        let inserts = matches!(
            (key.code, key.modifiers),
            (KeyCode::Char(_), KeyModifiers::NONE | KeyModifiers::SHIFT)
        );
        self.edit(|input| input.handle_key_event(key), inserts)
    }

    /// Insert `text` at the text cursor, in place of what is selected; whether the text changed.
    pub(crate) fn paste(&mut self, text: &str) -> bool {
        self.edit(|input| input.insert_str(text), true)
    }

    /// Edit the line as `apply` edits a text input, which `inserts` text or not: an edit takes
    /// what is selected away first, and does no more unless it inserts.
    fn edit(&mut self, apply: impl Fn(&mut TextInput), inserts: bool) -> bool {
        let before = self.input.value.clone();
        if let Some(selected) = self.selected.take() {
            let mut edited = self.input.clone();
            apply(&mut edited);
            if edited.value != before {
                let chars: Vec<char> = before.chars().collect();
                self.input.value = chars[..selected.start]
                    .iter()
                    .chain(&chars[selected.end..])
                    .collect();
                self.input.move_to(selected.start);
                if inserts {
                    apply(&mut self.input);
                }
                return true;
            }
        }
        apply(&mut self.input);
        self.input.value != before
    }
}

/// A word of a command line, as the shell reads it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Word {
    /// The word with its quotes and escapes taken away: the argument a program is given.
    pub(crate) value: String,
    /// The chars of the line it is.
    pub(crate) span: Range<usize>,
    /// Where typing at the end of its text goes: before its closing quote, if it ends with one.
    pub(crate) text_end: usize,
    /// Where the shell would make it something else, the first char that makes it so: a `$`
    /// before a name, `{` or `(`, a backtick, or outside quotes a glob's char or a leading `~`.
    pub(crate) expands: Option<char>,
}

/// A part of a command line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Token {
    Word(Word),
    /// `|`, at these chars.
    Pipe(Range<usize>),
    /// Any other of the shell's operators, such as `;`, `&&`, `>` or `(`, or a comment.
    Operator {
        text: String,
        span: Range<usize>,
    },
}

impl Token {
    fn start(&self) -> usize {
        match self {
            Token::Word(word) => word.span.start,
            Token::Pipe(span) | Token::Operator { span, .. } => span.start,
        }
    }

    /// Whether the shell reads `self` as it reads `other`: the same word, or the same operator.
    pub(crate) fn same_as(&self, other: &Token) -> bool {
        match (self, other) {
            (Token::Word(a), Token::Word(b)) => {
                a.value == b.value && a.expands.is_some() == b.expands.is_some()
            }
            (Token::Pipe(_), Token::Pipe(_)) => true,
            (Token::Operator { text: a, .. }, Token::Operator { text: b, .. }) => a == b,
            _ => false,
        }
    }
}

/// The shell's operators, longest first.
const OPERATORS: [&str; 19] = [
    "||", "|&", "&&", ";;", ">>", ">&", ">|", "<<", "<&", "<>", "&>", "|", "&", ";", "<", ">", "(",
    ")", "\n",
];

/// What is wrong with a line in which `c`, closing a quote or substitution, is missing.
fn unclosed(c: char) -> String {
    match c {
        '`' => "a backtick isn't closed",
        '}' => "a ${ isn't closed",
        ')' => "a $( isn't closed",
        _ => "a quote isn't closed",
    }
    .to_owned()
}

/// The parts of `line`, or what is wrong with it: a quote or substitution not closed. A `#`
/// starting a word starts a comment, which is taken as an operator to the end of the line.
pub(crate) fn lex(line: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = line.chars().collect();
    let mut tokens = vec![];
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == ' ' || chars[i] == '\t' {
            i += 1;
        } else if let Some(len) = operator_at(&chars[i..]) {
            let span = i..i + len;
            tokens.push(match chars[i] == '|' && len == 1 {
                true => Token::Pipe(span),
                false => Token::Operator {
                    text: chars[span.clone()].iter().collect(),
                    span,
                },
            });
            i += len;
        } else if chars[i] == '#' {
            tokens.push(Token::Operator {
                text: chars[i..].iter().collect(),
                span: i..chars.len(),
            });
            break;
        } else {
            let word = word_at(&chars, i)?;
            i = word.span.end;
            tokens.push(Token::Word(word));
        }
    }
    Ok(tokens)
}

/// The length of the operator `chars` start with, if they start with one.
fn operator_at(chars: &[char]) -> Option<usize> {
    OPERATORS
        .iter()
        .map(|operator| operator.chars().collect::<Vec<char>>())
        .find(|operator| chars.starts_with(operator))
        .map(|operator| operator.len())
}

/// The word starting at `start`, which is not a space or an operator.
fn word_at(chars: &[char], start: usize) -> Result<Word, String> {
    let mut value = String::new();
    let mut expands = None;
    let mut closed_by_quote = false;
    let mut i = start;
    while i < chars.len()
        && chars[i] != ' '
        && chars[i] != '\t'
        && operator_at(&chars[i..]).is_none()
    {
        let c = chars[i];
        closed_by_quote = false;
        match c {
            '\'' => {
                let end = find(chars, i + 1, '\'')?;
                value.extend(&chars[i + 1..end]);
                i = end + 1;
                closed_by_quote = true;
            }
            '"' => {
                i += 1;
                loop {
                    match chars.get(i) {
                        None => return Err(unclosed('"')),
                        Some('"') => break,
                        Some('\\') if chars.get(i + 1).is_some_and(|c| "$`\"\\\n".contains(*c)) => {
                            value.push(chars[i + 1]);
                            i += 2;
                        }
                        Some('$' | '`') => {
                            let end = expansion_end(chars, i)?;
                            if end > i + 1 {
                                expands = expands.or(Some(chars[i]));
                            }
                            value.extend(&chars[i..end]);
                            i = end;
                        }
                        Some(&c) => {
                            value.push(c);
                            i += 1;
                        }
                    }
                }
                i += 1;
                closed_by_quote = true;
            }
            '\\' => {
                if let Some(&next) = chars.get(i + 1) {
                    value.push(next);
                }
                i += 2;
            }
            '$' | '`' => {
                let end = expansion_end(chars, i)?;
                if end > i + 1 {
                    expands = expands.or(Some(c));
                }
                value.extend(&chars[i..end]);
                i = end;
            }
            '*' | '?' | '[' | '{' => {
                expands = expands.or(Some(c));
                value.push(c);
                i += 1;
            }
            '~' if i == start => {
                expands = Some(c);
                value.push(c);
                i += 1;
            }
            c => {
                value.push(c);
                i += 1;
            }
        }
    }
    let end = i.min(chars.len());
    Ok(Word {
        value,
        span: start..end,
        text_end: if closed_by_quote { end - 1 } else { end },
        expands,
    })
}

/// The index of the first `c` from `from`, or that the quote or substitution it closes isn't
/// closed.
fn find(chars: &[char], from: usize, c: char) -> Result<usize, String> {
    chars[from.min(chars.len())..]
        .iter()
        .position(|&other| other == c)
        .map(|at| from + at)
        .ok_or_else(|| unclosed(c))
}

/// Where the expansion at `at`, a `$` or a backtick, ends: after a substitution, a `${…}`, or
/// the `$` itself if what follows it is not expanded, as at the end of a word. A `$` before a
/// name or a special parameter ends there too, the name read on as the word's chars.
fn expansion_end(chars: &[char], at: usize) -> Result<usize, String> {
    if chars[at] == '`' {
        return Ok(find(chars, at + 1, '`')? + 1);
    }
    match chars.get(at + 1) {
        Some('(') => substitution_end(chars, at + 1),
        Some('{') => Ok(find(chars, at + 2, '}')? + 1),
        // `$` and a name or a special parameter: the shell expands it, so it is one char wider
        // than a `$` alone, which is how the caller tells.
        Some(c) if c.is_alphanumeric() || "_?#@*!$-".contains(*c) => Ok(at + 2),
        _ => Ok(at + 1),
    }
}

/// Where the parenthesised substitution whose `(` is at `open` ends, after its `)`: parentheses
/// in it nest, and those in quotes do not count.
fn substitution_end(chars: &[char], open: usize) -> Result<usize, String> {
    let mut depth = 0;
    let mut i = open;
    while let Some(&c) = chars.get(i) {
        match c {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Ok(i + 1);
                }
            }
            '\'' => i = find(chars, i + 1, '\'')?,
            '"' => i = find(chars, i + 1, '"')?,
            '`' => i = find(chars, i + 1, '`')?,
            '\\' => i += 1,
            _ => {}
        }
        i += 1;
    }
    Err(unclosed(')'))
}

/// What a line runs, and how it filters what is listed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Parsed {
    /// What comes before the filter, trimmed: empty if nothing does.
    pub(crate) command: String,
    /// The command's parts.
    pub(crate) tokens: Vec<Token>,
    /// The command's words, if it is only words that the shell gives as they are: a program and
    /// its arguments, run without a shell.
    pub(crate) words: Option<Vec<Word>>,
    /// The filter, if the line ends with one.
    pub(crate) filter: Option<Filter>,
    /// Where the command ends, as a tab stop: before the space before the filter's `|`, or the
    /// end of a line with no filter; none if the line is the filter alone.
    pub(crate) command_stop: Option<usize>,
    /// Why the command is unfinished, if a shell would ask for more of it: it ends with a `|` or
    /// a `\`. A finder takes it as still being typed.
    pub(crate) unfinished: Option<String>,
}

impl Parsed {
    /// Where tab stops the text cursor: at the end of the command and of the filter's terms.
    pub(crate) fn stops(&self) -> Vec<usize> {
        let mut stops: Vec<usize> = self
            .command_stop
            .into_iter()
            .chain(self.filter.as_ref().map(|filter| filter.stop))
            .collect();
        stops.sort_unstable();
        stops.dedup();
        stops
    }
}

/// The filter that ends a line: `delta filter [-e|--exact] <terms>`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Filter {
    /// The terms, joined by spaces.
    pub(crate) terms: String,
    pub(crate) exact: bool,
    /// Where typing adds to the terms: the end of the last term's text, or the end of the line.
    pub(crate) stop: usize,
}

const FILTER_LAST: &str = "delta filter must come last";

/// What `line` runs and filters with, or what is wrong with it: [`Refusal::Unfinished`] for a
/// quote or substitution not closed, which a shell would ask for more of, else [`Refusal::Line`].
pub(crate) fn parse(line: &str) -> Result<Parsed, Refusal> {
    let tokens = lex(line).map_err(Refusal::Unfinished)?;
    let stages: Vec<&[Token]> = tokens
        .split(|token| matches!(token, Token::Pipe(_)))
        .collect();
    let (last, before) = stages.split_last().expect("split gives a stage");
    if before.iter().any(|stage| is_filter(stage)) {
        return Err(Refusal::Line(FILTER_LAST.to_owned()));
    }
    let chars: Vec<char> = line.chars().collect();
    let (command_end, command_stop, filter) = match is_filter(last) {
        true => {
            // The pipe the filter follows, if anything comes before it.
            let pipe = tokens.iter().rev().find_map(|token| match token {
                Token::Pipe(span) => Some(span.start),
                _ => None,
            });
            let stop = pipe.map(|at| match at.checked_sub(1) {
                Some(before) if chars[before].is_whitespace() => before,
                _ => at,
            });
            (
                pipe.unwrap_or(0),
                stop,
                Some(filter(&last[2..], chars.len()).map_err(Refusal::Line)?),
            )
        }
        false => (chars.len(), Some(chars.len()), None),
    };
    let command: String = chars[..command_end]
        .iter()
        .collect::<String>()
        .trim()
        .to_owned();
    let command_tokens = &tokens[..tokens
        .iter()
        .position(|token| token.start() >= command_end)
        .unwrap_or(tokens.len())];
    let words = command_tokens
        .iter()
        .map(|token| match token {
            Token::Word(word) if word.expands.is_none() => Some(word.clone()),
            _ => None,
        })
        .collect::<Option<Vec<Word>>>()
        .filter(|words| !words.is_empty());
    let typed = &chars[..command_stop.unwrap_or(0)];
    Ok(Parsed {
        command,
        unfinished: unfinished(command_tokens, typed),
        tokens: command_tokens.to_vec(),
        words,
        filter,
        command_stop,
    })
}

/// Why a command of `tokens`, typed as `typed`, is unfinished, if a shell would ask for more of
/// it: it ends with a `|` that has a command before it, or with a `\` escaping what comes next.
fn unfinished(tokens: &[Token], typed: &[char]) -> Option<String> {
    if let Some((Token::Pipe(_), before)) = tokens.split_last()
        && before
            .split(|token| matches!(token, Token::Pipe(_)))
            .all(|stage| !stage.is_empty())
    {
        return Some(PIPE_BETWEEN.to_owned());
    }
    let backslashes = typed.iter().rev().take_while(|&&c| c == '\\').count();
    (backslashes % 2 == 1).then(|| "it ends with a \\".to_owned())
}

/// What is wrong with a line in which a `|` has nothing on one side.
pub(crate) const PIPE_BETWEEN: &str = "a | must have a command on each side";

/// The parsed line of a finder whose line is only its filter, as a chooser's is: `line`'s terms,
/// matched exactly if `exact`.
pub(crate) fn filter_alone(line: &str, exact: bool) -> Parsed {
    Parsed {
        command: String::new(),
        tokens: vec![],
        words: None,
        filter: Some(Filter {
            terms: line.to_owned(),
            exact,
            stop: line.chars().count(),
        }),
        command_stop: None,
        unfinished: None,
    }
}

/// Whether `stage` starts with `delta filter`.
fn is_filter(stage: &[Token]) -> bool {
    let values: Vec<&str> = stage
        .iter()
        .take(2)
        .map_while(|token| match token {
            Token::Word(word) => Some(word.value.as_str()),
            _ => None,
        })
        .collect();
    values == ["delta", "filter"]
}

/// The filter whose arguments are `arguments`, in a line `len` chars long.
fn filter(arguments: &[Token], len: usize) -> Result<Filter, String> {
    let mut words = vec![];
    for token in arguments {
        match token {
            Token::Word(Word {
                expands: Some(c), ..
            }) => {
                return Err(format!("delta filter's terms can't use the shell's {c}"));
            }
            Token::Word(word) => words.push(word),
            _ => return Err(FILTER_LAST.to_owned()),
        }
    }
    let mut exact = false;
    let mut terms: Vec<&Word> = vec![];
    // Options come before the terms, and `--` ends them.
    let mut options = true;
    for word in words {
        match word.value.as_str() {
            "-e" | "--exact" if options => exact = true,
            "--" if options => options = false,
            option if options && option.starts_with('-') && option.len() > 1 => {
                return Err(format!(
                    "delta filter has no option {option}. Put -- before a term starting with -"
                ));
            }
            _ => {
                options = false;
                terms.push(word);
            }
        }
    }
    Ok(Filter {
        terms: terms
            .iter()
            .map(|word| word.value.as_str())
            .collect::<Vec<_>>()
            .join(" "),
        exact,
        stop: terms.last().map_or(len, |word| word.text_end),
    })
}

/// `words` as a command line that [`lex`] and the shell read as these words, none expanding.
pub(crate) fn join<S: AsRef<str>>(words: impl IntoIterator<Item = S>) -> String {
    words
        .into_iter()
        .map(|word| quote(word.as_ref()).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `word`, in single quotes unless every char of it is one the shell reads as itself.
pub(crate) fn quote(word: &str) -> std::borrow::Cow<'_, str> {
    let plain = |c: char| c.is_alphanumeric() || "-_./=:,+@%^".contains(c);
    if !word.is_empty() && word.chars().all(plain) {
        return word.into();
    }
    format!("'{}'", word.replace('\'', r"'\''")).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        lex(line)
            .unwrap()
            .into_iter()
            .map(|token| match token {
                Token::Word(word) => word.value,
                Token::Pipe(_) => "|".to_owned(),
                Token::Operator { text, .. } => text,
            })
            .collect()
    }

    fn word(line: &str, n: usize) -> Word {
        match lex(line).unwrap().swap_remove(n) {
            Token::Word(word) => word,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn joined_words_are_read_as_those_words() {
        let given = [
            "rg", "a{2}", "*.rs", "~x", "#x", "a b", "it's", "$HOME", "`x`", "", "a|b", "\\", "é",
        ];
        let line = join(given);
        let read: Vec<Word> = lex(&line)
            .unwrap()
            .into_iter()
            .map(|token| match token {
                Token::Word(word) => word,
                other => panic!("{other:?}"),
            })
            .collect();
        assert!(read.iter().all(|word| word.expands.is_none()), "{line}");
        assert_eq!(
            read.iter().map(|word| &word.value).collect::<Vec<_>>(),
            given
        );
        assert_eq!(join(["rg", "-e", "a.b"]), "rg -e a.b");
    }

    #[test]
    fn a_line_is_read_as_the_shell_reads_words_and_operators() {
        assert_eq!(
            words("rg -e 'a b' \"c d\" e\\ f"),
            ["rg", "-e", "a b", "c d", "e f"]
        );
        assert_eq!(words("rg 'a|b' | wc"), ["rg", "a|b", "|", "wc"]);
        assert_eq!(words("a||b"), ["a", "||", "b"]);
        assert_eq!(words("make 2>&1; ls"), ["make", "2", ">&", "1", ";", "ls"]);
        assert_eq!(words("a && b > c"), ["a", "&&", "b", ">", "c"]);
        assert_eq!(words("echo 'it''s'"), ["echo", "its"]);
        assert_eq!(words(""), Vec::<String>::new());
    }

    #[test]
    fn a_substitution_is_part_of_its_word_whatever_is_in_it() {
        assert_eq!(
            words("echo $(ls | wc -l) x"),
            ["echo", "$(ls | wc -l)", "x"]
        );
        assert_eq!(words("echo `ls | wc` x"), ["echo", "`ls | wc`", "x"]);
        assert_eq!(
            words("echo $(echo $(a) ')') x"),
            ["echo", "$(echo $(a) ')')", "x"]
        );
        assert_eq!(word("echo $(ls)", 1).expands, Some('$'));
    }

    #[test]
    fn a_word_expands_if_the_shell_would_change_it() {
        for (line, at) in [
            ("$HOME", '$'),
            ("${x}", '$'),
            ("$1", '$'),
            ("a*", '*'),
            ("?", '?'),
            ("[ab]", '['),
            ("~/x", '~'),
            ("{a,b}", '{'),
            ("\"$x\"", '$'),
            ("`x`", '`'),
            ("'a'*$x", '*'),
        ] {
            assert_eq!(word(line, 0).expands, Some(at), "{line}");
        }
        for line in ["'$HOME'", "'a*'", "foo$", "a~", "\\*", "'{a,b}'", "^ab"] {
            assert_eq!(word(line, 0).expands, None, "{line}");
        }
    }

    #[test]
    fn a_word_says_where_it_is_and_where_its_text_ends() {
        let quoted = word("rg -e 'foo'", 2);
        assert_eq!((quoted.span, quoted.text_end), (6..11, 10));
        let plain = word("rg foo", 1);
        assert_eq!((plain.span, plain.text_end), (3..6, 6));
        let empty = word("x ''", 1);
        assert_eq!((empty.value.as_str(), empty.text_end), ("", 3));
    }

    #[test]
    fn a_quote_that_is_not_closed_is_an_error() {
        for (line, said) in [
            ("rg 'foo", "a quote isn't closed"),
            ("rg \"foo", "a quote isn't closed"),
            ("echo $(ls", "a $( isn't closed"),
            ("echo $(ls ')", "a quote isn't closed"),
            ("echo ${x", "a ${ isn't closed"),
            ("echo `ls", "a backtick isn't closed"),
        ] {
            assert_eq!(lex(line), Err(said.to_owned()), "{line}");
        }
    }

    #[test]
    fn a_line_is_a_command_and_the_filter_that_ends_it() {
        let parsed = parse("rg -e foo | delta filter 'ab'").unwrap();
        assert_eq!(parsed.command, "rg -e foo");
        let values: Vec<&str> = parsed
            .words
            .as_ref()
            .unwrap()
            .iter()
            .map(|w| w.value.as_str())
            .collect();
        assert_eq!(values, ["rg", "-e", "foo"]);
        assert_eq!(
            parsed.filter,
            Some(Filter {
                terms: "ab".to_owned(),
                exact: false,
                stop: 28
            })
        );
    }

    #[test]
    fn the_filter_is_delta_filter() {
        for line in [
            "fd | delta filter --exact a b",
            "fd | delta filter --exact 'a b'",
            "fd | delta filter -e a 'b'",
        ] {
            let filter = parse(line).unwrap().filter.unwrap();
            assert_eq!(
                (filter.terms.as_str(), filter.exact),
                ("a b", true),
                "{line}"
            );
        }
        let filter = parse("fd | delta filter").unwrap().filter.unwrap();
        assert_eq!((filter.terms.as_str(), filter.stop), ("", 17));
        let filter = parse("fd | delta filter ").unwrap().filter.unwrap();
        assert_eq!((filter.terms.as_str(), filter.stop), ("", 18));
        assert_eq!(parse("fd | delta tui filter x").unwrap().filter, None);
        assert_eq!(
            parse("fd | delta filter -- -x")
                .unwrap()
                .filter
                .unwrap()
                .terms,
            "-x"
        );
    }

    #[test]
    fn tab_stops_at_the_end_of_the_command_and_of_the_filter() {
        assert_eq!(
            parse("rg foo src | delta filter ab").unwrap().stops(),
            [10, 28]
        );
        assert_eq!(parse("ls x|delta filter").unwrap().stops(), [4, 17]);
        assert_eq!(parse("rg foo src").unwrap().stops(), [10]);
        assert_eq!(parse("delta filter ab").unwrap().stops(), [15]);
        assert_eq!(filter_alone("ab", false).stops(), [2]);
    }

    #[test]
    fn a_line_without_a_filter_is_all_command() {
        let parsed = parse("ls -l").unwrap();
        assert_eq!((parsed.command.as_str(), parsed.filter), ("ls -l", None));
        assert_eq!(parse("delta filter ab").unwrap().command, "");
        assert_eq!(parse("").unwrap().command, "");
    }

    #[test]
    fn a_command_using_the_shells_syntax_has_no_words_to_run_without_a_shell() {
        for line in [
            "find . | head | delta filter x",
            "cargo test 2>&1 | delta filter x",
            "ls $HOME | delta filter x",
            "ls *.rs | delta filter x",
            "<stdin> | delta filter x",
        ] {
            assert_eq!(parse(line).unwrap().words, None, "{line}");
        }
        assert_eq!(
            parse("find . | head | delta filter x").unwrap().command,
            "find . | head"
        );
        assert_eq!(parse("<stdin> | delta filter x").unwrap().command, STDIN);
    }

    #[test]
    fn delta_filters_only_as_the_last_command_and_with_terms_as_written() {
        for (line, said) in [
            ("delta filter x | rg foo", "delta filter must come last"),
            (
                "rg foo | delta filter x | head",
                "delta filter must come last",
            ),
            (
                "rg foo | delta filter x > out",
                "delta filter must come last",
            ),
            (
                "rg foo | delta filter $x",
                "delta filter's terms can't use the shell's $",
            ),
            (
                "rg foo | delta filter 'a' b*",
                "delta filter's terms can't use the shell's *",
            ),
        ] {
            assert_eq!(parse(line), Err(Refusal::Line(said.to_owned())), "{line}");
        }
    }
}
