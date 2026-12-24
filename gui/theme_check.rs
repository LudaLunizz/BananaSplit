//! The theme files in `gui/themes/`: read, checked and turned into Rust.
//!
//! Shared by the build scripts of the three apps (`#[path]`), which put every
//! theme into the page, and by the tests in `gui/mod.rs`. A theme comes from
//! anyone, so it may only be plain CSS that cannot reach outside the page:
//! a file that breaks one of the rules below stops the build with the reason.
//! `gui/themes/README.md` gives the same rules to theme makers.

use std::fmt::Write as _;
use std::path::Path;

/// The looks built into `gui.html`; a theme file may not take their names.
const BUILT_IN: [&str; 3] = ["classic", "console", "milkyway"];
/// The looks a theme may be drawn over (`base:`).
const BASES: [&str; 2] = ["classic", "console"];
/// Largest theme file.
pub const MAX_BYTES: usize = 64 * 1024;
/// The only at-rules a theme may use.
const AT_RULES: [&str; 3] = ["media", "supports", "keyframes"];
/// Words that can load something or run code, in the CSS outside its images.
const BANNED: [&str; 8] = ["://", "image-set", "expression", "javascript", "behavior", "binding", "src(", "url("];
/// The same for the inside of an SVG image.
const BANNED_SVG: [&str; 10] =
    ["://", "script", "foreignobject", "href", "<image", "<use", "<iframe", "<style", "url(", "@import"];
/// Raster images, only as base64 (they cannot hold code).
const RASTER: [&str; 4] =
    ["data:image/png;base64,", "data:image/gif;base64,", "data:image/webp;base64,", "data:image/jpeg;base64,"];

/// One checked theme file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeFile {
    /// The file name without `.css`: the word in the config file and the API.
    pub id: String,
    /// Shown in the theme list of MENU ▸ Theme.
    pub name: String,
    /// GitHub user name of its maker.
    pub author: String,
    /// The built-in look it is drawn over.
    pub base: String,
    pub css: String,
}

/// Check one theme file: `id` is its file name without `.css`.
///
/// # Errors
/// The first rule the file breaks.
pub fn check(id: &str, css: &str) -> Result<ThemeFile, String> {
    let word = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
    if id.is_empty() || id.len() > 32 || !id.chars().all(word) || id.starts_with('-') {
        return Err("the file name must be 1-32 of a-z, 0-9 and -, ending in .css".into());
    }
    if BUILT_IN.contains(&id) {
        return Err(format!("{id} is a built-in look: pick another file name"));
    }
    if css.len() > MAX_BYTES {
        return Err(format!("{} bytes: at most {MAX_BYTES}", css.len()));
    }
    // `<` could end the <style> tag the theme is put in; `\` can spell any word in CSS (`u\72l(`)
    for (c, why) in [('<', "write < in an image as %3C"), ('\\', "no CSS escapes")] {
        if css.contains(c) {
            return Err(format!("{c:?} is not allowed: {why}"));
        }
    }
    if let Some(c) = css.chars().find(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
        return Err(format!("control character {c:?}"));
    }
    let (name, author, base) = header(css)?;
    let rest = images(css)?.to_ascii_lowercase();
    if let Some(b) = BANNED.iter().find(|b| rest.contains(**b)) {
        return Err(format!("{b:?} is not allowed: a theme may not load anything (images only as data: URLs)"));
    }
    for (i, _) in rest.match_indices('@') {
        let r = &rest[i + 1..];
        if !AT_RULES.iter().any(|a| r.starts_with(a)) {
            return Err(format!(
                "@{}: only @media, @supports and @keyframes",
                r.split(|c: char| !c.is_ascii_alphanumeric() && c != '-').next().unwrap_or("")
            ));
        }
    }
    Ok(ThemeFile { id: id.into(), name, author, base, css: css.into() })
}

/// `name`, `author` and `base` from the comment the file starts with.
fn header(css: &str) -> Result<(String, String, String), String> {
    const NEED: &str = "start the file with /* name: ..., author: ..., base: classic or console */";
    let body = css.trim_start().strip_prefix("/*").and_then(|s| s.split_once("*/")).ok_or(NEED)?.0;
    let field = |key: &str| {
        body.lines()
            .filter_map(|l| l.trim().split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case(key))
            .map(|(_, v)| v.trim().to_string())
            .ok_or_else(|| format!("no {key}: line ({NEED})"))
    };
    let (name, author, base) = (field("name")?, field("author")?, field("base")?.to_ascii_lowercase());
    // these go into HTML attributes as they are: only characters that need no escaping there
    let shown = |c: char| c.is_ascii_alphanumeric() || " .-_!+".contains(c);
    if name.is_empty() || name.len() > 24 || !name.chars().all(shown) {
        return Err("name: 1-24 of A-Z, a-z, 0-9, space and . - _ ! +".into());
    }
    if author.is_empty() || author.len() > 39 || !author.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("author: your GitHub user name".into());
    }
    if !BASES.contains(&base.as_str()) {
        return Err("base: classic or console".into());
    }
    Ok((name, author, base))
}

/// The CSS with every `url(...)` checked and taken out. Strings and comments
/// are read as CSS reads them: a `url(` inside one is not an image but text,
/// checked (and refused) with the rest, so it cannot hide what follows it.
fn images(css: &str) -> Result<String, String> {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(c) = rest.chars().next() {
        let end = if let Some(comment) = rest.strip_prefix("/*") {
            comment.find("*/").map_or(rest.len(), |e| e + 4)
        } else if c == '"' || c == '\'' {
            // a string ends at its quote, or (in CSS) at a line end
            rest[1..].find([c, '\n', '\r', '\x0c']).map_or(rest.len(), |e| e + 2)
        } else if rest.get(..4).is_some_and(|w| w.eq_ignore_ascii_case("url(")) {
            let (inner, after) = url_arg(&rest[4..])?;
            let low = inner.to_ascii_lowercase();
            if let Some(svg) = low.strip_prefix("data:image/svg+xml,") {
                let svg = percent_decoded(svg).replace("http://www.w3.org/2000/svg", "");
                if let Some(b) =
                    BANNED_SVG.iter().find(|b| svg.contains(**b)).or_else(|| svg_handler(&svg).then_some(&"on...="))
                {
                    return Err(format!("{b:?} in an SVG image: pictures only"));
                }
            } else if !RASTER.iter().any(|r| {
                low.strip_prefix(r)
                    .is_some_and(|data| data.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)))
            }) {
                return Err(format!(
                    "url({}…): images only, as data:image/svg+xml,... or base64 png, gif, webp, jpeg",
                    inner.chars().take(24).collect::<String>()
                ));
            }
            out.push_str("none");
            rest = after;
            continue;
        } else {
            c.len_utf8()
        };
        out.push_str(&rest[..end]);
        rest = &rest[end..];
    }
    Ok(out)
}

/// What follows `url(`: the image's text and the CSS after its `)`.
fn url_arg(s: &str) -> Result<(&str, &str), String> {
    // CSS's own white space only: anything else is part of the url
    let ws = [' ', '\t', '\n', '\r', '\x0c'];
    let body = s.trim_start_matches(ws);
    let (inner, tail) = match body.chars().next() {
        Some(q @ ('"' | '\'')) => {
            let close = body[1..].find([q, '\n', '\r', '\x0c']).filter(|&e| body[1 + e..].starts_with(q));
            let close = close.ok_or("url( with an open string")?;
            (&body[1..=close], &body[close + 2..])
        }
        _ => {
            let end = body.find(|c: char| matches!(c, ')' | '"' | '\'' | '(') || ws.contains(&c));
            body.split_at(end.unwrap_or(body.len()))
        }
    };
    let tail = tail.trim_start_matches(ws).strip_prefix(')');
    Ok((inner, tail.ok_or("url(...) is not one image: write url(\"data:...\")")?))
}

/// `%3C` and the like turned back into their characters (lower case input).
fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex =
            b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match (b[i], hex) {
            (b'%', Some(v)) => {
                out.push(v.to_ascii_lowercase());
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// An event attribute (`onload=`) anywhere in the SVG.
fn svg_handler(svg: &str) -> bool {
    let s = svg.replace(|c: char| c.is_whitespace() || "/\"'".contains(c), " ");
    s.match_indices(" on").any(|(i, _)| {
        let after = &s[i + 3..];
        let rest = after.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        rest.len() < after.len() && rest.trim_start().starts_with('=')
    })
}

/// Every `*.css` in `dir`, checked, sorted by id.
///
/// # Errors
/// The file and the rule it breaks.
pub fn load_dir(dir: &Path) -> Result<Vec<ThemeFile>, String> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for e in entries {
        let path = e.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|x| x.to_str()) != Some("css") {
            continue;
        }
        let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let css = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        out.push(check(id, &css).map_err(|e| format!("theme {}: {e}", path.display()))?);
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// The Rust the apps include: `THEME_FILES`, a list of `ThemeSheet`s.
pub fn rust_source(themes: &[ThemeFile]) -> String {
    let mut o = String::from(
        "// Made by build.rs from gui/themes/*.css (gui/theme_check.rs).\npub const THEME_FILES: &[ThemeSheet] = &[\n",
    );
    for t in themes {
        let _ = writeln!(
            o,
            "    ThemeSheet {{ id: {:?}, name: {:?}, author: {:?}, base: {:?}, css: {:?} }},",
            t.id, t.name, t.author, t.base, t.css
        );
    }
    o.push_str("];\n");
    o
}

/// For a build script: check `../gui/themes` and write `$OUT_DIR/themes.rs`.
/// A theme that breaks a rule stops the build.
#[allow(dead_code)] // the tests in gui/mod.rs use the rest of this file only
pub fn build() {
    let dir = Path::new("../gui/themes");
    println!("cargo:rerun-if-changed=../gui/themes");
    println!("cargo:rerun-if-changed=../gui/theme_check.rs");
    println!("cargo:rerun-if-changed=build.rs");
    let themes = load_dir(dir).unwrap_or_else(|e| panic!("{e}"));
    let out = Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("themes.rs");
    std::fs::write(&out, rust_source(&themes)).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
}

// Also run on their own in CI, without Cargo:
// `rustc --edition 2024 --test gui/theme_check.rs -o theme-check && ./theme-check`
#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str = "/* name: Test Theme\n   author: someone\n   base: console\n*/\n";

    #[test]
    fn every_theme_file_passes() {
        // file!() is relative to where the compiler runs, and so is the test
        let dir = Path::new(file!()).with_file_name("themes");
        let files = load_dir(&dir).unwrap_or_else(|e| panic!("{e}"));
        assert!(files.iter().any(|t| t.id == "stinkyway" && t.author == "StinkWind"));
    }

    #[test]
    fn a_plain_theme_passes() {
        let css = format!(
            "{HEAD}:root[data-look] {{ --bg: #000; }}\n@media (max-width: 600px) {{ .top {{ gap: 2px; }} }}\n\
             .brand::before {{ background: url(\"data:image/svg+xml,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%3E%3C%2Fsvg%3E\"); }}\n\
             .x {{ background: url(data:image/png;base64,iVBORw0KGgo=); content: \"> \"; }}"
        );
        let t = check("test-theme", &css).unwrap();
        assert_eq!((t.name.as_str(), t.author.as_str(), t.base.as_str()), ("Test Theme", "someone", "console"));
    }

    #[test]
    fn what_a_theme_may_not_do() {
        let bad = [
            ("x", "@import \"https://evil.example/a.css\";", "load"),
            ("x", "@import 'a.css';", "@import"),
            ("x", ".a { background: url(https://evil.example/p.png); }", "images only"),
            ("x", ".a { background: url(/api/state); }", "images only"),
            ("x", ".a { background: url( 'data:text/html,hi' ); }", "images only"),
            ("x", ".a { background: image-set(\"a.png\" 1x); }", "image-set"),
            ("x", ".a { background: u\\72l(x); }", "escapes"),
            ("x", ".a { content: \"</style><script>alert(1)</script>\"; }", "'<'"),
            ("x", "@font-face { font-family: a; }", "@font-face"),
            (
                "x",
                ".a { background: url(data:image/svg+xml,%3Csvg%3E%3Cscript%3E%3C%2Fscript%3E%3C%2Fsvg%3E); }",
                "script",
            ),
            ("x", ".a { background: url(\"data:image/svg+xml,%3Csvg%20onload%3D%22x()%22%3E\"); }", "on...="),
            (
                "x",
                ".a { background: url(data:image/svg+xml,%3Csvg%3E%3Cimage%20href%3D%22https%3A%2F%2Fe.example%22%2F%3E); }",
                "://",
            ),
            ("x", ".a { background: url(data:image/svg+xml;base64,PHN2Zz4=); }", "images only"),
            ("x", ".a { width: expression(1); }", "expression"),
            // a url( in a string or a comment may not hide what follows it
            (
                "x",
                ".a { content: \"url(data:image/png;base64,\"; background: image-set(\"https://e.example/x.png\" 1x); } /* ) */",
                "may not load",
            ),
            ("x", "/* url(data:image/png;base64, */ @import \"https://e.example/x.css\"; /* ) */", "may not load"),
            ("x", ".a { content: 'url('data:image/svg+xml,;.b{x:image-set(y)}')'; }", "may not load"),
            ("x", ".a { background: url(\u{a0}\"data:image/svg+xml,x)};.b{x:image-set(y)}/*\")*/ }", "one image"),
            ("x", ".a { background: url(\"data:image/png;base64,AA\" x); }", "one image"),
            ("x", ".a { background: url(\"data:image/png;base64,A;b{}\"); }", "images only"),
            ("x", ".a { background: url(\"data:image/png;base64,AA); }", "open string"),
            ("classic", "", "built-in"),
            ("Bad Name", "", "file name"),
        ];
        for (id, css, why) in bad {
            let e = check(id, &format!("{HEAD}{css}")).unwrap_err();
            assert!(e.contains(why), "{css:?}: {e}");
        }
        for head in [
            "",
            "/* name: A\n author: b\n*/",
            "/* name: A<b\n author: b\n base: console */",
            "/* name: A\n author: b c\n base: console */",
            "/* name: A\n author: b\n base: milkyway */",
        ] {
            assert!(check("x", head).is_err(), "{head:?}");
        }
        assert!(check("x", &format!("{HEAD}{}", " ".repeat(MAX_BYTES))).is_err());
    }
}
