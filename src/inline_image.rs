//! A markdown file's images, drawn as sixel graphics in the file view, under the line that links
//! to them alone (`![alt](path)`), in blank rows made for them. The line itself is drawn blank.
//!
//! The screen is text, redrawn whole on each frame, which writes over the image's cells; so each
//! frame draws each image again after the text, cut to the rows of it that are on screen.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Mutex;
use std::time::SystemTime;

use crate::items::{Item, RenderedRow};

/// The size of a cell in pixels, as the terminal last reported it. It is global, as the rows an
/// image takes are worked out where the terminal isn't at hand. A test terminal sets
/// [`TEST_CELL`] for every test, so tests can't use different sizes.
static CELL_PIXELS: Mutex<Option<(u16, u16)>> = Mutex::new(None);

/// The size of a test terminal's cells in pixels.
pub(crate) const TEST_CELL: (u16, u16) = (10, 20);

/// Record the size of the terminal's cells in pixels, from its size in cells and in pixels.
/// A terminal that doesn't report its size in pixels says 0.
pub(crate) fn set_cell_pixels(cells: (u16, u16), pixels: (u16, u16)) {
    let cell = (cells.0 > 0 && cells.1 > 0 && pixels.0 > 0 && pixels.1 > 0)
        .then(|| (pixels.0 / cells.0, pixels.1 / cells.1))
        .filter(|&(w, h)| w > 0 && h > 0);
    *CELL_PIXELS.lock().unwrap_or_else(|e| e.into_inner()) = cell;
}

fn cell_pixels() -> Option<(u16, u16)> {
    *CELL_PIXELS.lock().unwrap_or_else(|e| e.into_inner())
}

mod sixel;

/// An image decoded and scaled to the cells it is drawn in.
pub(crate) struct Image {
    /// The file it was read from.
    path: PathBuf,
    pixels: sixel::Indexed,
    /// The height of a cell in pixels, when the image was scaled.
    cell_height: usize,
    /// How many rows of cells it takes.
    pub(crate) rows: u16,
}

impl std::fmt::Debug for Image {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Image").field("rows", &self.rows).finish()
    }
}

impl Image {
    /// The sixel drawing `rows` of the image's rows of cells, from `first_row`.
    pub(crate) fn sixel(&self, first_row: u16, rows: u16) -> String {
        let top = usize::from(first_row) * self.cell_height;
        self.pixels
            .sixel(top, top + usize::from(rows) * self.cell_height)
    }
}

/// One row of cells of an image, on a row of the screen made for it.
#[derive(Clone, Debug)]
pub(crate) struct ImageRow {
    pub(crate) image: Rc<Image>,
    pub(crate) row: u16,
    /// The column of its row it is drawn from.
    pub(crate) column: u16,
}

/// The path of the image `line` links to, if it is a markdown image alone on its line, linking to
/// a local file: `![alt](path)`, where the path may be URL-encoded.
fn image_link(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("![")?;
    let (_alt, rest) = rest.split_once("](")?;
    let target = rest.strip_suffix(')')?;
    // A title may follow the path: `![alt](path "title")`.
    let path = target.split_whitespace().next()?;
    if path.contains("://") || path.starts_with("data:") {
        return None;
    }
    Some(percent_decoded(path))
}

fn percent_decoded(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && let Some(byte) = s
                .get(i + 1..i + 3)
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

type CacheKey = (PathBuf, Option<SystemTime>, (u16, u16), u16, u16, bool);

thread_local! {
    /// Images decoded, as the rows are built again and again: as they arrive, on each refresh,
    /// and on each resize.
    static IMAGES: RefCell<HashMap<CacheKey, Rc<Image>>> = RefCell::new(HashMap::new());
}

/// The image at `path`, scaled to fit `cols` by `rows` cells of `cell` pixels: only ever down,
/// unless `upscale`.
fn load(
    path: &Path,
    cell: (u16, u16),
    cols: u16,
    rows: u16,
    upscale: bool,
) -> Result<Rc<Image>, String> {
    let modified = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map_err(|e| e.to_string())?;
    let key = (path.to_owned(), Some(modified), cell, cols, rows, upscale);
    if let Some(image) = IMAGES.with(|images| images.borrow().get(&key).cloned()) {
        return Ok(image);
    }
    let decoded = image::open(path).map_err(|e| e.to_string())?.to_rgba8();
    let (cell_w, cell_h) = (u32::from(cell.0), u32::from(cell.1));
    let (max_w, max_h) = (u32::from(cols) * cell_w, u32::from(rows) * cell_h);
    let (w, h) = (decoded.width(), decoded.height());
    if w == 0 || h == 0 {
        return Err("the image is empty".to_owned());
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    let scale = if upscale { scale } else { scale.min(1.0) };
    let pixels = if scale != 1.0 {
        let (w, h) = (
            ((w as f64 * scale) as u32).max(1),
            ((h as f64 * scale) as u32).max(1),
        );
        image::imageops::resize(&decoded, w, h, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    let image = Rc::new(Image {
        path: path.to_owned(),
        rows: pixels.height().div_ceil(cell_h) as u16,
        cell_height: cell_h as usize,
        pixels: sixel::Indexed::new(&pixels),
    });
    IMAGES.with(|images| {
        let mut images = images.borrow_mut();
        // Old sizes pile up as the terminal is resized.
        if images.len() > 64 {
            images.clear();
        }
        images.insert(key, Rc::clone(&image));
    });
    Ok(image)
}

/// Where an image comes from: a file linked alone on its line, or a fenced code block that a
/// command in `image_commands` turns into an image file.
enum Source {
    Link(String),
    Block { command: String, code: String },
}

/// The lines of the markdown in a file's patch, `text`, a context line each: without the space
/// before each.
fn patch_lines(text: &str) -> Vec<&str> {
    text.lines()
        .map(|line| line.strip_prefix(' ').unwrap_or_default())
        .collect()
}

/// The fenced code blocks in the markdown `lines` whose language has a command in
/// `image_commands`: each block's fence lines, its command and its text.
fn blocks(
    lines: &[&str],
    commands: &std::collections::BTreeMap<String, String>,
) -> Vec<(usize, usize, Source)> {
    let mut blocks = vec![];
    let mut i = 0;
    while i < lines.len() {
        if let Some(info) = lines[i].trim_start().strip_prefix("```")
            && let Some(close) = (i + 1..lines.len()).find(|&j| {
                let l = lines[j].trim();
                l.starts_with("```") && l.trim_start_matches('`').is_empty()
            })
        {
            if let Some(command) = info
                .split_whitespace()
                .next()
                .and_then(|lang| commands.get(lang))
            {
                let code = lines[i + 1..close].join("\n");
                blocks.push((
                    i,
                    close,
                    Source::Block {
                        command: command.clone(),
                        code: code + "\n",
                    },
                ));
            }
            i = close;
        }
        i += 1;
    }
    blocks
}

/// The images in the markdown `lines`, each with the first and last line it takes the place of:
/// the files linked alone on their lines, and the code blocks drawn as images (see [`shown`]).
fn sources(lines: &[&str], config: &crate::config::Config) -> Vec<(usize, usize, Source)> {
    let mut sources: Vec<_> = lines
        .iter()
        .enumerate()
        .filter_map(|(i, line)| Some((i, i, Source::Link(image_link(line)?))))
        .collect();
    sources.extend(
        blocks(lines, &config.general.image_commands)
            .into_iter()
            .filter(|(_, _, source)| {
                let Source::Block { command, code } = source else {
                    return false;
                };
                shown(command, code)
            }),
    );
    sources.sort_by_key(|(first, ..)| *first);
    sources
}

/// Draw the code block in the markdown in a file's patch, `text`, that line `line_i` is in as an
/// image, or, if it is drawn as one, as code again. The image is made when the rows are next
/// built.
pub(crate) fn toggle_block(
    text: &str,
    line_i: usize,
    config: &crate::config::Config,
) -> Result<(), String> {
    let lines = patch_lines(text);
    let block = blocks(&lines, &config.general.image_commands)
        .into_iter()
        .filter(|(first, last, _)| (*first..=*last).contains(&line_i))
        .collect();
    toggle(
        block,
        config,
        "Not in a code block whose language has an image-command",
    )
}

/// Draw the code blocks in the markdown `text` as images, or, if they are all drawn as images,
/// as code again.
pub(crate) fn toggle_blocks(text: &str, config: &crate::config::Config) -> Result<(), String> {
    let lines: Vec<&str> = text.lines().collect();
    let blocks = blocks(&lines, &config.general.image_commands);
    toggle(
        blocks,
        config,
        "No code block whose language has an image-command",
    )
}

/// Draw `blocks` as images, or, if they are all drawn as images, as code again; or if there are
/// none, say `none`.
fn toggle(
    blocks: Vec<(usize, usize, Source)>,
    config: &crate::config::Config,
    none: &str,
) -> Result<(), String> {
    if config.general.inline_images != crate::config::InlineImages::Sixel {
        return Err("Drawing a code block as an image needs inline-images = sixel".to_owned());
    }
    let keys: Vec<BlockKey> = blocks
        .into_iter()
        .filter_map(|(_, _, source)| match source {
            Source::Block { command, code } => Some((command, code)),
            Source::Link(_) => None,
        })
        .collect();
    if keys.is_empty() {
        return Err(none.to_owned());
    }
    let show = !keys.iter().all(|(command, code)| shown(command, code));
    for key in keys {
        if show {
            // A command that failed is run again.
            MADE.with(|made| {
                let mut made = made.borrow_mut();
                if made.get(&key).is_some_and(|m| m.is_err()) {
                    made.remove(&key);
                }
            });
        }
        SHOWN.with(|shown| shown.borrow_mut().insert(key, show));
    }
    Ok(())
}

/// Whether the code block `code`, with image command `command`, is drawn as an image: as `I`
/// last set it, or else if its image is in the cache.
fn shown(command: &str, code: &str) -> bool {
    let key = (command.to_owned(), code.to_owned());
    SHOWN
        .with(|shown| shown.borrow().get(&key).copied())
        .unwrap_or_else(|| cache_dir().is_ok_and(|cache| in_cache(&cache, command, code).is_some()))
}

thread_local! {
    /// The heights in rows that `+` and `-` gave images, by file. An image with a height here is
    /// scaled up as well as down to fit it.
    static HEIGHTS: RefCell<HashMap<PathBuf, u16>> = RefCell::new(HashMap::new());
    /// The code blocks, by command and text, whose image commands are running.
    static MAKING: RefCell<std::collections::HashSet<(String, String)>> =
        RefCell::new(std::collections::HashSet::new());
    /// Whether `I` asked to draw each code block, by command and text, as an image or as code.
    static SHOWN: RefCell<HashMap<(String, String), bool>> = RefCell::new(HashMap::new());
    /// The image files that image commands made, by command and code block, as running them
    /// again on each rebuild of the rows would be slow.
    static MADE: RefCell<HashMap<(String, String), Result<PathBuf, String>>> =
        RefCell::new(HashMap::new());
}

/// The image drawn below the line under the cursor of `screen`, which is blank for it.
pub(crate) fn under_cursor(screen: &crate::screen::Screen) -> Option<Rc<Image>> {
    let row = screen.items().get(screen.cursor + 1)?.image.as_ref()?;
    (row.row == 0).then(|| Rc::clone(&row.image))
}

/// Draw `image` larger, or smaller, from when the rows are next built.
/// The height of an image in the cache is kept in its file's name, so it is kept as long as the
/// image is; that of any other image, for the session.
pub(crate) fn resize(image: &Image, larger: bool) -> Result<(), String> {
    let rows = resized(image.rows, larger);
    if !in_cache_dir(&image.path) {
        HEIGHTS.with(|heights| heights.borrow_mut().insert(image.path.clone(), rows));
        return Ok(());
    }
    let renamed = with_height(&image.path, rows);
    std::fs::rename(&image.path, &renamed).map_err(|e| format!("{}: {e}", image.path.display()))?;
    MADE.with(|made| {
        for made in made.borrow_mut().values_mut() {
            if made.as_ref().is_ok_and(|path| *path == image.path) {
                *made = Ok(renamed.clone());
            }
        }
    });
    Ok(())
}

fn in_cache_dir(path: &Path) -> bool {
    cache_dir().is_ok_and(|cache| path.parent() == Some(cache.as_path()))
}

/// The parts of the name of an image in the cache, `<hash>[.h<rows>][.<ext>]`: its hash, the
/// height `+` and `-` gave it, and its extension.
fn cached_name(name: &str) -> (&str, Option<u16>, Option<&str>) {
    let (hash, rest) = name.split_once('.').unwrap_or((name, ""));
    let (height, ext) = rest.split_once('.').unwrap_or((rest, ""));
    match height
        .strip_prefix('h')
        .filter(|rows| !rows.is_empty() && rows.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|rows| rows.parse().ok())
    {
        Some(rows) => (hash, Some(rows), Some(ext).filter(|e| !e.is_empty())),
        None => (hash, None, Some(rest).filter(|r| !r.is_empty())),
    }
}

/// The path of the image in the cache at `path`, named for a height of `rows`.
fn with_height(path: &Path, rows: u16) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .unwrap_or_default();
    let (hash, _, ext) = cached_name(&name);
    path.with_file_name(match ext {
        Some(ext) => format!("{hash}.h{rows}.{ext}"),
        None => format!("{hash}.h{rows}"),
    })
}

/// The height in rows a step larger, or smaller, than `rows`.
fn resized(rows: u16, larger: bool) -> u16 {
    let step = (rows / 4).max(1);
    if larger {
        rows.saturating_add(step)
    } else {
        rows.saturating_sub(step).max(1)
    }
}

/// The image at `path`, at the height `+` and `-` gave it, or else no taller than `rows`.
fn load_sized(path: &Path, cell: (u16, u16), cols: u16, rows: u16) -> Result<Rc<Image>, String> {
    let height = HEIGHTS
        .with(|heights| heights.borrow().get(path).copied())
        .or_else(|| {
            in_cache_dir(path)
                .then(|| cached_name(&path.file_name()?.to_string_lossy()).1)
                .flatten()
        });
    match height {
        Some(height) => load(path, cell, cols, height, true),
        None => load(path, cell, cols, rows, false),
    }
}

/// The path of the image file that `command`, run in `dir` with `code` on stdin, prints: from
/// this session, or from the cache, or else `None` while the command runs on a thread of its own.
/// [`take_made`] says when it has finished.
fn made_image(command: &str, code: &str, dir: &Path) -> Option<Result<PathBuf, String>> {
    let key = (command.to_owned(), code.to_owned());
    if let Some(made) = MADE.with(|made| made.borrow().get(&key).cloned()) {
        return Some(made);
    }
    if MAKING.with(|making| making.borrow().contains(&key)) {
        return None;
    }
    let cache = match cache_dir() {
        Ok(cache) => cache,
        Err(e) => {
            MADE.with(|made| made.borrow_mut().insert(key, Err(e.clone())));
            return Some(Err(e));
        }
    };
    if let Some(path) = in_cache(&cache, command, code) {
        // An image drawn is kept for another `CACHE_TTL`.
        let _ = std::fs::File::options()
            .write(true)
            .open(&path)
            .and_then(|file| file.set_modified(SystemTime::now()));
        MADE.with(|made| made.borrow_mut().insert(key, Ok(path.clone())));
        return Some(Ok(path));
    }
    MAKING.with(|making| making.borrow_mut().insert(key.clone()));
    let dir = dir.to_owned();
    std::thread::spawn(move || {
        let made = make_image(&cache, &key.0, &key.1, &dir);
        DONE.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((key, made));
    });
    None
}

/// Record that `command` made the image at `path` from `code`, as if it had run.
#[cfg(test)]
pub(crate) fn set_made(command: &str, code: &str, path: PathBuf) {
    MADE.with(|made| {
        made.borrow_mut()
            .insert((command.to_owned(), code.to_owned()), Ok(path))
    });
}

/// Images that image commands running on threads of their own have made, or failed to make.
static DONE: Mutex<Vec<(BlockKey, Result<PathBuf, String>)>> = Mutex::new(Vec::new());

/// A code block's image command and text.
type BlockKey = (String, String);

/// Whether a command is running on a thread of its own to make an image.
pub(crate) fn making() -> bool {
    MAKING.with(|making| !making.borrow().is_empty())
}

/// Whether an image command running on a thread of its own has finished since last asked, so
/// that the rows are to be built again.
pub(crate) fn take_made() -> bool {
    let done = std::mem::take(&mut *DONE.lock().unwrap_or_else(|e| e.into_inner()));
    let any = !done.is_empty();
    for (key, made) in done {
        MAKING.with(|making| making.borrow_mut().remove(&key));
        MADE.with(|m| m.borrow_mut().insert(key, made));
    }
    any
}

/// Where images that image commands made are kept.
fn cache_dir() -> Result<PathBuf, String> {
    use etcetera::BaseStrategy;
    etcetera::choose_base_strategy()
        .map(|dirs| dirs.cache_dir().join("delta").join("images"))
        .map_err(|e| format!("No cache directory for images: {e}"))
}

/// How long an image that is not drawn stays in the cache.
const CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 60 * 60);

/// The image `command` makes from `code`, run in `dir`, copied into `cache`. The cache assumes
/// that a command makes the same image from the same code, which is untrue of a command whose
/// output depends on other files, such as a d2 import.
fn make_image(cache: &Path, command: &str, code: &str, dir: &Path) -> Result<PathBuf, String> {
    let made = run_image_command(command, code, dir)?;
    let hash = cache_key(command, code);
    std::fs::create_dir_all(cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    let path = match made.extension() {
        Some(ext) => cache.join(format!("{hash}.{}", ext.to_string_lossy())),
        None => cache.join(&hash),
    };
    std::fs::copy(&made, &path).map_err(|e| format!("{}: {e}", made.display()))?;
    evict(cache);
    Ok(path)
}

fn cache_key(command: &str, code: &str) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(format!("{command}\0{code}").as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The image in `cache` that `command` made from `code`.
fn in_cache(cache: &Path, command: &str, code: &str) -> Option<PathBuf> {
    let hash = cache_key(command, code);
    std::fs::read_dir(cache)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .is_some_and(|name| cached_name(&name.to_string_lossy()).0 == hash)
        })
}

/// Delete the images in `cache` not drawn for `CACHE_TTL`.
fn evict(cache: &Path) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let stale = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > CACHE_TTL);
        if stale {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

fn run_image_command(command: &str, code: &str, dir: &Path) -> Result<PathBuf, String> {
    let mut child = std::process::Command::new("sh")
        .arg("-c")
        .arg(command)
        .current_dir(dir)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| format!("image-command: {e}"))?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let input = code.to_owned();
    let writer =
        std::thread::spawn(move || std::io::Write::write_all(&mut stdin, input.as_bytes()));
    let output = child
        .wait_with_output()
        .map_err(|e| format!("image-command: {e}"))?;
    let _ = writer.join();
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("");
        return Err(format!("image-command failed ({}): {last}", output.status));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let printed = stdout.trim();
    if printed.is_empty() {
        return Err("image-command printed no image path".to_owned());
    }
    Ok(dir.join(printed))
}

/// `items`, a markdown file drawn whole from `text`, with blank rows for each image below the line
/// that links to it alone (and below the rest of the line, drawn on rows nested under it), or a
/// row saying why the image can't be drawn. A fenced code block that `I` asked to draw is drawn as
/// the image its command in `image_commands` makes, in place of the block's lines; if
/// that fails, the block is drawn as code, under a row saying why. A path is relative to `dir`.
/// An image fits in `size` cells.
pub(crate) fn with_images(
    items: Vec<Item>,
    text: &str,
    dir: &Path,
    size: (u16, u16),
    config: &crate::config::Config,
) -> crate::Res<Vec<Item>> {
    let lines = patch_lines(text);
    let sources = sources(&lines, config);
    if sources.is_empty() {
        return Ok(items);
    }
    let (cell, rows) = fit(size.1, config).map_err(crate::error::Error::LocalPr)?;
    let cols = size.0.saturating_sub(2).max(1);

    // Each line's image, by its index in `sources`.
    let mut source_of = vec![None; lines.len()];
    for (s, (first, last, _)) in sources.iter().enumerate() {
        for slot in &mut source_of[*first..=*last] {
            *slot = Some(s);
        }
    }
    let mut placed = vec![false; sources.len()];
    // `None` for a block whose image is being made, drawn as code meanwhile.
    let mut loaded: Vec<Option<Option<LoadedImage>>> = sources.iter().map(|_| None).collect();

    let mut out = Vec::with_capacity(items.len());
    // The rows to put after the line being drawn, and its depth.
    let mut pending: Option<(Vec<Item>, usize)> = None;
    for item in items {
        if let Some((_, depth)) = &pending
            && item.depth <= *depth
        {
            out.extend(pending.take().unwrap().0);
        }
        let source = match &item.data {
            crate::item_data::ItemData::HunkLine { line_i, .. } => {
                source_of.get(*line_i).copied().flatten()
            }
            _ => None,
        };
        let Some(s) = source else {
            out.push(item);
            continue;
        };
        let (_, _, source) = &sources[s];
        let image = loaded[s]
            .get_or_insert_with(|| load_source(source, dir, cell, cols, rows))
            .clone();
        let Some(image) = image else {
            out.push(item);
            continue;
        };
        let block = matches!(source, Source::Block { .. });
        if placed[s] {
            // A block's later lines are drawn as code only if its image failed.
            if block && image.is_err() {
                out.push(item);
            }
            continue;
        }
        placed[s] = true;
        let depth = item.depth;
        match image {
            Ok(image) => {
                let below = (0..image.rows)
                    .map(|row| Item {
                        id: item.id,
                        depth: depth + 1,
                        unselectable: true,
                        rendered: Some(Rc::new(RenderedRow::new())),
                        image: Some(ImageRow {
                            image: Rc::clone(&image),
                            row,
                            column: 0,
                        }),
                        ..Default::default()
                    })
                    .collect();
                // The image shows in place of its source; the first line stays, blank, for the
                // cursor to stop on.
                out.push(Item {
                    rendered: Some(Rc::new(RenderedRow::new())),
                    ..item
                });
                pending = Some((below, depth));
            }
            Err(e) if block => {
                out.push(Item {
                    id: item.id,
                    depth,
                    ..crate::items::error_row(config, e)
                });
                out.push(item);
            }
            Err(e) => {
                let below = vec![Item {
                    id: item.id,
                    depth: depth + 1,
                    ..crate::items::error_row(config, e)
                }];
                out.push(item);
                pending = Some((below, depth));
            }
        }
    }
    if let Some((below, _)) = pending {
        out.extend(below);
    }
    Ok(out)
}

type LoadedImage = Result<Rc<Image>, String>;

/// The size of a cell in pixels, and the most rows an image takes on a screen `screen_rows` high,
/// as `inline-image-max-height` says.
fn fit(screen_rows: u16, config: &crate::config::Config) -> Result<((u16, u16), u16), String> {
    let cell = cell_pixels().ok_or_else(|| {
        "inline-images = sixel needs a terminal that reports its size in pixels".to_owned()
    })?;
    let max_height = &config.general.inline_image_max_height;
    let percent = max_height
        .strip_suffix('%')
        .and_then(|n| n.trim().parse::<u32>().ok())
        .filter(|&n| (1..=100).contains(&n))
        .ok_or_else(|| {
            format!("inline-image-max-height: '{max_height}' is not a percentage from 1% to 100%")
        })?;
    let rows = ((u32::from(screen_rows) * percent / 100) as u16)
        .min(screen_rows.saturating_sub(2))
        .max(1);
    Ok((cell, rows))
}

/// The image `source` gives, fitting `cols` by `rows` cells, with a path relative to `dir`; or
/// `None` for a code block whose image is being made.
fn load_source(
    source: &Source,
    dir: &Path,
    cell: (u16, u16),
    cols: u16,
    rows: u16,
) -> Option<LoadedImage> {
    match source {
        Source::Link(link) => {
            Some(load_sized(&dir.join(link), cell, cols, rows).map_err(|e| format!("{link}: {e}")))
        }
        Source::Block { command, code } => made_image(command, code, dir).map(|made| {
            made.and_then(|path| {
                load_sized(&path, cell, cols, rows).map_err(|e| format!("{}: {e}", path.display()))
            })
        }),
    }
}

/// A part of a markdown text, as [`parts`] cuts it.
pub(crate) enum Part {
    Text(String),
    Image(Rc<Image>),
    /// Why an image can't be drawn, after the text it comes from.
    Error(String),
}

/// The markdown `text` cut into the images in it, each in place of the lines it comes from (see
/// [`sources`]), and the text between them; a code block whose image is being made stays text.
/// Each image fits `cols` columns and as many rows of a screen `screen_rows` high as
/// `inline-image-max-height` says. A path is relative to `dir`, where image commands run.
pub(crate) fn parts(
    text: &str,
    dir: &Path,
    cols: u16,
    screen_rows: u16,
    config: &crate::config::Config,
) -> Vec<Part> {
    let whole = || vec![Part::Text(text.to_owned())];
    if config.general.inline_images != crate::config::InlineImages::Sixel {
        return whole();
    }
    let lines: Vec<&str> = text.lines().collect();
    let sources = sources(&lines, config);
    if sources.is_empty() {
        return whole();
    }
    let (cell, rows) = match fit(screen_rows, config) {
        Ok(fit) => fit,
        Err(e) => return vec![Part::Text(text.to_owned()), Part::Error(e)],
    };
    let mut parts = vec![];
    let mut start = 0;
    let text = |from: usize, to: usize| {
        let text = lines[from..to].join("\n");
        (!text.trim().is_empty()).then_some(Part::Text(text))
    };
    for (first, last, source) in &sources {
        match load_source(source, dir, cell, cols.max(1), rows) {
            None => {}
            Some(Ok(image)) => {
                parts.extend(text(start, *first));
                parts.push(Part::Image(image));
                start = last + 1;
            }
            Some(Err(e)) => {
                parts.extend(text(start, last + 1));
                parts.push(Part::Error(e));
                start = last + 1;
            }
        }
    }
    parts.extend(text(start, lines.len()));
    parts
}

/// Where an image is drawn on screen: its top left cell, and which of its rows.
#[derive(Clone)]
pub(crate) struct Placement {
    pub(crate) image: Rc<Image>,
    pub(crate) x: u16,
    pub(crate) y: u16,
    pub(crate) first_row: u16,
    pub(crate) rows: u16,
}

impl PartialEq for Placement {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.image, &other.image)
            && (self.x, self.y, self.first_row, self.rows)
                == (other.x, other.y, other.first_row, other.rows)
    }
}

/// Where the images among `rows`, rows of the screen by how far from its top, are drawn,
/// stopping above row `bottom`.
pub(crate) fn placements<'a>(
    rows: impl Iterator<Item = (u16, Option<&'a ImageRow>)>,
    bottom: u16,
) -> Vec<Placement> {
    let mut placements: Vec<Placement> = vec![];
    for (y, row) in rows {
        if y >= bottom {
            break;
        }
        let Some(row) = row else {
            continue;
        };
        if let Some(last) = placements.last_mut()
            && Rc::ptr_eq(&last.image, &row.image)
            && last.y + last.rows == y
            && last.first_row + last.rows == row.row
        {
            last.rows += 1;
            continue;
        }
        placements.push(Placement {
            image: Rc::clone(&row.image),
            x: 1 + row.column,
            y,
            first_row: row.row,
            rows: 1,
        });
    }
    placements
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_image_link_is_an_image_alone_on_its_line_with_a_local_path() {
        assert_eq!(image_link("![a](x/y.png)"), Some("x/y.png".to_owned()));
        assert_eq!(
            image_link("  ![a b](x%20y.png)  "),
            Some("x y.png".to_owned())
        );
        assert_eq!(
            image_link("![a](x.png \"title\")"),
            Some("x.png".to_owned())
        );
        assert_eq!(image_link("see ![a](x.png)"), None);
        assert_eq!(image_link("![a](x.png) and more"), None);
        assert_eq!(image_link("![a](https://example.com/x.png)"), None);
        assert_eq!(image_link("[a](x.png)"), None);
    }

    #[test]
    fn a_code_block_is_one_whose_language_has_an_image_command() {
        let commands = [("d2".to_owned(), "render".to_owned())].into();
        let lines: Vec<&str> =
            "# Title\n```d2\na -> b\nb -> c\n```\n```rust\nfn f() {}\n```\n```d2 {title}\nx\n```"
                .lines()
                .collect();
        let found: Vec<(usize, usize, String)> = blocks(&lines, &commands)
            .into_iter()
            .map(|(first, last, source)| match source {
                Source::Block { command, code } => {
                    assert_eq!(command, "render");
                    (first, last, code)
                }
                Source::Link(_) => panic!("a link is not a block"),
            })
            .collect();
        assert_eq!(
            found,
            vec![
                (1, 4, "a -> b\nb -> c\n".to_owned()),
                (8, 10, "x\n".to_owned()),
            ]
        );
    }

    #[test]
    fn a_code_block_with_no_closing_fence_is_not_drawn() {
        let commands = [("d2".to_owned(), "render".to_owned())].into();
        let lines = ["```d2", "a -> b"];
        assert!(blocks(&lines, &commands).is_empty());
    }

    #[test]
    fn an_image_command_reads_the_block_and_prints_a_path_relative_to_the_file() {
        let dir = temp_dir::TempDir::new().unwrap();
        let path =
            run_image_command("cat > block.txt && echo out.png", "a -> b\n", dir.path()).unwrap();
        assert_eq!(path, dir.path().join("out.png"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("block.txt")).unwrap(),
            "a -> b\n"
        );
    }

    #[test]
    fn an_image_command_that_fails_says_why() {
        let dir = temp_dir::TempDir::new().unwrap();
        let err = run_image_command("echo 'bad syntax' >&2; exit 2", "", dir.path()).unwrap_err();
        assert!(err.ends_with(": bad syntax"), "{err}");
        let err = run_image_command("true", "", dir.path()).unwrap_err();
        assert_eq!(err, "image-command printed no image path");
    }

    #[test]
    fn an_image_in_the_cache_keeps_its_height_in_its_name() {
        assert_eq!(cached_name("abc.png"), ("abc", None, Some("png")));
        assert_eq!(cached_name("abc.h24.png"), ("abc", Some(24), Some("png")));
        assert_eq!(cached_name("abc.h24"), ("abc", Some(24), None));
        assert_eq!(cached_name("abc.heic"), ("abc", None, Some("heic")));
        assert_eq!(cached_name("abc"), ("abc", None, None));
        assert_eq!(
            with_height(Path::new("/c/abc.png"), 7),
            PathBuf::from("/c/abc.h7.png")
        );
        assert_eq!(
            with_height(Path::new("/c/abc.h24.png"), 30),
            PathBuf::from("/c/abc.h30.png")
        );
        assert_eq!(
            with_height(Path::new("/c/abc"), 5),
            PathBuf::from("/c/abc.h5")
        );
    }

    #[test]
    fn plus_and_minus_step_an_image_height_by_a_quarter_and_at_least_one_row() {
        assert_eq!(resized(8, true), 10);
        assert_eq!(resized(8, false), 6);
        assert_eq!(resized(2, true), 3);
        assert_eq!(resized(1, false), 1);
    }
}
