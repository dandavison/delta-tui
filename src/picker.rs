use fuzzy_matcher::FuzzyMatcher;
use fuzzy_matcher::skim::SkimMatcherV2;
use std::borrow::Cow;

use crate::ops::Op;
use crate::text_input::TextInput;

/// What a picker whose items can be given keys ended with.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Picked {
    Item(String),
    /// The item was given this key, rather than picked.
    KeySet(char, String),
}

/// An item in the picker list
#[derive(Debug, Clone, PartialEq)]
pub struct PickerItem {
    /// The text to display and match against
    pub display: Cow<'static, str>,
    /// What picking the item gives.
    pub value: String,
    /// Whether moving through a picker shown as one row stops here. The list
    /// always does.
    pub in_one_row: bool,
}

impl PickerItem {
    pub fn new(display: impl Into<Cow<'static, str>>, value: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            value: value.into(),
            in_one_row: true,
        }
    }

    /// An item that moving through a picker shown as one row passes over.
    pub(crate) fn only_in_list(mut self) -> Self {
        self.in_one_row = false;
        self
    }
}

/// Result of a fuzzy match with score
#[derive(Debug, Clone)]
struct MatchResult {
    index: usize,
    score: i64,
}

/// Picker status
#[derive(Debug, Clone, PartialEq)]
pub enum PickerStatus {
    /// Picker is active
    Active,
    /// User selected an item
    Done,
    /// User cancelled
    Cancelled,
    /// User gave the selected item this key
    KeySet(char),
    /// User pressed the key of the op that switches away from the picker (see
    /// [`PickerState::switched_by`]).
    Switched,
}

/// State of the picker component
pub struct PickerState {
    /// All available items
    items: Vec<PickerItem>,
    /// Filtered and sorted indices based on current pattern
    filtered_indices: Vec<usize>,
    /// Current cursor position in filtered results
    cursor: usize,
    /// Current input pattern
    pub(crate) input_state: TextInput,
    /// Fuzzy matcher
    matcher: SkimMatcherV2,
    /// Prompt text to display
    pub prompt_text: Cow<'static, str>,
    /// Current status
    status: PickerStatus,
    /// Whether a letter gives the selected item a key, rather than filtering.
    assigns_keys: bool,
    /// For a picker that can be shown as one row, whether it is: the selected
    /// item alone, with letters not typed. `None` for a picker that is always a
    /// list.
    one_row: Option<bool>,
    /// For a picker shown in columns, the columns.
    grid: Option<Grid>,
    /// The op whose top-level keys close the picker where nothing is typed, as
    /// `picker.quit` does: the op that opened it.
    closed_by: Option<Op>,
    /// The op whose top-level keys end the picker as [`PickerStatus::Switched`], where text is
    /// typed: the op that opened it, for a picker that has another way of asking.
    switched_by: Option<Op>,
}

/// A picker's items laid out in columns side by side, each under a heading.
pub(crate) struct Grid {
    pub(crate) headings: Vec<&'static str>,
    /// The column of each item, by its index among the items.
    columns: Vec<usize>,
}

impl Grid {
    pub(crate) fn column_of(&self, item_i: usize) -> usize {
        self.columns[item_i]
    }
}

impl PickerState {
    /// Create a new picker with items
    pub fn new(prompt: impl Into<Cow<'static, str>>, items: Vec<PickerItem>) -> Self {
        let mut state = Self {
            items: items.clone(),
            filtered_indices: Vec::new(),
            cursor: 0,
            input_state: TextInput::default(),
            matcher: SkimMatcherV2::default(),
            prompt_text: prompt.into(),
            status: PickerStatus::Active,
            assigns_keys: false,
            one_row: None,
            grid: None,
            closed_by: None,
            switched_by: None,
        };
        state.update_filter();
        state
    }

    /// Make a letter give the selected item a key, rather than filter: the list
    /// is moved through, not searched.
    pub(crate) fn assigning_keys(mut self) -> Self {
        self.assigns_keys = true;
        self
    }

    /// Show the picker as one row, the selected item alone, until it is
    /// switched to a list by [`Self::toggle_one_row`].
    pub(crate) fn one_row(mut self) -> Self {
        self.one_row = Some(true);
        self
    }

    /// Close the picker, where nothing is typed, with the top-level keys of
    /// `op`, the op that opened it.
    pub(crate) fn closed_by(mut self, op: Op) -> Self {
        self.closed_by = Some(op);
        self
    }

    pub(crate) fn closing_op(&self) -> Option<&Op> {
        self.closed_by.as_ref()
    }

    /// End the picker as [`PickerStatus::Switched`] with the top-level keys of `op`, the op that
    /// opened it, rather than type them.
    pub(crate) fn switched_by(mut self, op: Op) -> Self {
        self.switched_by = Some(op);
        self
    }

    pub(crate) fn switching_op(&self) -> Option<&Op> {
        self.switched_by.as_ref()
    }

    /// Show the items in columns side by side, each under its heading in
    /// `headings`: the column of each item is its entry in `columns`. Up and
    /// down then move within a column, and left and right between columns.
    pub(crate) fn in_columns(mut self, headings: Vec<&'static str>, columns: Vec<usize>) -> Self {
        self.grid = Some(Grid { headings, columns });
        self
    }

    pub(crate) fn grid(&self) -> Option<&Grid> {
        self.grid.as_ref()
    }

    /// The positions in the filtered list of the items in column `column`.
    pub(crate) fn column_positions(&self, column: usize) -> Vec<usize> {
        let Some(grid) = &self.grid else {
            return vec![];
        };
        (0..self.filtered_indices.len())
            .filter(|&position| grid.column_of(self.filtered_indices[position]) == column)
            .collect()
    }

    /// The column of the selected item, in a grid.
    pub(crate) fn cursor_column(&self) -> Option<usize> {
        let grid = self.grid.as_ref()?;
        let item_i = *self.filtered_indices.get(self.cursor)?;
        Some(grid.column_of(item_i))
    }

    /// In a grid, move to the column `step` columns along that has items, to
    /// the row the cursor is on, or the last row of a shorter column. Past the
    /// first or last such column, the cursor stays where it is.
    pub(crate) fn move_column(&mut self, step: isize) {
        let (Some(grid), Some(column)) = (&self.grid, self.cursor_column()) else {
            return;
        };
        let row = self
            .column_positions(column)
            .iter()
            .position(|&position| position == self.cursor)
            .unwrap_or(0);
        let mut target = column;
        loop {
            let Some(next) = target
                .checked_add_signed(step)
                .filter(|&next| next < grid.headings.len())
            else {
                return;
            };
            target = next;
            let positions = self.column_positions(target);
            if let Some(&position) = positions.get(row).or(positions.last()) {
                self.cursor = position;
                return;
            }
        }
    }

    pub(crate) fn is_one_row(&self) -> bool {
        self.one_row == Some(true)
    }

    /// Switch a picker made with [`Self::one_row`] between one row and a list.
    /// The search typed in the list stays, so one row moves through what it
    /// matched.
    pub(crate) fn toggle_one_row(&mut self) {
        if let Some(one_row) = &mut self.one_row {
            *one_row = !*one_row;
        }
    }

    pub(crate) fn with_cursor(mut self, cursor: usize) -> Self {
        if cursor < self.filtered_indices.len() {
            self.cursor = cursor;
        }
        self
    }

    pub(crate) fn assigns_keys(&self) -> bool {
        self.assigns_keys
    }

    pub(crate) fn set_key(&mut self, key: char) {
        self.status = PickerStatus::KeySet(key);
    }

    /// Get current input pattern
    pub fn pattern(&self) -> &str {
        &self.input_state.value
    }

    /// Update the filter based on current input pattern
    pub fn update_filter(&mut self) {
        let pattern = self.pattern().to_string();

        if pattern.is_empty() {
            // Show all items when no pattern
            self.filtered_indices = (0..self.items.len()).collect();
        } else {
            // Fuzzy match and sort by score
            let mut matches: Vec<MatchResult> = self
                .items
                .iter()
                .enumerate()
                .filter_map(|(i, item)| {
                    self.score(&item.display, &pattern)
                        .map(|score| MatchResult { index: i, score })
                })
                .collect();

            // Sort by score (higher is better)
            matches.sort_by_key(|b| std::cmp::Reverse(b.score));

            self.filtered_indices = matches.into_iter().map(|m| m.index).collect();
        }

        // Reset cursor if out of bounds
        if self.cursor >= self.filtered_indices.len() {
            self.cursor = 0;
        }
    }

    /// Get the currently selected item, if any
    pub fn selected(&self) -> Option<&PickerItem> {
        self.filtered_indices
            .get(self.cursor)
            .and_then(|&i| self.items.get(i))
    }

    /// Get all filtered items with their original indices
    pub fn filtered_items(&self) -> impl Iterator<Item = (usize, &PickerItem)> {
        self.filtered_indices
            .iter()
            .filter_map(|&i| self.items.get(i).map(|item| (i, item)))
    }

    /// Move cursor to next item, in a grid the next in its column.
    pub fn next(&mut self) {
        if !self.step_in_column(1) {
            self.step(|cursor, total| (cursor + 1) % total);
        }
    }

    /// Move cursor to previous item, in a grid the previous in its column.
    pub fn previous(&mut self) {
        if !self.step_in_column(-1) {
            self.step(|cursor, total| (cursor + total - 1) % total);
        }
    }

    /// In a grid, move `step` items along the cursor's column, wrapping round
    /// its ends, and say so; otherwise do nothing.
    fn step_in_column(&mut self, step: isize) -> bool {
        let Some(column) = self.cursor_column() else {
            return false;
        };
        let positions = self.column_positions(column);
        let row = positions
            .iter()
            .position(|&position| position == self.cursor)
            .unwrap_or(0);
        let len = positions.len() as isize;
        self.cursor = positions[(row as isize + step).rem_euclid(len) as usize];
        true
    }

    /// Move the cursor by `step` until it is on an item it stops on: any item in
    /// the list, and in one row only those [`PickerItem::in_one_row`]. If there
    /// is none, it stays where it is.
    fn step(&mut self, step: impl Fn(usize, usize) -> usize) {
        let total = self.filtered_indices.len();
        let mut cursor = self.cursor;
        for _ in 0..total {
            cursor = step(cursor, total);
            let stops = !self.is_one_row() || self.items[self.filtered_indices[cursor]].in_one_row;
            if stops {
                self.cursor = cursor;
                return;
            }
        }
    }

    /// In one row, the items it stops on, numbered from 0, as (number, position
    /// in the filtered list).
    fn one_row_stops(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        self.filtered_indices
            .iter()
            .enumerate()
            .filter(|(_, i)| self.items[**i].in_one_row)
            .map(|(position, _)| position)
            .enumerate()
    }

    /// The number of the selected item among those one row stops on, and the
    /// highest number: what a digit selects. `None` for an item it passes over.
    pub(crate) fn one_row_number(&self) -> (Option<usize>, usize) {
        let mut number = None;
        let mut last = 0;
        for (n, position) in self.one_row_stops() {
            if position == self.cursor {
                number = Some(n);
            }
            last = n;
        }
        (number, last)
    }

    /// Move the cursor to the item one row numbers `number`, if there is one.
    pub(crate) fn select_number(&mut self, number: usize) {
        let position = self.one_row_stops().find(|(n, _)| *n == number);
        if let Some((_, position)) = position {
            self.cursor = position;
        }
    }

    /// Get current cursor position
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Get total number of items
    pub fn total_items(&self) -> usize {
        self.items.len()
    }

    /// Get number of filtered items
    pub fn filtered_count(&self) -> usize {
        self.filtered_indices.len()
    }

    /// Get the fuzzy match positions for a given item (for highlighting)
    pub fn match_indices(&self, item_index: usize) -> Option<Vec<usize>> {
        let pattern = self.pattern();
        if pattern.is_empty() {
            return None;
        }

        let item = self.items.get(item_index)?;
        let mut indices = vec![];
        for word in pattern.split_whitespace() {
            indices.extend(self.matcher.fuzzy_indices(&item.display, word)?.1);
        }
        indices.sort_unstable();
        indices.dedup();
        Some(indices)
    }

    /// How well `display` matches `pattern`, if it does: as fzf matches, each of the pattern's
    /// words fuzzily, in any order, adding up their scores.
    fn score(&self, display: &str, pattern: &str) -> Option<i64> {
        pattern
            .split_whitespace()
            .map(|word| self.matcher.fuzzy_match(display, word))
            .sum()
    }

    /// Get current status
    pub fn status(&self) -> &PickerStatus {
        &self.status
    }

    /// Mark picker as done (user selected an item)
    pub fn done(&mut self) {
        self.status = PickerStatus::Done;
    }

    /// Mark picker as cancelled (user cancelled)
    pub(crate) fn switch(&mut self) {
        self.status = PickerStatus::Switched;
    }

    pub fn cancel(&mut self) {
        self.status = PickerStatus::Cancelled;
    }

    /// Check if picker is done
    #[cfg(test)]
    pub fn is_done(&self) -> bool {
        self.status == PickerStatus::Done
    }

    /// Check if picker is cancelled
    #[cfg(test)]
    pub fn is_cancelled(&self) -> bool {
        self.status == PickerStatus::Cancelled
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn create_test_items() -> Vec<PickerItem> {
        vec![
            PickerItem::new("main", "main".to_string()),
            PickerItem::new("develop", "develop".to_string()),
            PickerItem::new("feature/test", "feature/test".to_string()),
            PickerItem::new("feature/new", "feature/new".to_string()),
            PickerItem::new("bugfix/123", "bugfix/123".to_string()),
        ]
    }

    #[test]
    fn test_picker_item_new() {
        let item = PickerItem::new("main", "main");
        assert_eq!(item.display.as_ref(), "main");
        assert_eq!(item.value, "main");
    }

    #[test]
    fn test_picker_state_new() {
        let items = create_test_items();
        let state = PickerState::new("Select branch", items.clone());

        assert_eq!(state.prompt_text.as_ref(), "Select branch");
        assert_eq!(state.total_items(), 5);
        assert_eq!(state.filtered_count(), 5);
        assert_eq!(state.cursor(), 0);
        assert_eq!(state.pattern(), "");
        assert_eq!(state.status(), &PickerStatus::Active);
    }

    #[test]
    fn test_empty_pattern_shows_all_items() {
        let items = create_test_items();
        let state = PickerState::new("Select", items);

        assert_eq!(state.filtered_count(), 5);
        assert_eq!(state.filtered_indices, vec![0, 1, 2, 3, 4]);
    }

    #[test]
    fn test_fuzzy_filtering() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::empty()));
        state.update_filter();

        // Should match "feature/test", "feature/new", and "bugfix/123" (fuzzy match)
        assert_eq!(state.filtered_count(), 3);

        let filtered: Vec<_> = state.filtered_items().collect();
        assert!(
            filtered
                .iter()
                .any(|(_, item)| item.display == "feature/test")
        );
        assert!(
            filtered
                .iter()
                .any(|(_, item)| item.display == "feature/new")
        );
        assert!(
            filtered
                .iter()
                .any(|(_, item)| item.display == "bugfix/123")
        );
    }

    /// `state` with `text` typed into it.
    fn typed(mut state: PickerState, text: &str) -> PickerState {
        for c in text.chars() {
            state
                .input_state
                .handle_key_event(KeyEvent::new(KeyCode::Char(c), KeyModifiers::empty()));
        }
        state.update_filter();
        state
    }

    /// The pattern is edited with readline's keys, as a prompt's line is.
    #[test]
    fn the_pattern_is_edited_with_readlines_keys() {
        let mut state = typed(PickerState::new("Open file", vec![]), "chasm lib act");
        let mut key = |code: KeyCode, modifiers: KeyModifiers| {
            state
                .input_state
                .handle_key_event(KeyEvent::new(code, modifiers));
            state.pattern().to_owned()
        };
        assert_eq!(key(KeyCode::Backspace, KeyModifiers::ALT), "chasm lib ");
        key(KeyCode::Left, KeyModifiers::ALT);
        key(KeyCode::Left, KeyModifiers::ALT);
        assert_eq!(key(KeyCode::Char('d'), KeyModifiers::ALT), " lib ");
        key(KeyCode::Right, KeyModifiers::ALT);
        assert_eq!(key(KeyCode::Char('w'), KeyModifiers::CONTROL), "  ");
        assert_eq!(key(KeyCode::Char('y'), KeyModifiers::CONTROL), " lib ");
        key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        assert_eq!(key(KeyCode::Char('k'), KeyModifiers::CONTROL), "");
        key(KeyCode::Char('y'), KeyModifiers::CONTROL);
        key(KeyCode::Char('a'), KeyModifiers::CONTROL);
        key(KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(key(KeyCode::Char('!'), KeyModifiers::NONE), " lib !");
    }

    /// A pattern of several words matches an item every one of them matches, in any order, as
    /// fzf's does, and each word's letters are highlighted.
    #[test]
    fn a_pattern_of_several_words_matches_items_each_word_matches() {
        let items: Vec<PickerItem> = [
            "chasm/lib/activity.go",
            "chasm/lib/workflow.go",
            "service/history/activity.go",
        ]
        .into_iter()
        .map(|path| PickerItem::new(path, path.to_owned()))
        .collect();

        let matched = |pattern: &str| -> Vec<String> {
            typed(PickerState::new("Open file", items.clone()), pattern)
                .filtered_items()
                .map(|(_, item)| item.display.to_string())
                .collect()
        };
        assert_eq!(matched("cha lib act"), ["chasm/lib/activity.go"]);
        // Its letters are in "service/history/activity.go" too, but scattered.
        assert_eq!(matched("act cha")[0], "chasm/lib/activity.go");

        let state = typed(PickerState::new("Open file", items), "cha act");
        let highlighted = state.match_indices(0).unwrap();
        assert!(highlighted.contains(&0), "{highlighted:?}");
        assert!(highlighted.contains(&10), "{highlighted:?}");
    }

    #[test]
    fn test_fuzzy_filtering_sorts_by_score() {
        // Create items with varying match quality for pattern "feat"
        let items = vec![
            PickerItem::new("feat", "feat".to_string()), // Exact match
            PickerItem::new("feature", "feature".to_string()), // Prefix match
            PickerItem::new("feature/test", "feature/test".to_string()), // Prefix with more chars
            PickerItem::new("fix-eat-bug", "fix-eat-bug".to_string()), // Scattered match
        ];
        let mut state = PickerState::new("Select", items);

        // Type "feat" pattern
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('t'), KeyModifiers::empty()));
        state.update_filter();

        // All should match
        assert_eq!(state.filtered_count(), 4);

        // Verify sorted by score: exact match > prefix match > scattered match
        let filtered: Vec<_> = state
            .filtered_items()
            .map(|(_, item)| item.display.as_ref())
            .collect();

        // "feat" (exact) should be first, "fix-eat-bug" (scattered) should be last
        assert_eq!(filtered[0], "feat");
        assert_eq!(filtered[filtered.len() - 1], "fix-eat-bug");
    }

    #[test]
    fn test_case_insensitive_matching() {
        let items = vec![
            PickerItem::new("Feature", "Feature".to_string()),
            PickerItem::new("feature", "feature".to_string()),
            PickerItem::new("FEATURE", "FEATURE".to_string()),
        ];

        let mut state = PickerState::new("Select item", items);

        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::empty()));
        state.update_filter();

        // fuzzy-matcher is case-insensitive by default
        assert_eq!(state.filtered_count(), 3);
    }

    #[test]
    fn test_no_matches() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('x'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('y'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('z'), KeyModifiers::empty()));
        state.update_filter();

        assert_eq!(state.filtered_count(), 0);
        assert!(state.selected().is_none());
    }

    #[test]
    fn test_cursor_next() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        assert_eq!(state.cursor(), 0);

        state.next();
        assert_eq!(state.cursor(), 1);

        state.next();
        assert_eq!(state.cursor(), 2);
    }

    #[test]
    fn test_cursor_next_wraps_around() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        // Move to end
        for _ in 0..5 {
            state.next();
        }

        // Should wrap to 0
        assert_eq!(state.cursor(), 0);
    }

    #[test]
    fn test_cursor_previous() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        state.next();
        state.next();
        assert_eq!(state.cursor(), 2);

        state.previous();
        assert_eq!(state.cursor(), 1);

        state.previous();
        assert_eq!(state.cursor(), 0);
    }

    #[test]
    fn test_cursor_previous_wraps_around() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        assert_eq!(state.cursor(), 0);

        state.previous();
        // Should wrap to last item
        assert_eq!(state.cursor(), 4);
    }

    #[test]
    fn test_cursor_resets_when_filter_reduces_items() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        // Move cursor to position 4
        for _ in 0..4 {
            state.next();
        }
        assert_eq!(state.cursor(), 4);

        // Filter to only 2 items
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::empty()));
        state.update_filter();

        // Cursor should reset to 0
        assert_eq!(state.cursor(), 0);
    }

    #[test]
    fn test_scroll_through_many_items() {
        // Create 20 items to test scrolling behavior
        let items: Vec<_> = (0..20)
            .map(|i| PickerItem::new(format!("branch-{:02}", i), format!("branch-{:02}", i)))
            .collect();

        let mut state = PickerState::new("Select", items);

        // Start at first item
        assert_eq!(state.cursor(), 0);

        // Navigate to middle item
        for _ in 0..10 {
            state.next();
        }
        assert_eq!(state.cursor(), 10);

        // Navigate to last item
        for _ in 0..9 {
            state.next();
        }
        assert_eq!(state.cursor(), 19);

        // Wrap around to first
        state.next();
        assert_eq!(state.cursor(), 0);

        // Navigate backwards
        state.previous();
        assert_eq!(state.cursor(), 19);
    }

    #[test]
    fn test_navigation_after_filtering() {
        let items = vec![
            PickerItem::new("feature/a", "feature/a".to_string()),
            PickerItem::new("feature/b", "feature/b".to_string()),
            PickerItem::new("main", "main".to_string()),
            PickerItem::new("develop", "develop".to_string()),
        ];

        let mut state = PickerState::new("Select", items);

        // Filter to get only feature/* branches
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('e'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::empty()));
        state.update_filter();

        // Should have 2 filtered items
        assert_eq!(state.filtered_count(), 2);
        assert_eq!(state.cursor(), 0);

        // Navigate through filtered items
        state.next();
        assert_eq!(state.cursor(), 1);

        // Wrap around
        state.next();
        assert_eq!(state.cursor(), 0);

        // Go backwards
        state.previous();
        assert_eq!(state.cursor(), 1);
    }

    #[test]
    fn test_selected_returns_correct_item() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        let selected = state.selected().unwrap();
        assert_eq!(selected.display.as_ref(), "main");

        state.next();
        state.next();
        let selected = state.selected().unwrap();
        assert_eq!(selected.display.as_ref(), "feature/test");
    }

    #[test]
    fn test_selected_with_filter() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('b'), KeyModifiers::empty()));
        state.update_filter();

        // Should match "bugfix/123"
        let selected = state.selected().unwrap();
        assert_eq!(selected.display.as_ref(), "bugfix/123");
    }

    #[test]
    fn test_filtered_items_order() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('f'), KeyModifiers::empty()));
        state.update_filter();

        let indices: Vec<_> = state.filtered_items().map(|(idx, _)| idx).collect();

        assert_eq!(indices, [2, 3, 4]); // feature/test, feature/new, bugfix/123
    }

    #[test]
    fn test_match_indices_with_pattern() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('m'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('a'), KeyModifiers::empty()));
        state
            .input_state
            .handle_key_event(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::empty()));
        state.update_filter();

        // Get the index of "main" in original items
        let indices = state.match_indices(0);
        assert!(indices.is_some());

        let indices = indices.unwrap();
        assert_eq!(indices.len(), 3); // 'm', 'a', 'i' should match
    }

    #[test]
    fn test_match_indices_empty_pattern() {
        let items = create_test_items();
        let state = PickerState::new("Select", items);

        let indices = state.match_indices(0);
        assert!(indices.is_none());
    }

    #[test]
    fn test_status_transitions() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        assert_eq!(state.status(), &PickerStatus::Active);
        assert!(!state.is_done());
        assert!(!state.is_cancelled());

        state.done();
        assert_eq!(state.status(), &PickerStatus::Done);
        assert!(state.is_done());
        assert!(!state.is_cancelled());
    }

    #[test]
    fn test_status_cancelled() {
        let items = create_test_items();
        let mut state = PickerState::new("Select", items);

        state.cancel();
        assert_eq!(state.status(), &PickerStatus::Cancelled);
        assert!(!state.is_done());
        assert!(state.is_cancelled());
    }

    #[test]
    fn test_empty_items_list() {
        let state = PickerState::new("Select", vec![]);

        assert_eq!(state.total_items(), 0);
        assert_eq!(state.filtered_count(), 0);
        assert_eq!(state.cursor(), 0);
        assert!(state.selected().is_none());
    }

    #[test]
    fn test_cursor_navigation_empty_list() {
        let mut state = PickerState::new("Select", vec![]);

        state.next();
        assert_eq!(state.cursor(), 0);

        state.previous();
        assert_eq!(state.cursor(), 0);
    }

    #[test]
    fn test_single_item_navigation() {
        let items = vec![PickerItem::new("only", "only".to_string())];
        let mut state = PickerState::new("Select", items);

        assert_eq!(state.cursor(), 0);

        state.next();
        assert_eq!(state.cursor(), 0); // Wraps to same item

        state.previous();
        assert_eq!(state.cursor(), 0); // Wraps to same item
    }
}
