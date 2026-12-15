//! Every supervisor the app ships names its session admission, is handed the
//! node identities of the verified directory, and reads its seal keys again
//! at every dial.
//!
//! The engine's default admission is a policy of the engine's, and it has
//! moved: wallet-signed fallback until warrenguard `4a47dd8`, tokens only
//! since. A supervisor the app builds without naming its admission takes
//! whatever the engine's default is at the pin, so an engine bump could
//! change whether a session names the wallet to the exit without a line of
//! the app changing. Each shipped construction therefore names it right
//! after `MultiHopSupervisor::new` (`with_session_admission`), and this test
//! reads the source of the whole repository to keep it so.
//!
//! Test code is left out: a `#[cfg(test)]` item, a module declared under
//! `#[cfg(test)]` (and everything below it), and the `tests`, `benches` and
//! `examples` directories. A test may rely on the default on purpose.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The constructions known to ship today, one per client datapath. The scan
/// must find each of them shipped: a scan that classifies nothing as shipped
/// would pass on any tree.
const KNOWN_SHIPPED: [&str; 4] = [
    "talpid-warren-tunnel/src/lib.rs",
    "warren-app-routes/src/session.rs",
    "warren-ios/src/warren_tunnel_ffi.rs",
    "warren-jni/src/tunnel.rs",
];

/// Constructions known to sit in test code: the scan must not count them
/// shipped, or it would hold tests to a rule that is not theirs.
const KNOWN_TEST_ONLY: [&str; 2] = [
    "mullvad-daemon/src/warren_app_routes/real_exit.rs",
    "warren-jni/src/seal.rs",
];

const CONSTRUCTOR: &str = "MultiHopSupervisor::new(";
const ADMISSION: &str = ".with_session_admission(";
/// The node identities of the verified directory
/// (`warren_app_routes::node_identity`): a supervisor built without them asks
/// no node for the node proof `/v2`, so a node the `/v3` directory names with
/// a composite identity would be dialed on its TLS key alone.
const NODE_IDENTITIES: &str = ".with_node_identities(";
/// The process's seal key source (`warren_app_routes::SealRotations::source`,
/// `warren_multihop_directory::seal_key_source` on iOS): a
/// supervisor built without it redials with the seal keys read when its
/// session began, which an exit erases at the end of their window.
const SEAL_KEY_SOURCE: &str = ".with_seal_key_source(";

/// The shipped and test constructions of the repository, and the shipped ones
/// that do not call `needed` in their statement or the next one.
struct Scan {
    shipped_sites: BTreeSet<String>,
    test_sites: BTreeSet<String>,
    unnamed: Vec<String>,
}

fn scan(needed: &str) -> Scan {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crate sits in the repository root");
    let mut files = Vec::new();
    collect_sources(root, &mut files);
    let test_only = test_only_paths(&files);

    let mut shipped_sites = BTreeSet::new();
    let mut test_sites = BTreeSet::new();
    let mut unnamed = Vec::new();
    for file in &files {
        let source = std::fs::read_to_string(file).expect("a readable source file");
        if !source.contains(CONSTRUCTOR) {
            continue;
        }
        let relative = relative_name(root, file);
        if is_under_any(file, &test_only) {
            test_sites.insert(relative);
            continue;
        }
        let code = without_test_items(&mask_non_code(&source));
        let mut found = false;
        for at in occurrences(&code, CONSTRUCTOR) {
            found = true;
            if !names_after(&code, at, needed) {
                let line = code[..at].matches('\n').count() + 1;
                unnamed.push(format!("{relative}:{line}"));
            }
        }
        if found {
            shipped_sites.insert(relative);
        } else {
            test_sites.insert(relative);
        }
    }
    Scan {
        shipped_sites,
        test_sites,
        unnamed,
    }
}

#[test]
fn every_shipped_supervisor_asks_the_nodes_of_the_directory_for_their_identity() {
    let Scan {
        shipped_sites,
        unnamed,
        ..
    } = scan(NODE_IDENTITIES);

    assert!(
        unnamed.is_empty(),
        "a shipped supervisor dials a node the /v3 directory names with a composite \
         identity without asking for its proof; hand it the directory's book with \
         `with_node_identities` right after `MultiHopSupervisor::new`: {unnamed:?}"
    );
    for known in KNOWN_SHIPPED {
        assert!(
            shipped_sites.contains(known),
            "the scan no longer finds the shipped supervisor of {known}: {shipped_sites:?}"
        );
    }
}

#[test]
fn every_shipped_supervisor_redials_with_the_seal_keys_held_at_that_dial() {
    let Scan {
        shipped_sites,
        unnamed,
        ..
    } = scan(SEAL_KEY_SOURCE);

    assert!(
        unnamed.is_empty(),
        "a shipped supervisor redials with the seal keys read when its session began; \
         hand it the process's source with `with_seal_key_source` right after \
         `MultiHopSupervisor::new`: {unnamed:?}"
    );
    for known in KNOWN_SHIPPED {
        assert!(
            shipped_sites.contains(known),
            "the scan no longer finds the shipped supervisor of {known}: {shipped_sites:?}"
        );
    }
}

#[test]
fn every_shipped_supervisor_names_its_admission_right_after_it_is_built() {
    let Scan {
        shipped_sites,
        test_sites,
        unnamed,
    } = scan(ADMISSION);

    assert!(
        unnamed.is_empty(),
        "a shipped supervisor takes the engine's default admission; name it with \
         `with_session_admission` right after `MultiHopSupervisor::new`: {unnamed:?}"
    );
    for known in KNOWN_SHIPPED {
        assert!(
            shipped_sites.contains(known),
            "the scan no longer finds the shipped supervisor of {known}: {shipped_sites:?}"
        );
    }
    for known in KNOWN_TEST_ONLY {
        assert!(
            test_sites.contains(known) && !shipped_sites.contains(known),
            "the scan counts the test supervisor of {known} as shipped: {shipped_sites:?}"
        );
    }
}

/// Every `.rs` file of the repository outside build output, dependencies,
/// the vectors corpus and the test-only directories.
fn collect_sources(dir: &Path, files: &mut Vec<PathBuf>) {
    const SKIPPED: [&str; 14] = [
        "target",
        "node_modules",
        ".git",
        "vectors",
        "build",
        ".build",
        ".gradle",
        ".cxx",
        "Pods",
        "DerivedData",
        "dist",
        "tests",
        "benches",
        "examples",
    ];
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if !SKIPPED.contains(&name) {
                collect_sources(&path, files);
            }
        } else if kind.is_file() && name.ends_with(".rs") {
            files.push(path);
        }
    }
}

/// The files and directories of every module declared under a test-only
/// `cfg` (`#[cfg(test)] mod name;`): `name.rs`, `name/mod.rs` and the
/// directory `name/` beside the declaring file's module directory.
fn test_only_paths(files: &[PathBuf]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for file in files {
        let Ok(source) = std::fs::read_to_string(file) else {
            continue;
        };
        let code = mask_non_code(&source);
        let module_dir = module_directory(file);
        let mut test_attribute = false;
        for line in code.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if line.starts_with("#[") {
                test_attribute |= is_test_cfg(line);
                continue;
            }
            if test_attribute && let Some(name) = declared_module(line) {
                paths.push(module_dir.join(format!("{name}.rs")));
                paths.push(module_dir.join(name));
            }
            test_attribute = false;
        }
    }
    paths
}

/// The directory a file's child modules live in: its own directory for
/// `lib.rs`, `main.rs` and `mod.rs`, `<stem>/` beside it otherwise.
fn module_directory(file: &Path) -> PathBuf {
    let parent = file.parent().unwrap_or(Path::new(""));
    match file.file_name().and_then(|n| n.to_str()) {
        Some("lib.rs" | "main.rs" | "mod.rs") => parent.to_path_buf(),
        _ => parent.join(file.file_stem().unwrap_or_default()),
    }
}

/// The name a `mod name;` declaration (with any visibility) declares out of
/// line, or `None` for any other line, an inline `mod name { .. }` included.
fn declared_module(line: &str) -> Option<&str> {
    let rest = line
        .strip_prefix("pub(crate) ")
        .or_else(|| line.strip_prefix("pub(super) "))
        .or_else(|| line.strip_prefix("pub "))
        .unwrap_or(line);
    let name = rest.strip_prefix("mod ")?.strip_suffix(';')?.trim();
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_')).then_some(name)
}

/// Whether an attribute line compiles its item only into tests:
/// `#[cfg(test)]`, or an `all(..)` that requires `test`.
fn is_test_cfg(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    compact == "#[cfg(test)]"
        || (compact.starts_with("#[cfg(all(")
            && (compact.contains("(test,")
                || compact.contains(",test,")
                || compact.contains(",test)")))
}

fn is_under_any(file: &Path, roots: &[PathBuf]) -> bool {
    roots
        .iter()
        .any(|root| file == root || file.starts_with(root))
}

fn relative_name(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .unwrap_or(file)
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn occurrences(code: &str, needle: &str) -> Vec<usize> {
    code.match_indices(needle).map(|(at, _)| at).collect()
}

/// Whether the statement that calls the constructor at `at`, or the one
/// right after it, calls `needed`. Brackets are balanced over masked
/// code, so a `;` inside the call's arguments does not end the statement.
fn names_after(code: &str, at: usize, needed: &str) -> bool {
    let bytes = code.as_bytes();
    let mut depth: i64 = 0;
    let mut statements = 0;
    let mut end = bytes.len();
    for (offset, &byte) in bytes[at..].iter().enumerate() {
        match byte {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth < 0 {
                    end = at + offset;
                    break;
                }
            }
            b';' if depth == 0 => {
                statements += 1;
                if statements == 2 {
                    end = at + offset;
                    break;
                }
            }
            _ => {}
        }
    }
    code[at..end].contains(needed)
}

/// `code` with every item under a test-only `cfg` attribute blanked: from
/// the attribute to the item's `;`, or to the `}` closing its body.
fn without_test_items(code: &str) -> String {
    let mut out = code.as_bytes().to_vec();
    let mut search = 0;
    while let Some(found) = code[search..].find("#[cfg(") {
        let start = search + found;
        let Some(close) = code[start..].find(']') else {
            break;
        };
        let attribute_end = start + close + 1;
        search = attribute_end;
        if !is_test_cfg(&code[start..attribute_end]) {
            continue;
        }
        let bytes = code.as_bytes();
        let mut depth: i64 = 0;
        let mut end = bytes.len();
        for (offset, &byte) in bytes[attribute_end..].iter().enumerate() {
            match byte {
                b'{' | b'(' | b'[' => depth += 1,
                b'}' | b')' | b']' => {
                    depth -= 1;
                    // An attribute on a match arm or a field: the item ends
                    // where its enclosing block does.
                    if depth < 0 {
                        end = attribute_end + offset;
                        break;
                    }
                    if depth == 0 && byte == b'}' {
                        end = attribute_end + offset + 1;
                        break;
                    }
                }
                b';' if depth == 0 => {
                    end = attribute_end + offset + 1;
                    break;
                }
                _ => {}
            }
        }
        for byte in &mut out[start..end] {
            if *byte != b'\n' {
                *byte = b' ';
            }
        }
        search = end;
    }
    String::from_utf8(out).expect("blanking keeps the text valid")
}

/// `source` with comments, string literals and character literals replaced
/// by spaces (newlines kept), so that brackets, `;` and names are only ever
/// read from code. Non-ASCII bytes are blanked too, which keeps every byte
/// offset of the result a character boundary.
fn mask_non_code(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let blank = |out: &mut Vec<u8>, slice: &[u8]| {
        out.extend(slice.iter().map(|&b| if b == b'\n' { b'\n' } else { b' ' }));
    };
    let mut i = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        if rest.starts_with(b"//") {
            let len = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
            blank(&mut out, &rest[..len]);
            i += len;
        } else if rest.starts_with(b"/*") {
            let mut depth = 0;
            let mut len = 0;
            while len < rest.len() {
                if rest[len..].starts_with(b"/*") {
                    depth += 1;
                    len += 2;
                } else if rest[len..].starts_with(b"*/") {
                    depth -= 1;
                    len += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    len += 1;
                }
            }
            blank(&mut out, &rest[..len]);
            i += len;
        } else if let Some(len) = raw_string_len(rest) {
            blank(&mut out, &rest[..len]);
            i += len;
        } else if rest[0] == b'"' {
            let mut len = 1;
            while len < rest.len() && rest[len] != b'"' {
                len += if rest[len] == b'\\' { 2 } else { 1 };
            }
            let len = (len + 1).min(rest.len());
            blank(&mut out, &rest[..len]);
            i += len;
        } else if let Some(len) = char_literal_len(rest) {
            blank(&mut out, &rest[..len]);
            i += len;
        } else {
            out.push(if rest[0].is_ascii() { rest[0] } else { b' ' });
            i += 1;
        }
    }
    String::from_utf8(out).expect("masking keeps ASCII only")
}

/// The length of a raw string literal (`r"..."`, `r#"..."#`, `br"..."`)
/// starting at `rest`, if one does.
fn raw_string_len(rest: &[u8]) -> Option<usize> {
    let after_prefix = if rest.starts_with(b"br") {
        2
    } else if rest.starts_with(b"r") {
        1
    } else {
        return None;
    };
    let hashes = rest[after_prefix..]
        .iter()
        .take_while(|&&b| b == b'#')
        .count();
    let open = after_prefix + hashes;
    if rest.get(open) != Some(&b'"') {
        return None;
    }
    let mut closing = vec![b'"'];
    closing.extend(std::iter::repeat_n(b'#', hashes));
    let body = &rest[open + 1..];
    let end = body
        .windows(closing.len())
        .position(|window| window == closing.as_slice())?;
    Some(open + 1 + end + closing.len())
}

/// The length of a character literal (`'x'`, `'\n'`, `'\u{..}'`) starting at
/// `rest`, if one does; a lifetime (`'a`) is not one.
fn char_literal_len(rest: &[u8]) -> Option<usize> {
    if rest.first() != Some(&b'\'') {
        return None;
    }
    if rest.get(1) == Some(&b'\\') {
        let close = rest[2..].iter().position(|&b| b == b'\'')?;
        return (close <= 10).then_some(close + 3);
    }
    let width = match rest.get(1)? {
        b if *b < 0x80 => 1,
        b if *b >= 0xF0 => 4,
        b if *b >= 0xE0 => 3,
        _ => 2,
    };
    (rest.get(1 + width) == Some(&b'\'')).then_some(width + 2)
}
