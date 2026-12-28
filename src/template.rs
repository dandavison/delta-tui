//! Templates the user writes in config: commands, views, and apps' previews and actions,
//! with `{name}` filled in.

/// `template` with each `{name}` in it, a name being letters, digits, `_` and `-`, replaced by
/// `value(name)`, in one pass, so that a value is never itself filled in; or the first name
/// `value` has nothing for. Braces around anything else, such as `{}` or `{ print $1 }`, are left
/// as they are.
pub(crate) fn fill(
    template: &str,
    value: impl Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let mut filled = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let Some(len) = rest[start + 1..].find('}') else {
            break;
        };
        let name = &rest[start + 1..start + 1 + len];
        filled.push_str(&rest[..start]);
        if is_name(name) {
            filled.push_str(&value(name).ok_or_else(|| name.to_owned())?);
            rest = &rest[start + 2 + len..];
        } else {
            // What follows may yet hold a name, as `{ {id}` does.
            filled.push('{');
            rest = &rest[start + 1..];
        }
    }
    filled.push_str(rest);
    Ok(filled)
}

/// `template` with each `{name}` in `values` filled in, and any other braces left as they are:
/// in a shell or git command, `${HOME}`, `@{upstream}` and awk's `{print}` are not placeholders.
pub(crate) fn fill_known(template: &str, values: &[(&str, String)]) -> String {
    fill(template, |name| {
        Some(match values.iter().find(|(known, _)| *known == name) {
            Some((_, value)) => value.clone(),
            None => format!("{{{name}}}"),
        })
    })
    .expect("every name has a value")
}

/// Whether `template` uses the placeholder `name`.
pub(crate) fn uses(template: &str, name: &str) -> bool {
    template.contains(&format!("{{{name}}}"))
}

/// `Ok` if every `{name}` in the shell command `command` that `is_placeholder` says is one is
/// outside quotes, where the value filled in, quoted for the shell, is one word; else the first
/// name that is not. Inside quotes,
/// backticks or `${…}`, or after a `$`, a value could end its quotes and run what follows. A
/// `$(…)` is a command of its own, in quotes or not, as a `(…)` is.
pub(crate) fn placeholders_outside_quotes(
    command: &str,
    is_placeholder: impl Fn(&str) -> bool,
) -> Result<(), String> {
    #[derive(PartialEq)]
    enum In {
        Single,
        Double,
        Backticks,
        /// `${…}`.
        Braces,
        /// `$(…)` or `(…)`.
        Parens,
    }
    let chars: Vec<char> = command.chars().collect();
    // The name of the placeholder at `at`, and where it ends, if there is one.
    let placeholder = |at: usize| {
        let name: String = chars[at + 1..]
            .iter()
            .take_while(|c| c.is_alphanumeric() || **c == '_' || **c == '-')
            .collect();
        let end = at + 1 + name.chars().count();
        (chars[at] == '{'
            && !name.is_empty()
            && chars.get(end) == Some(&'}')
            && is_placeholder(&name))
        .then_some((name, end))
    };
    let mut stack: Vec<In> = vec![];
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        if c == '$'
            && next == Some('{')
            && let Some((name, _)) = placeholder(i + 1)
        {
            return Err(name);
        }
        if let Some((name, end)) = placeholder(i) {
            if !matches!(stack.last(), None | Some(In::Parens)) {
                return Err(name);
            }
            i = end + 1;
            continue;
        }
        match (stack.last(), c) {
            (Some(In::Single), '\'') => {
                stack.pop();
            }
            (Some(In::Single), _) => {}
            (Some(In::Backticks), '`') | (Some(In::Double), '"') | (Some(In::Braces), '}') => {
                stack.pop();
            }
            (_, '\\') => i += 1,
            (_, '$') if next == Some('(') => {
                stack.push(In::Parens);
                i += 1;
            }
            (_, '$') if next == Some('{') => {
                stack.push(In::Braces);
                i += 1;
            }
            (_, '`') => stack.push(In::Backticks),
            (Some(In::Double), _) => {}
            (_, '\'') => stack.push(In::Single),
            (_, '"') => stack.push(In::Double),
            (_, '(') => stack.push(In::Parens),
            (Some(In::Parens), ')') => {
                stack.pop();
            }
            _ => {}
        }
        i += 1;
    }
    Ok(())
}

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_not_itself_filled_in() {
        let values = [("a", "{b}".to_owned()), ("b", "x".to_owned())];
        assert_eq!(fill_known("{a} {b}", &values), "{b} x");
    }

    #[test]
    fn braces_that_are_not_a_known_name_are_left_as_they_are() {
        let values = [("file", "f".to_owned())];
        assert_eq!(
            fill_known("git log @{upstream} -- {file} ${HOME} {} { x } {", &values),
            "git log @{upstream} -- f ${HOME} {} { x } {"
        );
    }

    #[test]
    fn a_name_after_a_brace_that_is_not_one_is_filled_in() {
        let values = [("id", "1".to_owned())];
        assert_eq!(fill_known("{ {id}", &values), "{ 1");
    }
}
