//! A docopt-style usage line, as a command model written as data gives one (its `usage`): the
//! options a program may be given, with the values each takes, and the arguments it takes. It is an allowlist: a command line with an option it doesn't have fails the check.
//!
//! What it reads, as in `jq [-r|--raw-output] [--arg <name> <value>]... [-n <n>] <filter>
//! [<file>]...`:
//! - the program's name, first;
//! - options: `-r`, `--raw`, each optional in `[ ]` and required outside them; synonyms in one
//!   `[ ]`, separated by `|`; an option's values, each a `<name>` after it in its `[ ]`, or one
//!   written `--max=<n>`;
//! - arguments: `<filter>`, required; `[<file>]`, optional; either followed by `...`, given any
//!   number of times (`<file>...` at least once).
//!
//! A command line is read as getopt reads it: options anywhere before `--`, short flags bundled
//! (`-rc`), a short option's value attached (`-n3`) or the next word, a long option's attached
//! after `=` or the next word. An option may be given more than once.

/// An option a usage line has.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Opt {
    /// Its names, as written: `-r`, `--raw-output`.
    names: Vec<String>,
    /// How many values it takes.
    values: usize,
    required: bool,
}

/// An argument a usage line has.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Argument {
    /// As written, with its `<>`.
    name: String,
    optional: bool,
    repeated: bool,
}

/// A usage line, read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Usage {
    pub(crate) program: String,
    options: Vec<Opt>,
    arguments: Vec<Argument>,
}

/// Why a command line doesn't fit a usage line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unfit {
    /// An option it doesn't have, as given.
    Option(String),
    /// An argument more than it takes.
    Argument(String),
    /// An option given without the values it takes.
    NeedsValue(String),
    /// An option that takes no value given one after `=`.
    TakesNoValue(String),
    /// A required option or argument not given, as the usage line writes it.
    Missing(String),
}

/// A part of a usage line.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Open,
    Close,
    Bar,
    Repeat,
    Word(String),
}

fn tokens(text: &str) -> Result<Vec<Token>, String> {
    let mut tokens = vec![];
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            c if c.is_whitespace() => i += 1,
            '[' => {
                tokens.push(Token::Open);
                i += 1;
            }
            ']' => {
                tokens.push(Token::Close);
                i += 1;
            }
            '|' => {
                tokens.push(Token::Bar);
                i += 1;
            }
            '.' if chars[i..].starts_with(&['.', '.', '.']) => {
                tokens.push(Token::Repeat);
                i += 3;
            }
            '(' | ')' => return Err(format!("{} isn't supported in a usage line", chars[i])),
            _ => {
                let start = i;
                let mut in_name = false;
                while i < chars.len() {
                    let c = chars[i];
                    if c == '<' {
                        in_name = true;
                    } else if c == '>' {
                        in_name = false;
                    } else if !in_name
                        && (c.is_whitespace()
                            || "[]|".contains(c)
                            || chars[i..].starts_with(&['.', '.', '.']))
                    {
                        break;
                    } else if in_name && c.is_whitespace() {
                        return Err("a <name> has a space in it".to_owned());
                    }
                    i += 1;
                }
                if in_name {
                    return Err("a < isn't closed by a >".to_owned());
                }
                tokens.push(Token::Word(chars[start..i].iter().collect()));
            }
        }
    }
    Ok(tokens)
}

/// Whether `word` is an argument's or a value's `<name>`.
fn is_name(word: &str) -> bool {
    word.len() > 2 && word.starts_with('<') && word.ends_with('>') && !word[1..].contains('<')
}

/// The option `word` is, and the values written in it (`--max=<n>` has one), or what is wrong.
fn option(word: &str) -> Result<(String, usize), String> {
    if let Some(long) = word.strip_prefix("--") {
        let (name, value) = match long.split_once('=') {
            Some((name, value)) if is_name(value) => (name, 1),
            Some(_) => return Err(format!("{word} must be written --name=<value>")),
            None => (long, 0),
        };
        if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(format!("{word} is not an option"));
        }
        return Ok((format!("--{name}"), value));
    }
    let mut chars = word.chars();
    match (chars.next(), chars.next(), chars.next()) {
        (Some('-'), Some(c), None) if c != '-' => Ok((word.to_owned(), 0)),
        _ => Err(format!(
            "{word} is not an option, an <argument>, or one of [ ] | ..."
        )),
    }
}

/// One option, with its values, or one argument, read from `tokens` at `i`.
enum Element {
    Opt(Opt),
    Argument(Argument),
}

fn element(tokens: &[Token], i: &mut usize, required: bool) -> Result<Element, String> {
    let Some(Token::Word(word)) = tokens.get(*i) else {
        return Err("a [ ] or | has nothing in it".to_owned());
    };
    *i += 1;
    if is_name(word) {
        let repeated = matches!(tokens.get(*i), Some(Token::Repeat));
        *i += usize::from(repeated);
        return Ok(Element::Argument(Argument {
            name: word.clone(),
            optional: !required,
            repeated,
        }));
    }
    let (name, mut values) = option(word)?;
    // Its values: the names after it, within its [ ].
    while let Some(Token::Word(value)) = tokens.get(*i)
        && is_name(value)
    {
        values += 1;
        *i += 1;
    }
    if matches!(tokens.get(*i), Some(Token::Repeat)) {
        *i += 1;
    }
    Ok(Element::Opt(Opt {
        names: vec![name],
        values,
        required,
    }))
}

impl Usage {
    /// The usage line `text`, or what is wrong with it.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let tokens = tokens(text)?;
        let Some(Token::Word(program)) = tokens.first() else {
            return Err("it must start with the program's name".to_owned());
        };
        let mut usage = Usage {
            program: program.clone(),
            options: vec![],
            arguments: vec![],
        };
        let mut i = 1;
        while i < tokens.len() {
            match &tokens[i] {
                Token::Open => {
                    i += 1;
                    let arguments_before = usage.arguments.len();
                    loop {
                        match tokens.get(i) {
                            None => return Err("a [ isn't closed".to_owned()),
                            Some(Token::Close) => break,
                            Some(Token::Open) => {
                                return Err("a [ inside [ ] isn't supported".to_owned());
                            }
                            Some(Token::Bar) => {
                                return Err("a | must be between two options".to_owned());
                            }
                            Some(Token::Repeat) => {
                                return Err("... must follow what it repeats".to_owned());
                            }
                            Some(Token::Word(_)) => {}
                        }
                        let first = element(&tokens, &mut i, false)?;
                        let mut first = match first {
                            Element::Argument(argument) => {
                                usage.arguments.push(argument);
                                continue;
                            }
                            Element::Opt(opt) => opt,
                        };
                        // Synonyms.
                        while matches!(tokens.get(i), Some(Token::Bar)) {
                            i += 1;
                            match element(&tokens, &mut i, false)? {
                                Element::Opt(synonym) if synonym.values == first.values => {
                                    first.names.extend(synonym.names);
                                }
                                Element::Opt(synonym) => {
                                    return Err(format!(
                                        "{} and {} are synonyms, so must take as many values",
                                        first.names[0], synonym.names[0]
                                    ));
                                }
                                Element::Argument(argument) => {
                                    return Err(format!(
                                        "{} can't be a synonym: only options can",
                                        argument.name
                                    ));
                                }
                            }
                        }
                        usage.options.push(first);
                    }
                    i += 1;
                    if matches!(tokens.get(i), Some(Token::Repeat)) {
                        i += 1;
                        for argument in &mut usage.arguments[arguments_before..] {
                            argument.repeated = true;
                        }
                    }
                }
                Token::Close => return Err("a ] has no [ before it".to_owned()),
                Token::Bar => return Err("a | must be between two options in [ ]".to_owned()),
                Token::Repeat => return Err("... must follow what it repeats".to_owned()),
                Token::Word(_) => match element(&tokens, &mut i, true)? {
                    Element::Opt(opt) => usage.options.push(opt),
                    Element::Argument(argument) => usage.arguments.push(argument),
                },
            }
        }
        let mut names: Vec<&str> = usage
            .options
            .iter()
            .flat_map(|opt| opt.names.iter().map(String::as_str))
            .collect();
        names.sort_unstable();
        if let Some(twice) = names.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(format!("{} is in it twice", twice[0]));
        }
        Ok(usage)
    }

    /// Whether it has the option `name`.
    pub(crate) fn has(&self, name: &str) -> bool {
        self.options
            .iter()
            .any(|opt| opt.names.iter().any(|n| n == name))
    }

    /// The names of the option `name` is one of, if it has it.
    pub(crate) fn synonyms(&self, name: &str) -> Option<&[String]> {
        self.options
            .iter()
            .find(|opt| opt.names.iter().any(|n| n == name))
            .map(|opt| &opt.names[..])
    }

    fn short(&self, c: char) -> Option<&Opt> {
        let name = format!("-{c}");
        self.options.iter().find(|opt| opt.names.contains(&name))
    }

    fn long(&self, name: &str) -> Option<&Opt> {
        self.options
            .iter()
            .find(|opt| opt.names.iter().any(|n| n == name))
    }

    /// The options `argv` gives, each as given (`-o`, `--output`), if it fits the usage line;
    /// else why not. `argv[0]` is the program.
    pub(crate) fn fit(&self, argv: &[String]) -> Result<Vec<String>, Unfit> {
        let mut given: Vec<(String, &Opt)> = vec![];
        let mut arguments = vec![];
        let mut options_end = false;
        let mut i = 1;
        // The next `n` words, as an option's values.
        let take = |i: &mut usize, n: usize, option: &str| -> Result<(), Unfit> {
            if *i + n > argv.len() {
                return Err(Unfit::NeedsValue(option.to_owned()));
            }
            *i += n;
            Ok(())
        };
        while i < argv.len() {
            let word = &argv[i];
            i += 1;
            if options_end || word == "-" || !word.starts_with('-') {
                arguments.push(word.clone());
                continue;
            }
            if word == "--" {
                options_end = true;
                continue;
            }
            if word.starts_with("--") {
                let (name, attached) = match word.split_once('=') {
                    Some((name, _)) => (name, true),
                    None => (word.as_str(), false),
                };
                let opt = self
                    .long(name)
                    .ok_or_else(|| Unfit::Option(name.to_owned()))?;
                match (opt.values, attached) {
                    (0, true) => return Err(Unfit::TakesNoValue(name.to_owned())),
                    (n, true) => take(&mut i, n - 1, name)?,
                    (n, false) => take(&mut i, n, name)?,
                }
                given.push((name.to_owned(), opt));
                continue;
            }
            let cluster: Vec<char> = word[1..].chars().collect();
            for (at, &c) in cluster.iter().enumerate() {
                let name = format!("-{c}");
                let opt = self.short(c).ok_or_else(|| Unfit::Option(name.clone()))?;
                given.push((name.clone(), opt));
                if opt.values > 0 {
                    let attached = at + 1 < cluster.len();
                    take(&mut i, opt.values - usize::from(attached), &name)?;
                    break;
                }
            }
        }
        if let Some(missing) = self
            .options
            .iter()
            .find(|opt| opt.required && !given.iter().any(|(_, g)| std::ptr::eq(*g, *opt)))
        {
            return Err(Unfit::Missing(missing.names[0].clone()));
        }
        let required = self
            .arguments
            .iter()
            .filter(|argument| !argument.optional)
            .count();
        if arguments.len() < required {
            let missing = self
                .arguments
                .iter()
                .filter(|argument| !argument.optional)
                .nth(arguments.len())
                .expect("fewer given than required");
            return Err(Unfit::Missing(missing.name.clone()));
        }
        let repeated = self.arguments.iter().any(|argument| argument.repeated);
        if !repeated && arguments.len() > self.arguments.len() {
            return Err(Unfit::Argument(arguments[self.arguments.len()].clone()));
        }
        Ok(given.into_iter().map(|(name, _)| name).collect())
    }

    /// Every option's names.
    #[cfg(test)]
    pub(crate) fn options(&self) -> impl Iterator<Item = &str> {
        self.options
            .iter()
            .flat_map(|opt| opt.names.iter().map(String::as_str))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(command: &str) -> Vec<String> {
        shell_words::split(command).unwrap()
    }

    fn fit(usage: &str, command: &str) -> Result<Vec<String>, Unfit> {
        Usage::parse(usage).unwrap().fit(&argv(command))
    }

    const JQ: &str = "jq [-r|--raw-output] [-c] [--arg <name> <value>]... [--indent=<n>] [-n <n>] <filter> [<file>]...";

    #[test]
    fn a_command_line_with_only_the_options_and_arguments_of_its_usage_fits() {
        for command in [
            "jq .",
            "jq -r .",
            "jq --raw-output . a.json b.json",
            "jq -rc .",
            "jq --arg x 1 --arg y 2 .",
            "jq --indent=2 .",
            "jq --indent 2 .",
            "jq -n 3 .",
            "jq -n3 .",
            "jq -rn3 .",
            "jq . -r",
            "jq -- -r",
            "jq - ",
        ] {
            assert!(
                fit(JQ, command).is_ok(),
                "{command}: {:?}",
                fit(JQ, command)
            );
        }
        assert_eq!(fit(JQ, "jq -rc --arg a b ."), Ok(argv("-r -c --arg")));
    }

    #[test]
    fn a_command_line_that_doesnt_fit_says_why() {
        for (command, why) in [
            ("jq -o x .", Unfit::Option("-o".to_owned())),
            ("jq -rx .", Unfit::Option("-x".to_owned())),
            ("jq --raw .", Unfit::Option("--raw".to_owned())),
            ("jq --arg x", Unfit::NeedsValue("--arg".to_owned())),
            ("jq . -n", Unfit::NeedsValue("-n".to_owned())),
            ("jq -r=x .", Unfit::Option("-=".to_owned())),
            (
                "jq --raw-output=x .",
                Unfit::TakesNoValue("--raw-output".to_owned()),
            ),
            ("jq", Unfit::Missing("<filter>".to_owned())),
        ] {
            assert_eq!(fit(JQ, command), Err(why), "{command}");
        }
        assert_eq!(
            fit("uniq [-c]", "uniq a b"),
            Err(Unfit::Argument("a".to_owned()))
        );
        assert_eq!(
            fit("tr <string1> [<string2>]", "tr a b c"),
            Err(Unfit::Argument("c".to_owned()))
        );
        assert_eq!(fit("x -k <key>", "x"), Err(Unfit::Missing("-k".to_owned())));
    }

    #[test]
    fn options_in_brackets_have_their_values_and_synonyms() {
        let usage =
            Usage::parse("sort [-k <key>|--key=<key>]... [-r|--reverse] [<file>]...").unwrap();
        assert_eq!(usage.program, "sort");
        assert_eq!(
            usage.synonyms("--key"),
            Some(&["-k".to_owned(), "--key".to_owned()][..])
        );
        assert!(usage.has("-r") && usage.has("--reverse") && !usage.has("-o"));
        assert!(usage.fit(&argv("sort -k1 --key=2 --key 3 a b")).is_ok());
    }

    #[test]
    fn a_usage_line_that_cant_be_read_says_why() {
        for (usage, why) in [
            ("", "it must start with the program's name"),
            ("[-r]", "it must start with the program's name"),
            ("sort [-r", "a [ isn't closed"),
            ("sort -r]", "a ] has no [ before it"),
            ("sort [[-r]]", "a [ inside [ ] isn't supported"),
            (
                "sort [-r|<file>]",
                "<file> can't be a synonym: only options can",
            ),
            (
                "sort [-k <key>|--key]",
                "-k and --key are synonyms, so must take as many values",
            ),
            ("sort [-r] [-r]", "-r is in it twice"),
            (
                "sort [file]",
                "file is not an option, an <argument>, or one of [ ] | ...",
            ),
            (
                "sort [-rn]",
                "-rn is not an option, an <argument>, or one of [ ] | ...",
            ),
            ("sort [<a file>]", "a <name> has a space in it"),
            ("sort [<file]", "a < isn't closed by a >"),
            ("sort (-r)", "( isn't supported in a usage line"),
            ("sort ... [-r]", "... must follow what it repeats"),
            ("sort [--max=n]", "--max=n must be written --name=<value>"),
        ] {
            assert_eq!(Usage::parse(usage), Err(why.to_owned()), "{usage}");
        }
    }
}
