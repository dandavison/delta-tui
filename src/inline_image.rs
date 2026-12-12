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

type CacheKey = (PathBuf, Option<SystemTime>, (u16, u16), u16, u16);

thread_local! {
    /// Images decoded, as the rows are built again and again: as they arrive, on each refresh,
    /// and on each resize.
    static IMAGES: RefCell<HashMap<CacheKey, Rc<Image>>> = RefCell::new(HashMap::new());
}

/// The image at `path`, scaled down to fit `cols` by `rows` cells of `cell` pixels.
fn load(path: &Path, cell: (u16, u16), cols: u16, rows: u16) -> Result<Rc<Image>, String> {
    let modified = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .map_err(|e| e.to_string())?;
    let key = (path.to_owned(), Some(modified), cell, cols, rows);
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
    let scale = (max_w as f64 / w as f64)
        .min(max_h as f64 / h as f64)
        .min(1.0);
    let pixels = if scale < 1.0 {
        let (w, h) = (
            ((w as f64 * scale) as u32).max(1),
            ((h as f64 * scale) as u32).max(1),
        );
        image::imageops::resize(&decoded, w, h, image::imageops::FilterType::Triangle)
    } else {
        decoded
    };
    let image = Rc::new(Image {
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

/// The images in the markdown `lines`, each with the first and last line it takes the place of.
fn sources(lines: &[&str], config: &crate::config::Config) -> Vec<(usize, usize, Source)> {
    let commands = &config.general.image_commands;
    let mut sources = vec![];
    let mut i = 0;
    while i < lines.len() {
        let Some(line) = lines[i].strip_prefix(' ') else {
            i += 1;
            continue;
        };
        if let Some(link) = image_link(line) {
            sources.push((i, i, Source::Link(link)));
        } else if let Some(info) = line.trim_start().strip_prefix("```")
            && let Some(command) = info.split_whitespace().next().and_then(|l| commands.get(l))
            && let Some(close) = (i + 1..lines.len()).find(|&j| {
                lines[j].strip_prefix(' ').is_some_and(|l| {
                    l.trim_start().trim_start_matches('`').trim().is_empty()
                        && l.trim_start().starts_with("```")
                })
            })
        {
            let code = lines[i + 1..close]
                .iter()
                .map(|l| l.strip_prefix(' ').unwrap_or(l))
                .collect::<Vec<_>>()
                .join("\n");
            sources.push((
                i,
                close,
                Source::Block {
                    command: command.clone(),
                    code: code + "\n",
                },
            ));
            i = close;
        }
        i += 1;
    }
    sources
}

thread_local! {
    /// The image files that image commands made, by command and code block, as running them
    /// again on each rebuild of the rows would be slow.
    static MADE: RefCell<HashMap<(String, String), PathBuf>> = RefCell::new(HashMap::new());
}

/// The path of the image file that `command`, run in `dir` with `code` on stdin, prints.
fn made_image(command: &str, code: &str, dir: &Path) -> Result<PathBuf, String> {
    let key = (command.to_owned(), code.to_owned());
    if let Some(path) = MADE.with(|made| made.borrow().get(&key).cloned()) {
        return Ok(path);
    }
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
    let path = dir.join(printed);
    MADE.with(|made| made.borrow_mut().insert(key, path.clone()));
    Ok(path)
}

/// `items`, a markdown file drawn whole from `text`, with blank rows for each image below the line
/// that links to it alone (and below the rest of the line, drawn on rows nested under it), or a
/// row saying why the image can't be drawn. A fenced code block whose language has a command in
/// `image_commands` is drawn as the image the command makes, in place of the block's lines; if
/// that fails, the block is drawn as code, under a row saying why. A path is relative to `dir`.
/// An image fits in `size` cells.
pub(crate) fn with_images(
    items: Vec<Item>,
    text: &str,
    dir: &Path,
    size: (u16, u16),
    config: &crate::config::Config,
) -> crate::Res<Vec<Item>> {
    let lines: Vec<&str> = text.lines().collect();
    let sources = sources(&lines, config);
    if sources.is_empty() {
        return Ok(items);
    }
    let Some(cell) = cell_pixels() else {
        return Err(crate::error::Error::LocalPr(
            "inline-images = sixel needs a terminal that reports its size in pixels".to_owned(),
        ));
    };
    let cols = size.0.saturating_sub(2).max(1);
    let max_height = &config.general.inline_image_max_height;
    let percent = max_height
        .strip_suffix('%')
        .and_then(|n| n.trim().parse::<u32>().ok())
        .filter(|&n| (1..=100).contains(&n))
        .ok_or_else(|| {
            crate::error::Error::LocalPr(format!(
                "inline-image-max-height: '{max_height}' is not a percentage from 1% to 100%"
            ))
        })?;
    let rows = ((u32::from(size.1) * percent / 100) as u16)
        .min(size.1.saturating_sub(2))
        .max(1);

    // Each line's image, by its index in `sources`.
    let mut source_of = vec![None; lines.len()];
    for (s, (first, last, _)) in sources.iter().enumerate() {
        for slot in &mut source_of[*first..=*last] {
            *slot = Some(s);
        }
    }
    let mut placed = vec![false; sources.len()];
    let mut loaded: Vec<Option<Result<Rc<Image>, String>>> = sources.iter().map(|_| None).collect();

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
            .get_or_insert_with(|| match source {
                Source::Link(link) => {
                    load(&dir.join(link), cell, cols, rows).map_err(|e| format!("{link}: {e}"))
                }
                Source::Block { command, code } => {
                    made_image(command, code, dir).and_then(|path| {
                        load(&path, cell, cols, rows)
                            .map_err(|e| format!("{}: {e}", path.display()))
                    })
                }
            })
            .clone();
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
            x: 1,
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
}
