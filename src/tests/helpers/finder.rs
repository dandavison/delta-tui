//! The areas of a frame showing a finder: the preview, then the input row, the separator, and the
//! list.

use super::TestContext;

/// The rows of each of a finder's areas, without the frame's trailing spaces, and what the
/// finder on top of the screen stack held when the frame was drawn, if known.
#[derive(Debug, Clone, PartialEq)]
pub struct FinderFrame {
    pub preview: Vec<String>,
    pub input: String,
    /// The list's rows that show an item.
    pub list: Vec<String>,
    pub state: Option<FinderState>,
}

/// What the finder on top of the screen stack holds, as the screen need not say it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FinderState {
    /// The app's name, or what a chooser asks.
    pub name: String,
    /// The command line.
    pub line: String,
    /// Where the text cursor is in the line, in chars.
    pub position: usize,
    /// The filter's terms, as the line has them.
    pub filter: String,
    /// Whether the line runs again as it is edited, once its command only reads.
    pub live: bool,
    /// Whether the line, as it is, runs again as it is edited: live, and only reading.
    pub runs_live: bool,
    /// Whether the tree is shown.
    pub tree: bool,
    /// How many items match the filter.
    pub matched: usize,
    /// Which of the list's rows shown the cursor is on, as every row has a bar at its left.
    pub cursor_row: Option<usize>,
}

impl FinderState {
    /// What the finder on top of `app`'s screen stack holds, if a finder is there.
    pub fn of(app: &crate::app::App) -> Option<Self> {
        let finder = app.state.screens.last()?.finder.as_deref()?;
        let tree = finder.tree.as_ref();
        Some(Self {
            name: finder.name().to_owned(),
            line: finder.line.text().to_owned(),
            position: finder.line.position(),
            filter: finder.filter().to_owned(),
            live: finder.live,
            runs_live: finder.runs_live,
            tree: tree.is_some(),
            matched: match tree {
                Some(tree) => tree.rows().len(),
                None => finder.list.matched_count(),
            },
            cursor_row: match tree {
                Some(tree) => tree.cursor().checked_sub(tree.shown_from()),
                // Why the line won't run is shown in place of the items.
                None if finder.refusal().is_some() => None,
                None => {
                    let failure = finder.list.failure().map_or(0, |text| text.lines().count());
                    (finder.list.matched_count() > 0)
                        .then(|| finder.list.cursor().checked_sub(finder.list.shown_from()))
                        .flatten()
                        .map(|row| failure + row)
                }
            },
        })
    }
}

impl FinderFrame {
    /// The areas of `frame`, or `None` if it shows no finder: the input row is the row above the
    /// last row drawn all in `─`, or a live line's box's bottom (light or heavy), without the box's sides; the
    /// preview the rows above the line above it, and the list the rows below.
    /// Panels such as the messages are drawn above the input row, so their separators come
    /// first.
    pub fn parse(frame: &str) -> Option<Self> {
        let rows: Vec<&str> = frame
            .lines()
            .take_while(|row| !row.starts_with("styles_hash:"))
            .map(|row| row.strip_suffix('|').unwrap_or(row).trim_end())
            .collect();
        // A live line's box is drawn in heavy lines while its command runs as it is edited, and
        // in light ones while it won't run.
        let is_separator = |row: &&str| {
            let light = row.strip_prefix('╰').and_then(|row| row.strip_suffix('╯'));
            let heavy = row.strip_prefix('┗').and_then(|row| row.strip_suffix('┛'));
            match (light, heavy) {
                (Some(row), _) => !row.is_empty() && row.chars().all(|c| c == '─'),
                (_, Some(row)) => !row.is_empty() && row.chars().all(|c| c == '━'),
                _ => !row.is_empty() && row.chars().all(|c| c == '─'),
            }
        };
        let separator = rows.iter().rposition(is_separator)?;
        let input = separator.checked_sub(1)?;
        // The line above the input row is not the preview's.
        let preview = input.saturating_sub(1);
        Some(Self {
            preview: rows[..preview]
                .iter()
                .map(|row| (*row).to_owned())
                .collect(),
            input: ['│', '┃']
                .into_iter()
                .find_map(|side| {
                    rows[input]
                        .strip_prefix(side)
                        .and_then(|row| row.trim_end().strip_suffix(side))
                })
                .unwrap_or(rows[input])
                .to_owned(),
            list: rows[separator + 1..]
                .iter()
                .filter(|row| !row.trim().is_empty())
                .map(|row| (*row).to_owned())
                .collect(),
            state: None,
        })
    }

    /// What the finder held when this frame was drawn.
    pub fn state(&self) -> &FinderState {
        self.state
            .as_ref()
            .expect("a frame from ctx.finder() or ctx.wait_for_finder()")
    }

    /// The text of the list's row the cursor is on.
    pub fn selected(&self) -> Option<String> {
        let row = self.state().cursor_row?;
        self.list
            .get(row)
            .map(|row| row.trim_start_matches('▌').trim().to_owned())
    }

    /// The text of the list's rows, without the cursor's bar.
    pub fn items(&self) -> Vec<String> {
        self.list
            .iter()
            .map(|row| row.trim_start_matches('▌').trim().to_owned())
            .collect()
    }

    pub fn preview_text(&self) -> String {
        self.preview.join("\n")
    }

    /// How many items match.
    pub fn matched(&self) -> usize {
        self.state().matched
    }

    /// The filter's terms.
    pub fn filter(&self) -> String {
        self.state().filter.clone()
    }
}

impl TestContext {
    /// The finder on screen, with what it held when the screen was last updated.
    pub fn finder(&self) -> FinderFrame {
        let screen = self.redact_buffer();
        let mut frame =
            FinderFrame::parse(&screen).unwrap_or_else(|| panic!("no finder on screen:\n{screen}"));
        frame.state = self.finder_state.clone();
        frame
    }

    /// Whether a finder is on top of the screen stack after the last update.
    pub fn shows_finder(&self) -> bool {
        self.finder_state.is_some()
    }

    /// Update until `done` holds of the finder on screen, and return it.
    pub fn wait_for_finder(
        &mut self,
        app: &mut crate::app::App,
        done: impl Fn(&FinderFrame) -> bool,
    ) -> FinderFrame {
        let state = std::cell::RefCell::new(None);
        let screen = self.wait_for_state(app, |screen, app| {
            *state.borrow_mut() = FinderState::of(app);
            FinderFrame::parse(screen).is_some_and(|mut frame| {
                frame.state = state.borrow().clone();
                frame.state.is_some() && done(&frame)
            })
        });
        let mut frame = FinderFrame::parse(&screen).unwrap();
        frame.state = state.into_inner();
        frame
    }
}

/// Whether `program` is installed. Without it, a test that needs it checks nothing, unless
/// `GITU_REQUIRE_COMMANDS` is set and the program is rg or fd, as in CI.
pub fn has(program: &str) -> bool {
    let found = crate::finder::app::installed(program);
    assert!(
        found
            || std::env::var_os("GITU_REQUIRE_COMMANDS").is_none()
            || !["rg", "fd"].contains(&program),
        "{program} is not installed"
    );
    found
}

/// Whether the files app's default command lists files outside a git repository: on Windows
/// without fd it is `git ls-files`, which lists only in one.
pub fn files_lists_outside_a_repository() -> bool {
    !cfg!(windows) || has("fd")
}
