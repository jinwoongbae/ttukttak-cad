//! Typing a command with the Korean IME on gives Hangul instead of Latin
//! letters ("L" -> "ㅣ", "CO" -> "채"). This maps such text back to the
//! keys of a standard 2-set (두벌식) keyboard so commands work either way.

const INITIAL: [&str; 19] = ["r", "R", "s", "e", "E", "f", "a", "q", "Q", "t", "T", "d", "w", "W", "c", "z", "x", "v", "g"];
const MEDIAL: [&str; 21] = ["k", "o", "i", "O", "j", "p", "u", "P", "h", "hk", "ho", "hl", "y", "n", "nj", "np", "nl", "b", "m", "ml", "l"];
const FINAL: [&str; 28] = [
    "", "r", "R", "rt", "s", "sw", "sg", "e", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a", "q", "qt", "t", "T", "d", "w", "c", "z", "x", "v", "g",
];

/// Compatibility jamo (U+3131..U+3163) in order.
const JAMO: [&str; 51] = [
    "r", "R", "rt", "s", "sw", "sg", "e", "E", "f", "fr", "fa", "fq", "ft", "fx", "fv", "fg", "a", "q", "Q", "qt", "t", "T", "d", "w", "W", "c", "z", "x", "v",
    "g", "k", "o", "i", "O", "j", "p", "u", "P", "h", "hk", "ho", "hl", "y", "n", "nj", "np", "nl", "b", "m", "ml", "l",
];

/// Keys that would have produced `text` on a 2-set keyboard, upper-cased.
/// Returns None when the text contains no Hangul.
pub fn to_keys(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut any = false;
    for ch in text.chars() {
        let c = ch as u32;
        if (0xAC00..=0xD7A3).contains(&c) {
            let i = c - 0xAC00;
            out.push_str(INITIAL[(i / 588) as usize]);
            out.push_str(MEDIAL[((i % 588) / 28) as usize]);
            out.push_str(FINAL[(i % 28) as usize]);
            any = true;
        } else if (0x3131..=0x3163).contains(&c) {
            out.push_str(JAMO[(c - 0x3131) as usize]);
            any = true;
        } else {
            out.push(ch);
        }
    }
    any.then(|| out.to_uppercase())
}

#[cfg(test)]
mod tests {
    use super::to_keys;

    #[test]
    fn maps_ime_text_back_to_keys() {
        assert_eq!(to_keys("ㅣ").as_deref(), Some("L"));
        assert_eq!(to_keys("채").as_deref(), Some("CO"));
        assert_eq!(to_keys("ㅔㅣ").as_deref(), Some("PL"));
        assert_eq!(to_keys("ㄱㄷㅊ").as_deref(), Some("REC"));
        assert_eq!(to_keys("ㅡ").as_deref(), Some("M"));
        assert_eq!(to_keys("ㅠㅐㅌ").as_deref(), Some("BOX"));
        assert_eq!(to_keys("L"), None);
    }
}
