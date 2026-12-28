use std::rc::Rc;
use std::sync::Arc;

use criterion::{Criterion, criterion_group, criterion_main};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
use delta_tui::app::App;
use delta_tui::cli::Args;
use delta_tui::config;
use delta_tui::term::{TermBackend, TestBuffer};
use git2::Repository;

/// How many paths the files finder lists.
const PATHS: usize = 100_000;

fn key(code: KeyCode) -> Option<Event> {
    Some(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)))
}

fn screen(term: &TermBackend) -> String {
    let TermBackend::Test { buffer, .. } = term else {
        unreachable!();
    };
    buffer
        .cells
        .iter()
        .map(|cell| cell.symbol.as_str())
        .collect()
}

/// Updates `app` until the screen contains `text`.
fn wait_for(app: &mut App, term: &mut TermBackend, text: &str) {
    while !screen(term).contains(text) {
        app.update(term, None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Times a key typed into the files finder over 100k paths, and the key that takes it back: the
/// list filtered again, and the finder drawn, for each.
fn bench_filter(c: &mut Criterion) {
    let size = (120, 40);
    let mut term = TermBackend::Test {
        buffer: TestBuffer::new(size.0, size.1),
        events: vec![],
    };
    let args = Args {
        app: Some("files".into()),
        ..Default::default()
    };
    let mut config = config::init_config(args.config.clone()).unwrap();
    // A finder listing rows needs the command `delta tui` sets to draw grep rows, though it never
    // runs it for paths.
    config.general.diff_renderer.grep_command = vec![
        "delta".into(),
        "--paging=never".into(),
        "--grep-output-type=classic".into(),
    ];
    config.general.apps.get_mut("files").unwrap().insert("source".to_owned(), format!(
        "awk 'BEGIN {{ for (i = 0; i < {PATHS}; i++) printf \"src/dir%d/file%d.rs\\n\", i % 100, i }}'"
    ));
    let repo = Rc::new(Repository::open_from_env().unwrap());
    let mut app = App::create(Some(repo), size, &args, Arc::new(config), false, None).unwrap();

    // The finder shows no count: the last path, alone matching its digits, is listed once every
    // path has been read.
    let last = format!("file{}", PATHS - 1);
    for c in last.chars() {
        app.update(&mut term, key(KeyCode::Char(c))).unwrap();
    }
    wait_for(&mut app, &mut term, &format!("{last}.rs"));
    for _ in last.chars() {
        app.update(&mut term, key(KeyCode::Backspace)).unwrap();
    }
    wait_for(&mut app, &mut term, "src/dir0/file0.rs");

    c.bench_function("finder/filter-100k", |b| {
        b.iter(|| {
            app.update(&mut term, key(KeyCode::Char('7'))).unwrap();
            app.update(&mut term, key(KeyCode::Backspace)).unwrap();
        });
    });
}

criterion_group!(benches, bench_filter);
criterion_main!(benches);
