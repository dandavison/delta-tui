//! What is typed in an agent's input box and not sent, read off its screen: agents don't say.

/// What is typed and not sent in the session whose `screen` this is, with its escape sequences, or
/// `None` if no input box is found on it.
///
/// The input is between the last two rules, after a prompt. A hint shown there while nothing is
/// typed is dim or gray, which nothing typed is.
pub(super) fn draft(screen: &str) -> Option<String> {
    let lines = styled(screen);
    let is_rule = |line: &Vec<(char, bool)>| {
        let text: String = line.iter().map(|(c, _)| c).collect();
        let text = text.trim();
        text.chars().count() >= 10 && text.chars().all(|c| c == '─')
    };
    let rules: Vec<usize> = (0..lines.len()).filter(|&i| is_rule(&lines[i])).collect();
    let [.., top, bottom] = rules[..] else {
        return None;
    };
    let mut typed = String::new();
    for (i, line) in lines[top + 1..bottom].iter().enumerate() {
        let mut line = &line[..];
        if i == 0 {
            let start = line.iter().position(|(c, _)| !c.is_whitespace())?;
            if !matches!(line[start].0, '❯' | '>') {
                return None;
            }
            line = &line[start + 1..];
        } else {
            typed.push('\n');
        }
        typed.extend(line.iter().filter(|(_, muted)| !muted).map(|(c, _)| c));
    }
    (bottom > top + 1).then(|| typed.replace('\u{a0}', " ").trim().to_owned())
}

/// Each line's characters, and whether each is drawn dim or gray.
fn styled(screen: &str) -> Vec<Vec<(char, bool)>> {
    let mut lines = vec![vec![]];
    let (mut dim, mut gray) = (false, false);
    let mut chars = screen.chars().peekable();
    while let Some(c) = chars.next() {
        let line = lines.last_mut().expect("there is a line");
        match c {
            '\n' => lines.push(vec![]),
            '\r' => {}
            '\x1b' if chars.peek() == Some(&'[') => {
                chars.next();
                let mut params = String::new();
                let end = loop {
                    match chars.next() {
                        Some(c) if ('\x40'..='\x7e').contains(&c) => break c,
                        Some(c) => params.push(c),
                        None => return lines,
                    }
                };
                match end {
                    'm' => (dim, gray) = style(&params, dim, gray),
                    'C' => {
                        let columns = params.parse().unwrap_or(1);
                        line.extend(std::iter::repeat_n((' ', false), columns));
                    }
                    _ => {}
                }
            }
            // Text for the terminal, such as a link, up to a bell or `ESC \`.
            '\x1b' if chars.peek() == Some(&']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || c == '\x1b' && chars.next_if_eq(&'\\').is_some() {
                        break;
                    }
                }
            }
            '\x1b' => {}
            c => line.push((c, dim || gray)),
        }
    }
    lines
}

/// Whether text is dim, and gray, after the style sequence `params`.
fn style(params: &str, mut dim: bool, mut gray: bool) -> (bool, bool) {
    let mut values = params
        .split([';', ':'])
        .map(|value| value.parse::<u8>().unwrap_or(0));
    while let Some(value) = values.next() {
        match value {
            0 => (dim, gray) = (false, false),
            2 => dim = true,
            22 => dim = false,
            38 | 48 => {
                let is_gray = match values.next() {
                    Some(2) => {
                        let color = [(); 3].map(|()| values.next().unwrap_or(0));
                        let (max, min) = (color.iter().max(), color.iter().min());
                        max.zip(min).is_some_and(|(max, min)| max - min <= 16)
                    }
                    Some(5) => matches!(values.next(), Some(8 | 232..)),
                    _ => false,
                };
                if value == 38 {
                    gray = is_gray;
                }
            }
            90 => gray = true,
            30..=37 | 39 | 91..=97 => gray = false,
            _ => {}
        }
    }
    (dim, gray)
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULE: &str = "────────────────────";

    fn typed(input: &str) -> Option<String> {
        draft(&format!(
            "⏺ Done.\n{RULE}\n{input}\n{RULE}\n  ⏵⏵ auto mode on"
        ))
    }

    #[test]
    fn what_is_typed_and_not_sent_is_read_off_the_screen() {
        for (input, draft) in [
            ("❯\u{a0}", ""),
            ("❯\u{a0}\x1b[2mTry \"fix lint errors\"\x1b[22m", ""),
            (
                "\x1b[38;2;66;133;244m>\x1b[0m \x1b[38;2;95;99;104mAuto mode\x1b[0m",
                "",
            ),
            ("❯\u{a0}\x1b[90mpress up\x1b[39m", ""),
            ("❯\u{a0}half\x1b[1Ca\x1b[1Cthought", "half a thought"),
            ("❯\u{a0}\n  second line", "second line"),
            ("❯\u{a0}\x1b[38;2;177;185;249m/compact\x1b[39m", "/compact"),
            ("❯ \x1b]8;;http://x\x1b\\link\x1b]8;;\x07", "link"),
        ] {
            assert_eq!(typed(input).as_deref(), Some(draft), "{input:?}");
        }
    }

    /// A question the agent asks takes the place of the input box.
    #[test]
    fn a_screen_with_no_input_box_has_no_draft() {
        assert_eq!(typed(" 1. Yes"), None);
        for screen in [
            "",
            "text",
            &format!("{RULE}\n❯ no end"),
            &format!("{RULE}\n{RULE}"),
        ] {
            assert_eq!(draft(screen), None, "{screen}");
        }
    }
}
