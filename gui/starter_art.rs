//! Embed bundled starter-pad PNGs as data URLs, keeping the page offline and
//! preserving the existing CSP. No extra dependency or HTTP endpoint.

use std::fmt::Write as _;

const ICONS: [&[u8]; 12] = [
    include_bytes!("../assets/starter-pack/icons/01-BananaSplit.png"),
    include_bytes!("../assets/starter-pack/icons/02-Fart.png"),
    include_bytes!("../assets/starter-pack/icons/03-Drum.png"),
    include_bytes!("../assets/starter-pack/icons/04-Crickets.png"),
    include_bytes!("../assets/starter-pack/icons/05-Clap.png"),
    include_bytes!("../assets/starter-pack/icons/06-Horn.png"),
    include_bytes!("../assets/starter-pack/icons/07-Wrong.png"),
    include_bytes!("../assets/starter-pack/icons/08-Record-Skip.png"),
    include_bytes!("../assets/starter-pack/icons/09-Flush.png"),
    include_bytes!("../assets/starter-pack/icons/10-Booo.png"),
    include_bytes!("../assets/starter-pack/icons/11-Chimp.png"),
    include_bytes!("../assets/starter-pack/icons/12-Censor.png"),
];

// Standard padded base64. Only trusted, compile-time PNG bytes are encoded.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let a = chunk[0];
        let b = chunk.get(1).copied().unwrap_or(0);
        let c = chunk.get(2).copied().unwrap_or(0);
        out.push(ALPHABET[(a >> 2) as usize] as char);
        out.push(ALPHABET[((a & 3) << 4 | b >> 4) as usize] as char);
        out.push(if chunk.len() > 1 { ALPHABET[((b & 15) << 2 | c >> 6) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { ALPHABET[(c & 63) as usize] as char } else { '=' });
    }
    out
}

pub(super) fn with_art(page: &str) -> String {
    let mut art = String::from("{");
    for (i, png) in ICONS.iter().enumerate() {
        if i > 0 {
            art.push(',');
        }
        // PNG IHDR width/height, validated by the tests below.
        let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
        let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
        let _ = write!(
            art,
            r#""stinkwind-starter-v1-{:02}":{{"src":"data:image/png;base64,{}","width":{},"height":{},"zoom":1,"x":0.5,"y":0.5}}"#,
            i + 1,
            base64(png),
            width,
            height
        );
    }
    art.push('}');
    page.replacen("/* STARTER_ART */ {}", &art, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_base64_vectors() {
        for (input, expected) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(input.as_bytes()), expected);
        }
    }

    #[test]
    fn page_contains_twelve_pngs() {
        let page = with_art("const starterArt = /* STARTER_ART */ {};");
        assert!(!page.contains("/* STARTER_ART */"));
        assert_eq!(page.matches("data:image/png;base64,").count(), 12);
        for (i, png) in ICONS.iter().enumerate() {
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
            assert_eq!(&png[12..16], b"IHDR");
            assert!(page.contains(&format!(r#""stinkwind-starter-v1-{:02}""#, i + 1)));
            assert!(page.contains(&base64(png)));
        }
    }
}
