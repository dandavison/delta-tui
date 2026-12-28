//! Replacing every match of a search: rg finds the matches and their replacements (`rg --json
//! -r`), and each file is changed only if every match is still what rg matched. Ported from
//! rgi's `replace.rs`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

/// One match to replace in a file.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Edit {
    start: usize,
    end: usize,
    matched: Vec<u8>,
    replacement: Vec<u8>,
}

/// A line of `rg --json` output: a match, or a message replace has no use for.
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum RgMessage {
    Match {
        data: MatchData,
    },
    #[serde(other)]
    Other,
}

#[derive(Deserialize)]
struct MatchData {
    path: TextOrBytes,
    absolute_offset: usize,
    submatches: Vec<Submatch>,
}

#[derive(Deserialize)]
struct Submatch {
    start: usize,
    end: usize,
    #[serde(rename = "match")]
    matched: TextOrBytes,
    replacement: Option<TextOrBytes>,
}

/// rg's text, or its bytes in base64 where they are not UTF-8.
#[derive(Deserialize)]
#[serde(untagged)]
enum TextOrBytes {
    Text { text: String },
    Bytes { bytes: String },
}

impl TextOrBytes {
    fn into_bytes(self) -> Result<Vec<u8>, String> {
        match self {
            TextOrBytes::Text { text } => Ok(text.into_bytes()),
            TextOrBytes::Bytes { bytes } => decode_base64(&bytes),
        }
    }
}

/// Whether `argv` is one replace can run: an rg command.
pub(crate) fn can_replace(argv: &[String]) -> bool {
    argv.first()
        .and_then(|word| crate::commands::program(word))
        .is_some_and(|program| program == "rg")
}

/// Replace every match of the rg command `argv`, run in `dir`, with `replacement` as it is (`$1`
/// is not a group), in the files `listed` says are listed, by their paths as rg prints them, and
/// say how many matches in how many files. Nothing is written if any file has changed since rg
/// read it.
pub(crate) fn replace(
    argv: &[String],
    replacement: &str,
    dir: &Path,
    listed: &dyn Fn(&Path) -> bool,
) -> Result<String, String> {
    let literal = replacement.replace('$', "$$");
    // The command as it listed the matches, so that what is replaced is what was listed:
    // `--json`, given last, decides how rg prints.
    let output = Command::new(&argv[0])
        .args(&argv[1..])
        .args(["--json", "-r", &literal])
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("Couldn't run {}: {e}", argv.join(" ")))?;
    // rg exits 1 when nothing matches.
    if !matches!(output.status.code(), Some(0 | 1)) {
        let said = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(format!("Couldn't replace: {said}"));
    }
    let (matches, files) = apply_rg_json(&String::from_utf8_lossy(&output.stdout), dir, listed)?;
    Ok(format!(
        "Replaced {matches} {} in {files} {}",
        if matches == 1 { "match" } else { "matches" },
        if files == 1 { "file" } else { "files" },
    ))
}

/// The edits in `rg --json -r` output, by file.
fn parse_rg_json(rg_json: &str) -> Result<BTreeMap<PathBuf, Vec<Edit>>, String> {
    let mut edits: BTreeMap<PathBuf, Vec<Edit>> = BTreeMap::new();
    for line in rg_json.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let message: RgMessage = serde_json::from_str(line)
            .map_err(|e| format!("rg printed a line not understood: {e}"))?;
        let RgMessage::Match { data } = message else {
            continue;
        };
        let path = bytes_to_pathbuf(&data.path.into_bytes()?);
        for submatch in data.submatches {
            let Some(replacement) = submatch.replacement else {
                return Err("rg printed matches without replacements: run it with -r".to_owned());
            };
            edits.entry(path.clone()).or_default().push(Edit {
                start: data.absolute_offset + submatch.start,
                end: data.absolute_offset + submatch.end,
                matched: submatch.matched.into_bytes()?,
                replacement: replacement.into_bytes()?,
            });
        }
    }
    Ok(edits)
}

/// The content of the file `path` with `edits` made, each checked to be still what rg matched.
fn apply_edits_to_file(path: &Path, edits: &[Edit]) -> Result<Vec<u8>, String> {
    let mut content =
        fs::read(path).map_err(|e| format!("Couldn't read {}: {e}", path.display()))?;
    let unique: BTreeSet<&Edit> = edits.iter().collect();
    for edit in unique.into_iter().rev() {
        if edit.end > content.len() || content[edit.start..edit.end] != edit.matched[..] {
            return Err(format!(
                "{} changed since rg read it: nothing was replaced",
                path.display()
            ));
        }
        content.splice(edit.start..edit.end, edit.replacement.iter().copied());
    }
    Ok(content)
}

/// Make every edit in `rg --json -r` output, run in `dir`, to the files `listed` says are
/// listed, and say how many matches were replaced in how many files. Every file's new content is
/// made before any is written, so that a file that changed leaves them all as they were.
fn apply_rg_json(
    rg_json: &str,
    dir: &Path,
    listed: &dyn Fn(&Path) -> bool,
) -> Result<(usize, usize), String> {
    let mut edits = parse_rg_json(rg_json)?;
    edits.retain(|path, _| listed(path));
    let mut contents = Vec::with_capacity(edits.len());
    for (path, file_edits) in &edits {
        let path = dir.join(path);
        let content = apply_edits_to_file(&path, file_edits)?;
        contents.push((path, content));
    }
    for (path, content) in contents {
        fs::write(&path, content).map_err(|e| format!("Couldn't write {}: {e}", path.display()))?;
    }
    let matches = edits.values().map(Vec::len).sum();
    Ok((matches, edits.len()))
}

#[cfg(unix)]
fn bytes_to_pathbuf(bytes: &[u8]) -> PathBuf {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    PathBuf::from(OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
fn bytes_to_pathbuf(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => (b - b'A') as u32,
            b'a'..=b'z' => (b - b'a' + 26) as u32,
            b'0'..=b'9' => (b - b'0' + 52) as u32,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return Err(format!("rg printed bytes that are not base64: {b}")),
        };
        buf = (buf << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_decodes_standard_inputs() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("Zm9vYmFy").unwrap(), b"foobar");
    }

    #[test]
    fn applies_multiple_edits_on_same_line_and_preserves_crlf() {
        let dir = temp_dir::TempDir::new().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"foo x foo\r\n").unwrap();
        let edits = vec![
            Edit {
                start: 0,
                end: 3,
                matched: b"foo".to_vec(),
                replacement: b"longer".to_vec(),
            },
            Edit {
                start: 6,
                end: 9,
                matched: b"foo".to_vec(),
                replacement: b"longer".to_vec(),
            },
        ];

        let updated = apply_edits_to_file(&file, &edits).unwrap();

        assert_eq!(updated, b"longer x longer\r\n");
    }

    #[test]
    fn a_file_changed_since_rg_read_it_is_an_error() {
        let dir = temp_dir::TempDir::new().unwrap();
        let file = dir.path().join("a.txt");
        fs::write(&file, b"xyz\n").unwrap();
        let edits = vec![Edit {
            start: 0,
            end: 3,
            matched: b"foo".to_vec(),
            replacement: b"bar".to_vec(),
        }];

        assert!(apply_edits_to_file(&file, &edits).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"xyz\n");
    }

    /// Of two files, one changed since rg read it: neither is written.
    #[test]
    fn a_file_that_changed_leaves_every_file_as_it_was() {
        let dir = temp_dir::TempDir::new().unwrap();
        fs::write(dir.path().join("a.txt"), "foo\n").unwrap();
        fs::write(dir.path().join("b.txt"), "changed\n").unwrap();
        let json = [("a.txt", "foo"), ("b.txt", "foo")]
            .map(|(path, text)| {
                format!(
                    r#"{{"type":"match","data":{{"path":{{"text":"{path}"}},"absolute_offset":0,"submatches":[{{"start":0,"end":3,"match":{{"text":"{text}"}},"replacement":{{"text":"bar"}}}}]}}}}"#
                )
            })
            .join("\n");

        assert!(apply_rg_json(&json, dir.path(), &|_| true).is_err());
        assert_eq!(
            fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "foo\n"
        );
    }

    #[test]
    fn matches_without_replacements_are_an_error() {
        let json = r#"{"type":"match","data":{"path":{"text":"a.txt"},"absolute_offset":0,"submatches":[{"start":0,"end":3,"match":{"text":"foo"}}]}}"#;

        let error = parse_rg_json(json).unwrap_err();

        assert!(error.contains("-r"), "{error}");
    }
}
