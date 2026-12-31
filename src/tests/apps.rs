//! Apps defined in config: what each part of an app does, in apps other than files, and
//! what every app must do whatever it is.

use super::helpers::held::Held;
use super::helpers::pipeline_app::PipelineAppFrame;
use super::*;
use crate::app::App;
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// The key that opens the app a test defines.
const KEY: char = 't';

fn parts(parts: &[(&str, &str)]) -> BTreeMap<String, String> {
    parts
        .iter()
        .map(|(part, value)| ((*part).to_owned(), (*value).to_owned()))
        .collect()
}

/// `ctx` with the app `name` defined by `parts`, opened by `key`.
fn define(ctx: &mut TestContext, name: &str, parts: BTreeMap<String, String>, key: char) {
    let config = ctx.config();
    config.general.apps.insert(name.to_owned(), parts);
    config
        .general
        .diff_renderer
        .feature_keys
        .insert(name.to_owned(), key.into());
}

/// The app, with the app `test` defined by `parts` and opened by [`KEY`].
fn init_with_app(ctx: &mut TestContext, parts_: &[(&str, &str)]) -> App {
    define(ctx, "test", parts(parts_), KEY);
    ctx.init_app()
}

/// A command printing each of `lines` on its own line.
fn printing(lines: &[&str]) -> String {
    format!("printf '%s\\n' {}", shell_words::join(lines))
}

/// The JSON items of a page search: a display row, what the filter matches, an id and a url.
fn pages() -> String {
    printing(&[
        r#"{"display": "Page one", "match": "alpha", "id": "p1", "url": "https://pages/1"}"#,
        r#"{"display": "Page two", "match": "beta", "id": "p2", "url": "https://pages/2"}"#,
    ])
}

/// Open the app on [`KEY`] and update until it lists `items` items.
fn open(ctx: &mut TestContext, app: &mut App, items: usize) -> PipelineAppFrame {
    ctx.update(app, keys(&KEY.to_string()));
    ctx.wait_for_pipeline_app(app, |pipeline_app| pipeline_app.items().len() == items)
}

/// Update until `path`, relative to the repository, exists, and return what it contains.
fn wait_for_file(ctx: &mut TestContext, app: &mut App, path: &str) -> String {
    let path = ctx.dir.join(path);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !path.exists() {
        assert!(Instant::now() < deadline, "{}", ctx.redact_buffer());
        settle(ctx, app);
    }
    fs::read_to_string(path).unwrap()
}

/// Update a few times, as ticks do, for whatever is due to happen to happen.
fn settle(ctx: &mut TestContext, app: &mut App) {
    for _ in 0..10 {
        ctx.update(app, vec![crossterm::event::Event::FocusGained]);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Update until `held` has started `runs` runs.
fn wait_for_runs(ctx: &mut TestContext, app: &mut App, held: &Held, runs: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while held.runs().len() < runs {
        assert!(
            Instant::now() < deadline,
            "{} runs:\n{}",
            held.runs().len(),
            ctx.redact_buffer()
        );
        settle(ctx, app);
    }
}

/// `text` with its words one space apart, as a message is before it wraps.
fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The lines of the file `path` in the repository, or none if there is none.
fn lines_of(ctx: &TestContext, path: &str) -> Vec<String> {
    fs::read_to_string(ctx.dir.join(path))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn an_apps_debounce_runs_the_source_once_for_keys_typed_within_it() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-source"));
    let source = shell_words::join(held.command(&["echo"])) + " {query}";
    let mut app = init_with_app(&mut ctx, &[("pipeline", &source), ("debounce", "1s")]);
    ctx.update(&mut app, keys(&KEY.to_string()));

    ctx.update(&mut app, keys("a"));
    // Long enough for a run started by `a` to have recorded itself, and well within the
    // debounce.
    std::thread::sleep(Duration::from_millis(300));
    settle(&mut ctx, &mut app);
    ctx.update(&mut app, keys("b"));
    wait_for_runs(&mut ctx, &mut app, &held, 1);
    std::thread::sleep(Duration::from_millis(1200));
    settle(&mut ctx, &mut app);

    let runs = held.runs();
    assert_eq!(runs.len(), 1, "{runs:#?}");
    assert!(runs[0].args.ends_with("ab"), "{runs:#?}");
}

/// What a failed run said is about its line: once the line runs again, it goes, though the new
/// run has listed nothing yet.
#[test]
fn a_failed_runs_message_goes_once_the_line_runs_again() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-source"));
    let script = r#"if [ "$1" = bad ]; then echo oops >&2; exit 3; fi; echo "$1""#;
    let source = shell_words::join(held.command(&["sh", "-c", script, "sh"])) + " {query}";
    let mut app = init_with_app(&mut ctx, &[("pipeline", &source)]);
    held.release();
    ctx.update(&mut app, keys(&KEY.to_string()));
    ctx.update(&mut app, keys("bad"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.list.iter().any(|row| row.contains("oops"))
    });

    held.hold();
    ctx.update(&mut app, keys("<backspace><backspace><backspace>good"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    settle(&mut ctx, &mut app);
    let pipeline_app = ctx.pipeline_app();
    assert!(
        !pipeline_app.list.iter().any(|row| row.contains("oops")),
        "{pipeline_app:#?}"
    );

    held.release();
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.items() == ["good"]);
}

/// An app defined only in a user's config, with the files app's definition, is the files app:
/// built-in apps have nothing user apps cannot have.
#[test]
fn an_app_defined_as_files_is_drawn_as_files_is() {
    fn pipeline_app_after(open: &str) -> Vec<String> {
        let mut ctx = setup_clone!();
        fs::create_dir_all(ctx.dir.join("zz-dir")).unwrap();
        fs::write(ctx.dir.join("zz-dir").join("zz-one.txt"), "one contents\n").unwrap();
        fs::write(ctx.dir.join("zz-two.txt"), "two contents\n").unwrap();
        let files = ctx.config().general.apps["files"].clone();
        define(&mut ctx, "filez", files, KEY);
        let mut app = ctx.init_app();
        let mut drawn = vec![];

        ctx.update(&mut app, keys(open));
        ctx.update(&mut app, keys("zz-one"));
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
            pipeline_app.matched() == 1 && pipeline_app.preview_text().contains("one contents")
        });
        drawn.push(ctx.redact_buffer());
        ctx.update(&mut app, keys("<ctrl+l>"));
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
            pipeline_app
                .selected()
                .is_some_and(|row| row == "zz-one.txt")
                && pipeline_app.preview_text().contains("one contents")
        });
        drawn.push(ctx.redact_buffer());
        ctx.update(&mut app, keys("<left>"));
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
            pipeline_app.selected().is_some_and(|row| row == "zz-dir/")
        });
        drawn.push(ctx.redact_buffer());
        ctx.update(&mut app, keys("<right><enter>"));
        drawn.push(ctx.redact_buffer());
        ctx.update(&mut app, keys("<left>"));
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
            pipeline_app
                .selected()
                .is_some_and(|row| row == "zz-one.txt")
        });
        drawn.push(ctx.redact_buffer());
        drawn
    }

    assert_eq!(
        pipeline_app_after(&KEY.to_string()),
        pipeline_app_after(".")
    );
}

#[test]
fn a_json_items_display_is_shown_and_its_match_is_what_the_filter_matches() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(&mut ctx, &[("pipeline", &pages()), ("items", "json")]);

    let pipeline_app = open(&mut ctx, &mut app, 2);
    assert_eq!(pipeline_app.items(), ["Page one", "Page two"]);

    ctx.update(&mut app, keys("beta"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.filter() == "beta");
    assert_eq!(pipeline_app.items(), ["Page two"]);

    ctx.update(
        &mut app,
        keys("<backspace><backspace><backspace><backspace>page"),
    );
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.filter() == "page");
    assert_eq!(pipeline_app.items(), Vec::<String>::new());
}

#[test]
fn a_json_items_fields_fill_the_preview_and_the_actions() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &pages()),
            ("items", "json"),
            ("preview", "rows echo preview of {id}"),
            ("ctrl+o", "run echo {url} > acted.txt"),
        ],
    );
    open(&mut ctx, &mut app, 2);

    ctx.update(&mut app, keys("<down>"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("preview of p2")
    });

    ctx.update(&mut app, keys("<ctrl+o>"));
    assert_eq!(
        wait_for_file(&mut ctx, &mut app, "acted.txt"),
        "https://pages/2\n"
    );
}

#[test]
fn a_markdown_preview_renders_what_its_command_prints_as_markdown() {
    let mut ctx = setup_clone!();
    ctx.config().general.markdown_renderer = super::markdown::fake_markdown_renderer();
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&["one"])),
            ("preview", "markdown printf '# Title of %s\\n' {text}"),
        ],
    );

    open(&mut ctx, &mut app, 1);

    let pipeline_app = ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("Title of one")
    });
    let preview = pipeline_app.preview_text();
    assert!(preview.contains("═════"), "{preview}");
    assert!(!preview.contains("# Title"), "{preview}");
}

/// The color of the cell at the start of the row showing `text`.
fn fg_of(ctx: &TestContext, text: &str) -> String {
    let crate::term::TermBackend::Test { buffer, .. } = &ctx.term else {
        unreachable!();
    };
    let width = buffer.width as usize;
    let rows: Vec<String> = buffer
        .cells
        .chunks(width)
        .map(|row| row.iter().map(|cell| cell.symbol.as_str()).collect())
        .collect();
    let (y, x) = rows
        .iter()
        .enumerate()
        .find_map(|(y, row)| row.find(text).map(|x| (y, row[..x].chars().count())))
        .unwrap_or_else(|| panic!("no row with {text}:\n{}", ctx.redact_buffer()));
    format!("{:?}", buffer.cells[y * width + x].fg)
}

#[test]
fn a_rows_preview_shows_what_its_command_prints_in_its_colors() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&["one"])),
            ("preview", r"rows printf '\033[31mred %s\033[0m\n' {text}"),
        ],
    );

    open(&mut ctx, &mut app, 1);

    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("red one")
    });
    assert_eq!(fg_of(&ctx, "red one"), "Indexed(1)");
}

/// A preview is rendered on another thread, whatever its kind.
#[test]
fn typing_does_not_wait_for_a_markdown_preview() {
    let mut ctx = setup_clone!();
    ctx.config().general.markdown_renderer = super::markdown::fake_markdown_renderer();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-preview"));
    let preview = format!(
        "markdown {} {{text}}",
        shell_words::join(held.command(&["echo"]))
    );
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&["one", "two"])),
            ("preview", &preview),
        ],
    );
    open(&mut ctx, &mut app, 2);
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    for (n, c) in "tw".chars().enumerate() {
        let started = Instant::now();
        ctx.update(&mut app, keys(&c.to_string()));
        assert!(started.elapsed() < Duration::from_secs(5), "waited at {n}");
        let so_far: String = "tw".chars().take(n + 1).collect();
        assert_eq!(ctx.pipeline_app().filter(), so_far);
    }
    assert!(held.runs().iter().all(|run| !run.finished));
}

#[test]
fn moving_away_from_an_item_and_back_does_not_run_its_preview_again() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&["one", "two"])),
            (
                "preview",
                "rows echo {text} >> previewed.txt; echo preview of {text}",
            ),
        ],
    );
    open(&mut ctx, &mut app, 2);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("preview of one")
    });

    ctx.update(&mut app, keys("<down>"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("preview of two")
    });
    ctx.update(&mut app, keys("<up>"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("preview of one")
    });
    settle(&mut ctx, &mut app);

    assert_eq!(lines_of(&ctx, "previewed.txt"), ["one", "two"]);
}

/// A key's argument written `$(<command>)` is what the command prints: here a stand-in for a
/// command that writes a page to a file and prints the file's path.
#[test]
fn an_action_whose_argument_is_a_command_opens_what_the_command_printed() {
    let mut ctx = setup_clone!();
    let pull = "mkdir -p pulled && echo pulled page {id} > pulled/{id}.md && echo pulled/{id}.md";
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &pages()),
            ("items", "json"),
            ("enter", &format!("open $({pull})")),
        ],
    );
    open(&mut ctx, &mut app, 2);

    ctx.update(&mut app, keys("<down><enter>"));

    let screen = ctx.redact_buffer();
    assert!(!ctx.shows_pipeline_app(), "{screen}");
    assert!(screen.contains("pulled page p2"), "{screen}");
}

/// A key whose action needs a field a row of text doesn't have says it can't, as the row's output
/// isn't one delta tui recognizes.
#[test]
fn a_key_on_a_row_of_text_says_its_output_format_is_not_recognized() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&["one"])),
            ("ctrl+o", "run open {url}"),
        ],
    );
    open(&mut ctx, &mut app, 1);

    ctx.update(&mut app, keys("<ctrl+o>"));

    let screen = words(&ctx.redact_buffer().replace('|', ""));
    assert!(
        screen.contains("Cannot run ctrl+o: this row's output format is not recognized"),
        "{screen}"
    );
}

/// A key whose action needs a field a JSON row lacks says which.
#[test]
fn a_key_using_a_field_a_json_row_lacks_says_which() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&[r#"{"display": "one"}"#])),
            ("items", "json"),
            ("ctrl+o", "run open {url}"),
        ],
    );
    open(&mut ctx, &mut app, 1);

    ctx.update(&mut app, keys("<ctrl+o>"));

    let screen = words(&ctx.redact_buffer().replace('|', ""));
    assert!(
        screen.contains("Cannot run ctrl+o: this row has no url"),
        "{screen}"
    );
}

/// A row without a field its preview uses has no preview, as rows of another kind than the app
/// expects, such as `ls -l`'s in files, have none.
#[test]
fn a_row_without_a_field_its_preview_uses_has_no_preview() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&["one"])),
            ("preview", "rows echo {url}"),
        ],
    );

    open(&mut ctx, &mut app, 1);
    settle(&mut ctx, &mut app);

    let preview = ctx.pipeline_app().preview_text();
    assert!(preview.trim().is_empty(), "{preview}");
}

/// What is wrong with an app is said on startup, with what else is wrong with the config, and
/// not only when the app is opened.
#[test]
fn an_app_binding_right_is_refused_on_startup() {
    let config = crate::config::configured_with(
        "",
        "[delta \"app.notion\"]\n\tpipeline = notion-search {query}\n\tkey = right open {path}\n",
        None,
    )
    .unwrap();
    assert_eq!(
        config.binding_errors,
        [
            "- app notion: right moves the text cursor in a pipeline app: put what it does on another key, such as enter"
        ]
    );
}

/// An app is a section of its own in git config, its keys each a `key` line. A later value wins, and
/// a built-in app keeps the parts that are not set. The case of the app's name is kept.
#[test]
fn an_app_is_a_section_of_git_config() {
    let config = crate::config::configured(
        "",
        r#"
[delta "app.My.Notes"]
    pipeline = notes list
    empty = x
[delta "app.My.Notes"]
    pipeline = notes search {query}
    key = enter open {path}
    key = ctrl+o run open {url}
    key = enter edit {path}
[delta "app.files"]
    key = ctrl+t run echo {file}
"#,
    );
    let apps = &config.general.apps;
    let notes: Vec<(&str, &str)> = apps["My.Notes"]
        .iter()
        .map(|(part, value)| (part.as_str(), value.as_str()))
        .collect();
    assert_eq!(
        notes,
        [
            ("ctrl+o", "run open {url}"),
            ("enter", "edit {path}"),
            ("pipeline", "notes search {query}"),
        ]
    );
    assert_eq!(apps["files"]["ctrl+t"], "run echo {file}");
    assert_eq!(apps["files"]["enter"], "open {file} {line}");
    assert_eq!(
        config.binding_errors.len(),
        1,
        "{:?}",
        config.binding_errors
    );
    assert!(config.binding_errors[0].contains("empty"));
}

/// What can't be read of an app in git config is said, and the rest is read.
#[test]
fn what_is_wrong_in_an_apps_section_is_said() {
    let errors = |gitconfig: &str| {
        crate::config::configured("", gitconfig)
            .binding_errors
            .join("\n")
    };
    let app = |line: &str| {
        errors(&format!(
            "[delta \"app.notes\"]\n    pipeline = notes\n    {line}\n"
        ))
    };
    assert_eq!(app("items = json"), "");
    for (line, said) in [
        ("enter = open {path}", "key = enter open {path}"),
        ("previw = file {file}", "previw"),
        ("key = enter", "'enter'"),
        ("key", "key"),
    ] {
        let wrong = app(line);
        assert!(
            wrong.contains("app notes") && wrong.contains(said),
            "{line}: {wrong}"
        );
    }
    let old = errors("[delta]\n    app = notes pipeline notes\n");
    assert!(old.contains("[delta \"app.<name>\"]"), "{old}");
}

/// The section of an app is not a feature, to offer or to turn on.
#[test]
fn an_apps_section_is_not_a_feature() {
    let dir = temp_dir::TempDir::new().unwrap();
    let path = dir.path().join("gitconfig");
    fs::write(
        &path,
        "[delta \"app.notes\"]\n    pipeline = notes\n[delta \"mine\"]\n    navigate = true\n",
    )
    .unwrap();
    let git_config = git2::Config::open(&path).unwrap();
    assert_eq!(
        crate::diff_renderer::offered_features(&["*".to_owned()], &git_config).unwrap(),
        ["mine"]
    );
}

/// Items listed by `items.jsonl`, each opening its `path`.
fn listed_by_a_file(ctx: &mut TestContext, items: &[&str], preview: Option<&str>) -> App {
    fs::write(ctx.dir.join("items.jsonl"), items.join("\n") + "\n").unwrap();
    let mut parts = vec![
        ("pipeline", "cat items.jsonl"),
        ("items", "json"),
        ("enter", "open {path}"),
    ];
    if let Some(preview) = preview {
        parts.push(("preview", preview));
    }
    init_with_app(ctx, &parts)
}

/// An item whose display row changes keeps the cursor across a rerun, by its id.
#[test]
fn the_cursor_stays_on_its_item_by_its_id_when_the_source_runs_again() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("a.txt"), "a\n").unwrap();
    fs::write(ctx.dir.join("b.txt"), "b\n").unwrap();
    let mut app = listed_by_a_file(
        &mut ctx,
        &[
            r#"{"display": "A, edited 1 minute ago", "id": "a", "path": "a.txt"}"#,
            r#"{"display": "B, edited 1 minute ago", "id": "b", "path": "b.txt"}"#,
        ],
        None,
    );
    open(&mut ctx, &mut app, 2);
    ctx.update(&mut app, keys("<down><enter>"));
    assert!(!ctx.shows_pipeline_app(), "{}", ctx.redact_buffer());

    fs::write(
        ctx.dir.join("items.jsonl"),
        [
            r#"{"display": "C, edited now", "id": "c", "path": "c.txt"}"#,
            r#"{"display": "A, edited 2 minutes ago", "id": "a", "path": "a.txt"}"#,
            r#"{"display": "B, edited 2 minutes ago", "id": "b", "path": "b.txt"}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    ctx.update(&mut app, keys("<left>"));

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.items().len() == 3);
    assert_eq!(pipeline_app.selected().unwrap(), "B, edited 2 minutes ago");
}

/// What an action did may have changed what the item's preview shows, and nothing else's.
#[test]
fn returning_runs_the_preview_of_the_item_acted_on_again_and_no_other() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("a.txt"), "a\n").unwrap();
    fs::write(ctx.dir.join("b.txt"), "b\n").unwrap();
    let mut app = listed_by_a_file(
        &mut ctx,
        &[
            r#"{"display": "A", "id": "a", "path": "a.txt"}"#,
            r#"{"display": "B", "id": "b", "path": "b.txt"}"#,
        ],
        Some("rows echo {id} >> previewed.txt; echo preview of {id}: $(cat {path})"),
    );
    open(&mut ctx, &mut app, 2);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("preview of a: a")
    });
    ctx.update(&mut app, keys("<down>"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("preview of b: b")
    });
    ctx.update(&mut app, keys("<enter>"));

    fs::write(ctx.dir.join("b.txt"), "b, edited\n").unwrap();
    ctx.update(&mut app, keys("<left>"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app
            .preview_text()
            .contains("preview of b: b, edited")
    });
    ctx.update(&mut app, keys("<up>"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("preview of a: a")
    });
    settle(&mut ctx, &mut app);

    assert_eq!(lines_of(&ctx, "previewed.txt"), ["a", "b", "b"]);
}

/// Every app in the default config, and an app defined as files is, each opened by its own key.
fn every_app(ctx: &mut TestContext) -> Vec<(String, char)> {
    let mut apps: Vec<String> = ctx.config().general.apps.keys().cloned().collect();
    let files = ctx.config().general.apps["files"].clone();
    ctx.config().general.apps.insert("filez".to_owned(), files);
    apps.push("filez".to_owned());
    apps.into_iter()
        .zip(['1', '2', '3', '4', '5', '6', '7', '8', '9'])
        .map(|(name, key)| {
            ctx.config()
                .general
                .diff_renderer
                .feature_keys
                .insert(name.clone(), key.into());
            (name, key)
        })
        .collect()
}

/// An app of [`every_app`]: its name, its key, a repository with `zz-a.txt` and `zz-b.txt`, and
/// a [`Held`] of the repository's own.
struct EachApp {
    name: String,
    key: String,
    ctx: TestContext,
    app: App,
    held: Held,
}

/// For each of [`every_app`], the app with its source replaced by what `source` makes of the
/// held command, listing lines, and right opening the line's file.
fn each_app(test: &str, source: impl Fn(&Held) -> String) -> Vec<EachApp> {
    let names = every_app(&mut TestContext::setup_clone(&format!("{test}-names")));
    names
        .into_iter()
        .map(|(name, key)| {
            let mut ctx = TestContext::setup_clone(&format!("{test}-{name}"));
            fs::write(ctx.dir.join("zz-a.txt"), "a\n").unwrap();
            fs::write(ctx.dir.join("zz-b.txt"), "b\n").unwrap();
            every_app(&mut ctx);
            let held = Held::new(&ctx.dir.parent().unwrap().join("held-source"));
            let source = source(&held);
            let parts = ctx.config().general.apps.get_mut(&name).unwrap();
            parts.insert("pipeline".to_owned(), source);
            // What is tested is the pipeline app, whatever its app lists and does with an item: the
            // app's items and targets have tests of their own.
            parts.insert("items".to_owned(), "rows".to_owned());
            parts.remove("query");
            parts.insert("enter".to_owned(), "open {text}".to_owned());
            let app = ctx.init_app();
            EachApp {
                name,
                key: key.to_string(),
                ctx,
                app,
                held,
            }
        })
        .collect()
}

#[test]
fn no_app_waits_for_its_source_to_finish() {
    for EachApp {
        name,
        key,
        mut ctx,
        mut app,
        held,
    } in each_app(function_name!(), |held| {
        held.print_first("zz-a.txt\nzz-b.txt\n");
        shell_words::join(held.command(&["true"]))
    }) {
        let started = Instant::now();
        ctx.update(&mut app, keys(&key));
        assert!(started.elapsed() < Duration::from_secs(5), "{name} waited");
        let pipeline_app =
            ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.items().len() == 2);
        assert_eq!(pipeline_app.items(), ["zz-a.txt", "zz-b.txt"], "{name}");

        let started = Instant::now();
        ctx.update(&mut app, keys("b"));
        assert!(started.elapsed() < Duration::from_secs(5), "{name} waited");
        assert_eq!(ctx.pipeline_app().items(), ["zz-b.txt"], "{name}");
        assert!(held.runs().iter().all(|run| !run.finished), "{name}");
    }
}

/// Each app's source is run again as the word in place of its query changes, and what a run that
/// was superseded prints never shows.
#[test]
fn no_app_shows_what_a_superseded_run_of_its_source_printed() {
    for EachApp {
        name,
        key,
        mut ctx,
        mut app,
        held,
    } in each_app(function_name!(), |held| {
        shell_words::join(held.command(&["echo"])) + " {query}"
    }) {
        ctx.update(&mut app, keys(&key));
        ctx.update(&mut app, keys("first"));
        wait_for_runs(&mut ctx, &mut app, &held, 1);

        ctx.update(
            &mut app,
            keys(&format!("{}second", "<backspace>".repeat(5))),
        );
        wait_for_runs(&mut ctx, &mut app, &held, 2);
        held.release_run(&held.runs()[1]);
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.items() == ["second"]);
        held.release_run(&held.runs()[0]);
        settle(&mut ctx, &mut app);

        for frame in ctx.frames() {
            if let Some(pipeline_app) = PipelineAppFrame::parse(frame) {
                assert!(
                    !pipeline_app.items().contains(&"first".to_owned()),
                    "{name}: {frame}"
                );
            }
        }
    }
}

/// Coming back to each app draws it at once as it was, then runs its source again, keeping the
/// cursor on its item.
#[test]
fn every_app_returned_to_is_drawn_as_it_was_and_lists_again() {
    for EachApp {
        name,
        key,
        mut ctx,
        mut app,
        held,
    } in each_app(function_name!(), |held| {
        held.release();
        shell_words::join(held.command(&["sh", "-c", "ls zz-*"]))
    }) {
        ctx.update(&mut app, keys(&key));
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.items().len() == 2);
        ctx.update(&mut app, keys("<down><enter>"));
        assert!(!ctx.shows_pipeline_app(), "{name}: {}", ctx.redact_buffer());

        held.hold();
        fs::write(ctx.dir.join("zz-0.txt"), "0\n").unwrap();
        let runs = held.runs().len();
        let drawn = ctx.frames().len();
        ctx.update(&mut app, keys("<left>"));

        let back = PipelineAppFrame::parse(&ctx.frames()[drawn]).unwrap();
        assert_eq!(back.items(), ["zz-a.txt", "zz-b.txt"], "{name}");
        // The cursor's row is told by the pipeline app's state, not by the frame, so it is checked
        // while the run is held, as the list is still what that frame showed.
        let now = ctx.pipeline_app();
        assert_eq!(now.items(), back.items(), "{name}");
        assert_eq!(now.selected().unwrap(), "zz-b.txt", "{name}");
        wait_for_runs(&mut ctx, &mut app, &held, runs + 1);
        held.release();
        let pipeline_app =
            ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.items().len() == 3);
        assert_eq!(pipeline_app.selected().unwrap(), "zz-b.txt", "{name}");
    }
}

/// A query of nothing has nothing to search for: `rg ''` would list every line.
#[test]
fn a_source_is_not_run_while_its_query_is_empty() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-source"));
    held.release();
    let source = shell_words::join(held.command(&["echo"])) + " found {query}";
    let mut app = init_with_app(&mut ctx, &[("pipeline", &source)]);
    ctx.update(&mut app, keys(&KEY.to_string()));
    settle(&mut ctx, &mut app);
    assert_eq!(held.runs().len(), 0);
    assert_eq!(ctx.pipeline_app().items(), Vec::<String>::new());

    ctx.update(&mut app, keys("x"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.items().len() == 1);
    assert_eq!(pipeline_app.items(), ["found x"]);

    ctx.update(&mut app, keys("<backspace>"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.items().is_empty());
    assert_eq!(pipeline_app.matched(), 0);
    assert_eq!(held.runs().len(), 1);
}

/// Each row of a command's preview takes a row, blank ones too, so that the pipeline app stays at
/// the bottom of the screen.
#[test]
fn blank_rows_in_a_preview_keep_the_pipeline_app_at_the_bottom() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&["one"])),
            ("preview", r"rows printf 'top\n\n\nbottom\n'"),
        ],
    );
    open(&mut ctx, &mut app, 1);

    let pipeline_app = ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("bottom")
    });

    assert_eq!(
        pipeline_app.state().line,
        "printf '%s\\n' one | delta filter "
    );
    assert_eq!(pipeline_app.preview[..4], ["top", "", "", "bottom"]);
}

/// delta tui started as `delta tui <args>` in `dir`.
fn command_line_in(dir: &std::path::Path, args: &[&str]) -> crate::cli::Args {
    let args = crate::cli::try_parse_with(
        <crate::cli::Args as clap::CommandFactory>::command(),
        std::iter::once("gitu").chain(args.iter().copied()),
    )
    .unwrap();
    crate::cli::Args {
        dir: Some(dir.to_path_buf()),
        ..args
    }
}

/// `delta tui --app <name>` opens that app alone, and closing it quits.
#[test]
fn the_app_given_on_the_command_line_opens_alone() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("zz-a.txt"), "a\n").unwrap();
    let args = command_line_in(&ctx.dir.clone(), &["--app", "files"]);
    let dir = ctx.dir.clone();
    let mut app = ctx.init_app_with_args(dir, args);

    ctx.update(&mut app, keys("zz-a"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(pipeline_app.state().name, "files");
    assert_eq!(app.state.screens.len(), 1);
    ctx.update(&mut app, keys("<esc>"));
    assert!(app.state.quit);
}

/// Opened from the command line in a directory of a repository, search searches the
/// repository, as `,` does.
#[test]
fn search_given_on_the_command_line_searches_the_repository() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("zz-a.txt"), "zzneedle\n").unwrap();
    let sub = ctx.dir.join("sub");
    fs::create_dir_all(&sub).unwrap();
    let args = command_line_in(&sub, &["--app", "search"]);
    let dir = ctx.dir.clone();
    let mut app = ctx.init_app_with_args(dir, args);

    ctx.update(&mut app, keys("zzneedle"));

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert!(
        pipeline_app.items()[0].contains("zz-a.txt"),
        "{pipeline_app:#?}"
    );
}

/// Outside a git repository, an app given on the command line lists what is in the directory
/// it was given in.
#[test]
fn an_app_given_outside_a_repository_lists_where_it_was_given() {
    if !super::helpers::pipeline_app::files_lists_outside_a_repository() {
        return;
    }
    let mut ctx = setup_clone!();
    let outside = temp_dir::TempDir::new().unwrap();
    fs::write(outside.path().join("zz-notes.txt"), "zzneedle\n").unwrap();
    let args = command_line_in(outside.path(), &["--app", "files"]);
    let mut app = ctx.init_app_without_repo(args);

    ctx.update(&mut app, keys("zz-notes"));

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert!(
        pipeline_app.items()[0].contains("zz-notes.txt"),
        "{pipeline_app:#?}"
    );
}

/// An app that does not exist is an error on startup.
#[test]
fn an_app_given_that_does_not_exist_is_an_error() {
    let mut ctx = setup_clone!();
    let args = command_line_in(&ctx.dir.clone(), &["--app", "nonesuch"]);
    let dir = ctx.dir.clone();

    let Err(error) = ctx.try_init_app_with_args(dir, args) else {
        panic!("started");
    };
    assert_eq!(
        error.to_string(),
        "There is no pipeline app called nonesuch"
    );
}

/// The input row, without its margin.
fn input_row(ctx: &TestContext) -> String {
    ctx.pipeline_app().input.trim().to_owned()
}

/// An app's query is in its line between quotes, so that it is there to see and to type in with
/// nothing in it, and the text cursor starts there.
#[test]
fn the_querys_word_is_between_quotes_and_typed_in_first() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(&mut ctx, &[("pipeline", "echo zz {query}")]);
    ctx.update(&mut app, keys(&KEY.to_string()));
    assert_eq!(input_row(&ctx), "echo zz '' | delta filter");

    ctx.update(&mut app, keys("ab"));
    assert_eq!(input_row(&ctx), "echo zz 'ab' | delta filter");
}

/// What follows what is typed stays where it is as the text cursor moves: at the end of the
/// text, the cursor is on the space after it rather than in a column of its own.
#[test]
fn what_follows_the_text_does_not_move_with_the_cursor() {
    let mut ctx = setup_clone!();
    let mut app = init_with_app(&mut ctx, &[("pipeline", "echo zz {query}")]);
    ctx.update(&mut app, keys(&KEY.to_string()));
    ctx.update(&mut app, keys("foo"));

    let at_end = input_row(&ctx);
    ctx.update(&mut app, keys("<left>"));
    let inside = input_row(&ctx);

    let column = |row: &str| row.chars().position(|c| c == '|');
    assert_eq!(column(&at_end), column(&inside), "{at_end}\n{inside}");
}

/// A preview slow to arrive, as one asking a remote service is, shows a spinner and its command
/// in place of the previous item's preview, which is not the selected item's.
#[test]
fn a_slow_preview_shows_a_spinner_and_its_command_until_it_arrives() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-preview"));
    let preview = format!(
        "rows {} preview of {{text}}",
        shell_words::join(held.command(&["echo"]))
    );
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&["one", "two"])),
            ("preview", &preview),
        ],
    );
    held.release();
    open(&mut ctx, &mut app, 2);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview.first().map(|row| row.trim()) == Some("preview of one")
    });

    held.hold();
    ctx.update(&mut app, keys("<down>"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    std::thread::sleep(Duration::from_millis(300));
    settle(&mut ctx, &mut app);

    let pipeline_app = ctx.pipeline_app();
    let first = pipeline_app
        .preview
        .first()
        .map(|row| row.trim())
        .unwrap_or("");
    let spinner = first.chars().next().unwrap_or(' ');
    assert!(('\u{2800}'..='\u{28ff}').contains(&spinner), "{first:?}");
    // The command, cut to the terminal's width as every preview row is.
    let command = shell_words::join(held.command(&["echo"])) + " preview of two";
    let shown = first[spinner.len_utf8()..].trim();
    assert!(shown.len() > 20 && command.starts_with(shown), "{first:?}");
    assert!(
        !pipeline_app.preview_text().contains("preview of one"),
        "{first:?}"
    );

    held.release();
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview.first().map(|row| row.trim()) == Some("preview of two")
    });
}

/// Moving from an item whose preview is slow to one whose preview is cached shows the cached one
/// at once.
#[test]
fn moving_from_a_slow_preview_to_a_cached_one_shows_the_cached_one() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-preview"));
    let preview = format!(
        "rows {} preview of {{text}}",
        shell_words::join(held.command(&["echo"]))
    );
    let mut app = init_with_app(
        &mut ctx,
        &[
            ("pipeline", &printing(&["one", "two"])),
            ("preview", &preview),
        ],
    );
    held.release();
    open(&mut ctx, &mut app, 2);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview.first().map(|row| row.trim()) == Some("preview of one")
    });
    held.hold();
    ctx.update(&mut app, keys("<down>"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    std::thread::sleep(Duration::from_millis(300));
    settle(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<up>"));
    settle(&mut ctx, &mut app);

    let pipeline_app = ctx.pipeline_app();
    assert_eq!(
        pipeline_app.preview.first().map(|row| row.trim()),
        Some("preview of one"),
        "{}",
        pipeline_app.preview_text()
    );
}

/// An app that chooses, and what it lists with an empty query, `empty-query` being `run`.
fn choosing_app(ctx: &mut TestContext) {
    let script = "printf '{\"display\":\"%s first\",\"id\":\"one\"}\\n{\"display\":\"%s second\",\"id\":\"two\"}\\n' \"$1\" \"$1\"";
    fs::write(ctx.dir.join(".git/list.sh"), script).unwrap();
    ctx.config().general.apps.insert(
        "things".to_owned(),
        [
            ("pipeline", "sh .git/list.sh {query}"),
            ("items", "json"),
            ("empty-query", "run"),
            ("enter", "choose {id} of-things"),
            ("alt+n", "choose new"),
        ]
        .map(|(part, value)| (part.to_owned(), value.to_owned()))
        .into(),
    );
}

fn choosing_app_alone(ctx: &mut TestContext) -> App {
    let dir = ctx.dir.clone();
    let args = command_line_in(&dir, &["--app", "things"]);
    ctx.init_app_with_args(dir, args)
}

/// A key that chooses, in an app opened alone, quits with what it chose, for delta tui to print.
#[test]
fn an_app_opened_alone_quits_with_what_is_chosen() {
    let mut ctx = setup_clone!();
    choosing_app(&mut ctx);
    let mut app = choosing_app_alone(&mut ctx);
    ctx.wait_for(&mut app, |screen| screen.contains("second"));

    ctx.update(&mut app, keys("<down><enter>"));

    assert!(app.state.quit);
    assert_eq!(app.state.chosen.as_deref(), Some("two of-things"));
}

/// A value with no field in it is chosen whatever is listed.
#[test]
fn a_value_that_is_the_same_for_every_item_can_be_chosen() {
    let mut ctx = setup_clone!();
    choosing_app(&mut ctx);
    let mut app = choosing_app_alone(&mut ctx);

    ctx.update(&mut app, keys("<alt+n>"));

    assert_eq!(app.state.chosen.as_deref(), Some("new"));
}

#[test]
fn an_app_closed_without_choosing_chooses_nothing() {
    let mut ctx = setup_clone!();
    choosing_app(&mut ctx);
    let mut app = choosing_app_alone(&mut ctx);

    ctx.update(&mut app, keys("<esc>"));

    assert!(app.state.quit);
    assert_eq!(app.state.chosen, None);
}

/// With `empty-query run`, what is typed replaces an empty word in quotes, so that it is one word
/// however many are typed.
#[test]
fn an_app_can_run_with_an_empty_query() {
    let mut ctx = setup_clone!();
    choosing_app(&mut ctx);
    let mut app = choosing_app_alone(&mut ctx);
    ctx.wait_for(&mut app, |screen| screen.contains(" second"));

    ctx.update(&mut app, keys("two words"));

    ctx.wait_for(&mut app, |screen| screen.contains("two words second"));
}

/// Within delta tui, nothing is waiting for a choice.
#[test]
fn choosing_in_an_app_opened_over_a_screen_says_what_it_is_for() {
    let mut ctx = setup_clone!();
    choosing_app(&mut ctx);
    ctx.config().general.diff_renderer.feature_keys.insert(
        "things".to_owned(),
        crate::feature_key::FeatureKey {
            modifiers: crossterm::event::KeyModifiers::CONTROL,
            code: crossterm::event::KeyCode::Char('g'),
        },
    );
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys("<ctrl+g>"));
    ctx.wait_for(&mut app, |screen| screen.contains("second"));

    ctx.update(&mut app, keys("<enter>"));

    let screen = ctx.redact_buffer();
    assert!(screen.contains("delta tui --app things"), "{screen}");
    assert!(!app.state.quit);
}
