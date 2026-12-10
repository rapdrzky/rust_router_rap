use std::path::Path;
const EM_DASH: &[u8] = "\u{2014}".as_bytes();
#[test]
fn shipped_copy_never_uses_an_em_dash() {
    assert_eq!(scan("let s = \"a \u{2014} b\";\n").len(), 1);
    assert!(scan("// a \u{2014} b\n").is_empty());
    assert!(scan("/* a \u{2014} b */\n").is_empty());
    assert!(scan("/* a /* nested \u{2014} */ b */\n").is_empty());
    assert!(scan("#[cfg(test)]\nmod t { const X: &str = \"a \u{2014} b\"; }\n").is_empty());
    assert!(scan("#[cfg(test)]\nmod t;\nconst X: &str = \"a \u{2014} b\";\n").len() == 1);
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    collect(&root, &mut files);
    let mut offences = Vec::new();
    for path in files {
        let rel = path
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        if rel.starts_with("tests/") {
            continue;
        }
        let src = std::fs::read_to_string(&path).unwrap();
        for (line, text) in scan(&src) {
            offences.push(format!("{rel}:{line}: {}", text.trim()));
        }
    }
    assert!(
        offences.is_empty(),
        "em dash in shipped copy; use ':', ';', ',' or '.' instead:\n{}",
        offences.join("\n")
    );
}
fn collect(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(&path, out);
        } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
            out.push(path);
        }
    }
}
fn scan(src: &str) -> Vec<(usize, String)> {
    let b = src.as_bytes();
    let mut hits = Vec::new();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut test_depth = 0usize;
    let mut in_test = false;
    let mut pending_test = false;
    while i < b.len() {
        if b[i..].starts_with(b"//") {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b[i..].starts_with(b"/*") {
            let mut level = 1;
            i += 2;
            while i < b.len() && level > 0 {
                if b[i..].starts_with(b"/*") {
                    level += 1;
                    i += 2;
                } else if b[i..].starts_with(b"*/") {
                    level -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        if b[i..].starts_with(b"#[cfg(test)]") {
            pending_test = true;
            i += b"#[cfg(test)]".len();
            continue;
        }
        if b[i] == b'"' {
            i += 1;
            while i < b.len() {
                if b[i] == b'\\' {
                    i += 2;
                    continue;
                }
                if b[i] == b'"' {
                    i += 1;
                    break;
                }
                if b[i..].starts_with(EM_DASH) {
                    if !in_test {
                        record(&mut hits, src, i);
                    }
                    i += EM_DASH.len();
                    continue;
                }
                i += 1;
            }
            continue;
        }
        if b[i] == b'r' && (i == 0 || !is_ident(b[i - 1])) {
            let mut j = i + 1;
            let mut hashes = 0usize;
            while j < b.len() && b[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < b.len() && b[j] == b'"' {
                j += 1;
                while j < b.len() {
                    if b[j] == b'"' && b[j + 1..].starts_with(&vec![b'#'; hashes]) {
                        j += 1 + hashes;
                        break;
                    }
                    if b[j..].starts_with(EM_DASH) {
                        if !in_test {
                            record(&mut hits, src, j);
                        }
                        j += EM_DASH.len();
                        continue;
                    }
                    j += 1;
                }
                i = j;
                continue;
            }
        }
        if b[i] == b'\'' {
            if b.get(i + 1) == Some(&b'\\') {
                i += 1;
                while i < b.len() {
                    if b[i] == b'\\' {
                        i += 2;
                        continue;
                    }
                    if b[i] == b'\'' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
            } else if b.get(i + 2) == Some(&b'\'') {
                i += 3;
            } else {
                i += 1;
            }
            continue;
        }
        match b[i] {
            b'{' => {
                depth += 1;
                if pending_test {
                    in_test = true;
                    test_depth = depth;
                    pending_test = false;
                }
                i += 1;
            }
            b'}' => {
                if in_test && depth == test_depth {
                    in_test = false;
                }
                depth = depth.saturating_sub(1);
                pending_test = false;
                i += 1;
            }
            b';' => {
                pending_test = false;
                i += 1;
            }
            _ if b[i..].starts_with(EM_DASH) => {
                if !in_test {
                    record(&mut hits, src, i);
                }
                i += EM_DASH.len();
            }
            _ => i += 1,
        }
    }
    hits
}
fn is_ident(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}
fn record(hits: &mut Vec<(usize, String)>, src: &str, at: usize) {
    let line = src[..at].matches('\n').count() + 1;
    let start = src[..at].rfind('\n').map(|p| p + 1).unwrap_or(0);
    let end = src[at..].find('\n').map(|p| at + p).unwrap_or(src.len());
    hits.push((line, src[start..end].to_string()));
}
