use crate::style::Style;
use unicode_segmentation::UnicodeSegmentation;

use crate::config::Config;
use crate::picker::PickerState;
use crate::ui::layout::opts;
use crate::ui::{DASHES, UiTree, layout_blank_rows, layout_cursor, layout_span, repeat_chars};

const MAX_ITEMS_DISPLAY: usize = 10;

/// The picker: the selected item alone in one row, a grid of columns, or a list under a
/// separator and the row of what is typed.
pub(crate) fn layout_picker<'a>(
    layout: &mut UiTree<'a>,
    state: &'a PickerState,
    config: &Config,
    width: usize,
) {
    if state.is_one_row() {
        layout_one_row(layout, state, config);
        return;
    }
    // Separator line
    let separator_style = Style::from(&config.style.separator);
    repeat_chars(layout, width, DASHES, separator_style);

    if state.grid().is_some() {
        layout_grid(layout, state, config);
        return;
    }

    let prompt_style: Style = (&config.style.picker.prompt).into();
    layout.row(opts(), |layout| {
        // A list that is not searched has no search to show.
        if state.assigns_keys() {
            let heading = format!(" {}", state.prompt_text);
            layout_span(layout, (heading.into(), prompt_style));
            return;
        }

        // How many items match of how many, the name of what is asked for, and the text.
        let info_style: Style = (&config.style.picker.info).into();
        let mut row = InputRow::default();
        let count = format!(" {}/{}  ", state.filtered_count(), state.total_items());
        row.label(&count, info_style);
        row.label(&format!("{}: ", state.prompt_text), prompt_style);
        row.typed(&state.input_state, Style::new());
        layout_input_row(layout, &row, width);
    });

    // Calculate visible items range (scroll window)
    let cursor = state.cursor();
    let total_items = state.filtered_items().count();
    let visible_count = MAX_ITEMS_DISPLAY.min(total_items);
    let start = calculate_visible_range(cursor, total_items, MAX_ITEMS_DISPLAY);

    let mut rendered_count = 0;
    for (display_idx, (original_idx, item)) in state
        .filtered_items()
        .enumerate()
        .skip(start)
        .take(visible_count)
    {
        let indices = state.match_indices(original_idx);
        layout_row(
            layout,
            &[(item.display.as_ref(), Style::new())],
            indices.as_deref().unwrap_or_default(),
            (display_idx == cursor).then(|| (&config.style.selection_line).into()),
            false,
            config,
            width,
        );
        rendered_count += 1;
    }

    // Always the same number of rows, for a fixed height.
    layout_blank_rows(layout, MAX_ITEMS_DISPLAY - rendered_count);
}

/// A finder's row of what is typed between two lines, and its list `rows` high below.
pub(crate) fn layout_finder_list<'a>(
    layout: &mut UiTree<'a>,
    finder: &'a crate::finder::Finder,
    config: &Config,
    width: usize,
    rows: usize,
) {
    let list = &finder.list;
    let tree = finder.tree.as_ref();
    layout_finder_line(layout, finder, config, width);

    let (cursor, matched) = match tree {
        Some(tree) => (tree.cursor(), tree.rows().len()),
        None => (list.cursor(), list.matched_count()),
    };
    // Why the line won't run takes the place of the items, dimmed as the box around the line is.
    if let Some(refusal) = finder.refusal().filter(|_| tree.is_none()) {
        let style = Style::from(&config.style.separator);
        layout_row(layout, &[(refusal, style)], &[], None, false, config, width);
        layout_blank_rows(layout, rows.saturating_sub(1));
        return;
    }
    // What a command that failed said comes first, and leaves the items the rest.
    let failure = list.failure().filter(|_| tree.is_none());
    let error_style = Style::from(&config.style.error_msg);
    let failure_rows: Vec<&str> =
        failure.map_or(vec![], |failure| failure.lines().take(rows).collect());
    for &row in &failure_rows {
        layout_row(
            layout,
            &[(row, error_style)],
            &[],
            None,
            false,
            config,
            width,
        );
    }
    let rows = rows - failure_rows.len();

    let start = match tree {
        Some(tree) => tree.first_shown(rows),
        None => list.first_shown(rows),
    };
    let shown = (start..matched.min(start + rows)).collect::<Vec<_>>();
    let selected = |n: usize| (n == cursor).then(|| finder.selected_style(config));
    for &n in &shown {
        match tree {
            Some(tree) => {
                let row = &tree.rows()[n];
                let text = format!("{}{}", "  ".repeat(row.depth), row.name());
                layout_row(
                    layout,
                    &[(text.as_str(), Style::new())],
                    &[],
                    selected(n),
                    true,
                    config,
                    width,
                );
            }
            None => {
                let Some(item) = list.item(n) else {
                    continue;
                };
                let indices = list.match_indices(n);
                let spans: Vec<(&str, Style)> = match &item.rendered {
                    Some(rendered) => rendered
                        .iter()
                        .map(|(text, style)| (text.as_str(), *style))
                        .collect(),
                    None => vec![(item.display.as_str(), Style::new())],
                };
                layout_row(layout, &spans, &indices, selected(n), true, config, width);
            }
        }
    }
    layout_blank_rows(layout, rows - shown.len());
}

/// A row of text being edited, a char and its style at a time: a label, which is not edited,
/// then the text being edited.
#[derive(Default)]
struct InputRow {
    chars: Vec<(char, Style)>,
    /// Where the label ends and the text starts.
    label: usize,
    /// The char the text cursor is on, or the end of the text.
    cursor: usize,
}

impl InputRow {
    fn push(&mut self, text: &str, style: Style) {
        self.chars.extend(text.chars().map(|c| (c, style)));
    }

    /// Append `text` in `style` to the label.
    fn label(&mut self, text: &str, style: Style) {
        self.push(text, style);
        self.label = self.chars.len();
        self.cursor = self.chars.len();
    }

    /// Append the text being edited, in `style`, with its cursor.
    fn typed(&mut self, input: &crate::text_input::TextInput, style: Style) {
        let start = self.chars.len();
        self.push(&input.value, style);
        self.cursor = start + input.position();
    }
}

/// A finder's line, apart from the preview above and the list below: between two lines, or, while
/// it is live, in a box: of heavy lines in `finder_live` while it runs again as it is edited, and
/// of light ones as the separator is while it won't run.
fn layout_finder_line<'a>(
    layout: &mut UiTree<'a>,
    finder: &'a crate::finder::Finder,
    config: &Config,
    width: usize,
) {
    let separator = Style::from(&config.style.separator);
    if !finder.live {
        repeat_chars(layout, width, DASHES, separator);
        layout.row(opts(), |layout| match finder_input_row(finder, config) {
            Some(row) => {
                layout_input_row(layout, &row, width);
            }
            None => layout_span(layout, (" ".into(), Style::new())),
        });
        repeat_chars(layout, width, DASHES, separator);
        return;
    }
    // Heavy lines while the line runs as it is edited, light ones while it won't run, so that the
    // two differ whatever the colours.
    let (style, [top_left, top_right, bottom_left, bottom_right, across, side]) =
        match finder.runs_live {
            true => (
                Style::from(&config.style.finder_live),
                ['┏', '┓', '┗', '┛', '━', '┃'],
            ),
            false => (separator, ['╭', '╮', '╰', '╯', '─', '│']),
        };
    let border = |left: char, right: char| {
        let across = across.to_string().repeat(width.saturating_sub(2));
        format!("{left}{across}{right}")
    };
    layout.row(opts(), |layout| {
        layout_span(layout, (border(top_left, top_right).into(), style))
    });
    layout.row(opts(), |layout| {
        layout_span(layout, (side.to_string().into(), style));
        let room = width.saturating_sub(2);
        let drawn = match finder_input_row(finder, config) {
            Some(row) => layout_input_row(layout, &row, room),
            None => 0,
        };
        let padding = " ".repeat(room.saturating_sub(drawn));
        layout_span(layout, (padding.into(), Style::new()));
        layout_span(layout, (side.to_string().into(), style));
    });
    layout.row(opts(), |layout| {
        layout_span(layout, (border(bottom_left, bottom_right).into(), style))
    });
}

/// A finder's line as a row being edited, its selected text in the style of the list's selected
/// row. In the tree, the path typed, from the tree's root; none while nothing is typed.
fn finder_input_row(finder: &crate::finder::Finder, config: &Config) -> Option<InputRow> {
    if let Some(tree) = &finder.tree {
        if tree.typed.is_empty() {
            return None;
        }
        let mut row = InputRow::default();
        row.label(" ", Style::new());
        row.typed(&tree.typed.input, Style::new());
        return Some(row);
    }
    let mut row = InputRow::default();
    row.label(" ", Style::new());
    row.typed(&finder.line.input, Style::new());
    if let Some(selected) = &finder.line.selected {
        let style = finder.selected_style(config);
        let label = row.label;
        for (at, (_, char_style)) in row.chars[label..].iter_mut().enumerate() {
            if selected.contains(&at) {
                *char_style = style;
            }
        }
    }
    Some(row)
}

/// `row`, cut to `width` so that it stays one row with the text cursor in view: what is before
/// the cursor is cut at its start, and what is after it at its end, each with `…` where it was
/// cut, so that what is typed does not move as more is typed while the row has room. The
/// columns it takes.
fn layout_input_row(layout: &mut UiTree<'_>, row: &InputRow, width: usize) -> usize {
    use unicode_width::UnicodeWidthChar;
    let chars = &row.chars;
    let ellipsis = |cut: bool| usize::from(cut);
    let label = &chars[..row.label];
    let at_cursor = chars.get(row.cursor).map(|&(c, _)| c);
    let cursor_width = at_cursor.map_or(1, |c| c.width().unwrap_or(0));
    let room = width.saturating_sub(width_of(label) + cursor_width);
    let (before, before_cut) = cut_start(&chars[row.label..row.cursor], room);
    let room = room.saturating_sub(width_of(before) + ellipsis(before_cut));
    let after_start = row.cursor + usize::from(row.cursor < chars.len());
    let (after, after_cut) = cut_end(&chars[after_start..], room);

    let mut spans = Spans::default();
    spans.extend(label);
    if before_cut {
        spans.push('…', chars[row.label].1);
    }
    spans.extend(before);
    spans.layout(layout);
    layout_cursor(layout, at_cursor.map_or(String::new(), String::from));
    spans.extend(after);
    if after_cut {
        spans.push('…', chars[after_start + after.len()].1);
    }
    spans.layout(layout);
    width_of(label)
        + ellipsis(before_cut)
        + width_of(before)
        + cursor_width
        + width_of(after)
        + ellipsis(after_cut)
}

fn width_of(chars: &[(char, Style)]) -> usize {
    use unicode_width::UnicodeWidthChar;
    chars.iter().map(|(c, _)| c.width().unwrap_or(0)).sum()
}

/// `chars` cut at their start to `room` columns, leaving a column for `…`, and whether they were
/// cut.
fn cut_start(mut chars: &[(char, Style)], room: usize) -> (&[(char, Style)], bool) {
    let cut = width_of(chars) > room;
    while cut && width_of(chars) + 1 > room && !chars.is_empty() {
        chars = &chars[1..];
    }
    (chars, cut)
}

/// `chars` cut at their end, as [`cut_start`] cuts at the start.
fn cut_end(mut chars: &[(char, Style)], room: usize) -> (&[(char, Style)], bool) {
    let cut = width_of(chars) > room;
    while cut && width_of(chars) + 1 > room && !chars.is_empty() {
        chars = &chars[..chars.len() - 1];
    }
    (chars, cut)
}

/// Chars gathered into spans of one style.
#[derive(Default)]
struct Spans(Vec<(String, Style)>);

impl Spans {
    fn push(&mut self, c: char, style: Style) {
        match self.0.last_mut() {
            Some((text, last)) if *last == style => text.push(c),
            _ => self.0.push((c.to_string(), style)),
        }
    }

    fn extend(&mut self, chars: &[(char, Style)]) {
        for &(c, style) in chars {
            self.push(c, style);
        }
    }

    /// Lay out the spans gathered, and start again.
    fn layout(&mut self, layout: &mut UiTree<'_>) {
        for (text, style) in self.0.drain(..) {
            layout_span(layout, (text.into(), style));
        }
    }
}

/// The column left of an item's row: the cursor's bar if the row is selected, in `selected`, the
/// style of the selected row; else the bar of a screen's selected section if `bar`, else a space.
fn layout_gutter(layout: &mut UiTree<'_>, selected: Option<Style>, bar: bool, config: &Config) {
    let style = &config.style;
    let (symbol, gutter_style) = match selected {
        Some(selected) => (style.cursor.symbol, selected.patch((&style.cursor).into())),
        None if bar => (style.selection_bar.symbol, (&style.selection_bar).into()),
        None => (' ', Style::new()),
    };
    layout_span(layout, (symbol.to_string().into(), gutter_style));
}

/// An item's row: its gutter ([`layout_gutter`]), then its spans, the graphemes `indices` gives
/// marked as search matches are, cut to `width` with `…` where cut. If it is selected,
/// `selected`, the style of the selected row, is over its spans' styles and runs to the end of
/// the row, so that the row stands out over a renderer's colors.
fn layout_row(
    layout: &mut UiTree<'_>,
    spans: &[(&str, Style)],
    indices: &[usize],
    selected: Option<Style>,
    bar: bool,
    config: &Config,
    width: usize,
) {
    use unicode_width::UnicodeWidthStr;
    let base = selected.unwrap_or_default();
    let highlight: Style = (&config.style.search_match).into();
    let room = width.saturating_sub(1);
    let total: usize = spans.iter().map(|(text, _)| text.width()).sum();
    // Room for `…` where the row is cut.
    let keep = if total > room {
        room.saturating_sub(1)
    } else {
        room
    };
    let mut shown: Vec<(String, Style)> = vec![];
    let mut used = 0;
    let mut n = 0;
    'spans: for &(text, span_style) in spans {
        for grapheme in text.graphemes(true) {
            if used + grapheme.width() > keep {
                break 'spans;
            }
            used += grapheme.width();
            let mut style = span_style.patch(base);
            if indices.contains(&n) {
                style = style.patch(highlight);
            }
            n += 1;
            match shown.last_mut() {
                Some((last, last_style)) if *last_style == style => last.push_str(grapheme),
                _ => shown.push((grapheme.to_owned(), style)),
            }
        }
    }
    if total > room {
        shown.push(("…".to_owned(), base));
        used += 1;
    }
    layout.row(opts(), |layout| {
        layout_gutter(layout, selected, bar, config);
        for (text, style) in shown {
            layout_span(layout, (text.into(), style));
        }
        if selected.is_some() {
            layout_span(layout, (" ".repeat(room.saturating_sub(used)).into(), base));
        }
    });
}

/// The items in their columns side by side, each under its heading, leaving out
/// columns with none. The columns scroll together, to keep the cursor in view.
fn layout_grid<'a>(layout: &mut UiTree<'a>, state: &'a PickerState, config: &Config) {
    let Some(grid) = state.grid() else {
        return;
    };
    let heading_style: Style = (&config.style.picker.prompt).into();
    let columns: Vec<(usize, Vec<usize>)> = (0..grid.headings.len())
        .map(|column| (column, state.column_positions(column)))
        .filter(|(_, positions)| !positions.is_empty())
        .collect();
    let longest = columns
        .iter()
        .map(|(_, positions)| positions.len())
        .max()
        .unwrap_or(0);
    let cursor_row = columns
        .iter()
        .find_map(|(_, positions)| positions.iter().position(|&p| p == state.cursor()))
        .unwrap_or(0);
    let start = calculate_visible_range(cursor_row, longest, MAX_ITEMS_DISPLAY);
    let items: Vec<_> = state.filtered_items().map(|(_, item)| item).collect();

    layout.row(opts().gap(3), |layout| {
        for (column, positions) in &columns {
            layout.col(opts(), |layout| {
                layout.row(opts(), |layout| {
                    let heading = format!(" {}", grid.headings[*column]);
                    layout_span(layout, (heading.into(), heading_style));
                });
                for row in start..start + MAX_ITEMS_DISPLAY {
                    layout.row(opts(), |layout| match positions.get(row) {
                        Some(&position) => {
                            layout_item(layout, items[position], position == state.cursor(), config)
                        }
                        None => layout_span(layout, (" ".into(), Style::new())),
                    });
                }
            });
        }
    });
}

/// An item's row: the cursor's bar if it is selected, then its text.
fn layout_item<'a>(
    layout: &mut UiTree<'a>,
    item: &'a crate::picker::PickerItem,
    is_selected: bool,
    config: &Config,
) {
    if is_selected {
        let cursor_style =
            Style::from(&config.style.selection_line).patch((&config.style.cursor).into());
        let indicator = format!("{}", config.style.cursor.symbol);
        layout_span(layout, (indicator.into(), cursor_style));
        layout_span(
            layout,
            (
                item.display.as_ref().into(),
                (&config.style.selection_line).into(),
            ),
        );
    } else {
        layout_span(layout, (" ".into(), Style::new()));
        layout_span(layout, (item.display.as_ref().into(), Style::new()));
    }
}

/// The selected item alone, its number, and any search typed in the list: no
/// more than that, so that the screen above stays in view. The number is the
/// digit that selects the item, so the first is 0; an item one row passes
/// over has none.
fn layout_one_row<'a>(layout: &mut UiTree<'a>, state: &'a PickerState, config: &Config) {
    let prompt_style: Style = (&config.style.picker.prompt).into();
    let info_style: Style = (&config.style.picker.info).into();
    let selection_style: Style = (&config.style.selection_line).into();
    layout.row(opts(), |layout| {
        let (number, last) = state.one_row_number();
        let number = number.map_or("-".to_owned(), |n| n.to_string());
        layout_span(layout, (format!(" {number}/{last}  ").into(), info_style));
        layout_span(
            layout,
            (format!("{}: ", state.prompt_text).into(), prompt_style),
        );
        if let Some(item) = state.selected() {
            layout_span(layout, (item.display.as_ref().into(), selection_style));
        }
        if !state.pattern().is_empty() {
            layout_span(
                layout,
                (format!("   filter: {}", state.pattern()).into(), info_style),
            );
        }
    });
}

/// Calculate the visible range start for scrolling based on cursor position
fn calculate_visible_range(cursor: usize, total: usize, max_items: usize) -> usize {
    if total <= max_items {
        return 0;
    }

    // Center the cursor in the visible window
    let half = max_items / 2;
    if cursor < half {
        0
    } else if cursor >= total - half {
        total - max_items
    } else {
        cursor - half
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::picker::{PickerItem, PickerState};
    use crate::ui::layout::LayoutTree;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use itertools::Itertools;
    use std::collections::BTreeMap;

    /// Create a default test config for picker tests
    fn test_config() -> Config {
        use crate::config::{GeneralConfig, PickerBindingsConfig, StyleConfig};

        let mut binding_errors = Vec::new();
        Config {
            general: GeneralConfig::default(),
            style: StyleConfig::default(),
            bindings: crate::bindings::Bindings::from_menus(BTreeMap::new(), &mut binding_errors),
            picker_bindings: crate::config::PickerBindings::from_config(
                PickerBindingsConfig::default(),
                &mut binding_errors,
            ),
            binding_errors,
            file: figment::Figment::new(),
        }
    }

    fn create_test_items() -> Vec<PickerItem> {
        vec![
            PickerItem::new("main", "main".to_string()),
            PickerItem::new("develop", "develop".to_string()),
            PickerItem::new("feature/test", "feature/test".to_string()),
            PickerItem::new("feature/new", "feature/new".to_string()),
            PickerItem::new("bugfix/123", "bugfix/123".to_string()),
        ]
    }

    /// Render the picker layout to a string for testing purposes.
    /// Note: ASCII only — does not support Unicode beyond single-byte chars.
    fn render_to_string(
        computed: crate::ui::layout::Computed<'_, crate::ui::Span<'_>, Style>,
        width: usize,
        height: usize,
    ) -> String {
        let mut grid = vec![' '; height * width];

        for item in computed.iter() {
            let x0 = item.pos[0] as usize;
            let y0 = item.pos[1] as usize;
            let item_width = item.size[0] as usize;
            // The text cursor past the end of the text, on a blank, as a terminal draws a
            // block cursor.
            let text = match item.data {
                crate::ui::layout::Payload::Leaf(crate::ui::Span(cow, style))
                    if style.cursor && cow == " " =>
                {
                    "█"
                }
                crate::ui::layout::Payload::Leaf(crate::ui::Span(cow, _)) => cow.as_ref(),
                crate::ui::layout::Payload::Container(_style) => "",
            };

            for (i, c) in text.chars().take(item_width).enumerate() {
                if y0 < height && x0 + i < width {
                    grid[y0 * width + (x0 + i)] = c;
                }
            }
        }

        grid.chunks(width)
            .map(|row| row.iter().collect::<String>().trim_end().to_string())
            .join("\n")
    }

    #[test]
    fn test_picker_empty_input() {
        let items = create_test_items();
        let state = PickerState::new("Select branch", items);
        let config = test_config();

        let mut layout = LayoutTree::new();
        layout.col(crate::ui::layout::opts(), |layout| {
            layout_picker(layout, &state, &config, 40);
        });
        insta::assert_snapshot!(render_to_string(layout.compute([40, 15]), 40, 15));
    }

    #[test]
    fn test_picker_with_filter() {
        let items = create_test_items();
        let mut state = PickerState::new("Select branch", items);

        // Type "fea" to filter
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

        let config = test_config();

        let mut layout = LayoutTree::new();
        layout.col(crate::ui::layout::opts(), |layout| {
            layout_picker(layout, &state, &config, 40);
        });
        insta::assert_snapshot!(render_to_string(layout.compute([40, 15]), 40, 15));
    }

    #[test]
    fn test_picker_cursor_movement() {
        let items = create_test_items();
        let mut state = PickerState::new("Select branch", items);

        // Move cursor to third item
        state.next();
        state.next();

        let config = test_config();

        let mut layout = LayoutTree::new();
        layout.col(crate::ui::layout::opts(), |layout| {
            layout_picker(layout, &state, &config, 40);
        });
        insta::assert_snapshot!(render_to_string(layout.compute([40, 15]), 40, 15));
    }

    #[test]
    fn test_picker_scroll_many_items() {
        // Create 20 items to test scrolling
        let items: Vec<_> = (0..20)
            .map(|i| PickerItem::new(format!("branch-{:02}", i), format!("branch-{:02}", i)))
            .collect();

        let mut state = PickerState::new("Select branch", items);
        let config = test_config();

        // Move cursor to middle (position 10)
        for _ in 0..10 {
            state.next();
        }

        let mut layout = LayoutTree::new();
        layout.col(crate::ui::layout::opts(), |layout| {
            layout_picker(layout, &state, &config, 40);
        });
        insta::assert_snapshot!(render_to_string(layout.compute([40, 15]), 40, 15));
    }

    #[test]
    fn test_picker_scroll_near_end() {
        // Create 20 items to test scrolling near the end
        let items: Vec<_> = (0..20)
            .map(|i| PickerItem::new(format!("branch-{:02}", i), format!("branch-{:02}", i)))
            .collect();

        let mut state = PickerState::new("Select branch", items);
        let config = test_config();

        // Move cursor near end (position 18)
        for _ in 0..18 {
            state.next();
        }

        let mut layout = LayoutTree::new();
        layout.col(crate::ui::layout::opts(), |layout| {
            layout_picker(layout, &state, &config, 40);
        });
        insta::assert_snapshot!(render_to_string(layout.compute([40, 15]), 40, 15));
    }

    #[test]
    fn test_picker_filtered_with_navigation() {
        let items = create_test_items();
        let mut state = PickerState::new("Select branch", items);

        // Filter to get feature branches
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

        // Navigate to second item
        state.next();

        let config = test_config();

        let mut layout = LayoutTree::new();
        layout.col(crate::ui::layout::opts(), |layout| {
            layout_picker(layout, &state, &config, 40);
        });
        insta::assert_snapshot!(render_to_string(layout.compute([40, 15]), 40, 15));
    }

    #[test]
    fn test_picker_no_matches() {
        let items = create_test_items();
        let mut state = PickerState::new("Select branch", items);

        // Type something that doesn't match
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

        let config = test_config();

        let mut layout = LayoutTree::new();
        layout.col(crate::ui::layout::opts(), |layout| {
            layout_picker(layout, &state, &config, 40);
        });
        insta::assert_snapshot!(render_to_string(layout.compute([40, 15]), 40, 15));
    }

    #[test]
    fn test_picker_narrow_width() {
        let items = create_test_items();
        let state = PickerState::new("Select", items);
        let config = test_config();

        let mut layout = LayoutTree::new();
        layout.col(crate::ui::layout::opts(), |layout| {
            layout_picker(layout, &state, &config, 20);
        });
        insta::assert_snapshot!(render_to_string(layout.compute([20, 15]), 20, 15));
    }

    /// The row of `typed` with the cursor at `position`, drawn `width` wide.
    fn input_row(typed: &str, position: usize, width: usize) -> String {
        let mut input = crate::text_input::TextInput::default();
        input.value = typed.to_owned();
        input.move_to(position);
        let mut row = InputRow::default();
        row.label(" ", Style::new());
        row.typed(&input, Style::new());
        let mut layout = LayoutTree::new();
        layout.row(crate::ui::layout::opts(), |layout| {
            layout_input_row(layout, &row, width);
        });
        render_to_string(layout.compute([width as u16, 1]), width, 1)
    }

    #[test]
    fn text_too_long_for_the_row_is_cut_before_the_cursor_at_its_start() {
        assert_eq!(input_row("abcdefghijklmnop", 16, 10), " …jklmnop█");
        assert_eq!(input_row("abcdefghijklmnop", 0, 10), " abcdefgh…");
    }

    #[test]
    fn text_after_the_cursor_stays_put_as_the_cursor_moves_and_is_cut_at_its_end() {
        let line = "abc | delta filter longfilter";
        assert_eq!(input_row(line, 0, 23), " abc | delta filter lo…");
        // The terminal's cursor, on the space after `abc`, drawn as a block cursor is.
        assert_eq!(input_row(line, 3, 23), " abc█| delta filter lo…");
    }
}
