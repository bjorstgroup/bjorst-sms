//! What a text message is, whichever provider carries it: the characters it
//! may hold, the parts a provider charges for, and the number it goes to.

/// The characters of the GSM alphabet that [`plain`] leaves alone, letters and
/// digits aside. One character outside it makes the whole text Unicode, and a
/// part then holds 70 characters and not 160.
const GSM_MARKS: &str = "@£$¥\n\r_ !\"#¤%&'()*+,-./:;<=>?¡§¿ÄÖÑÜäöñüàèéùìòÇØøÅåÆæßÉΔΦΓΛΩΠΨΣΘΞ";
/// In the alphabet, but each takes the room of two.
const GSM_DOUBLE: &str = "^{}\\[~]|€";

/// `text` written so that it stays in the GSM alphabet where it can: `₦`
/// becomes `NGN `, curly quotes and long dashes become plain ones, and a
/// letter loses its accent or its dot (`Ọlá` is `Ola`).
#[must_use]
pub fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '₦' => out.push_str("NGN "),
            '‘' | '’' | 'ʼ' => out.push('\''),
            '“' | '”' => out.push('"'),
            '–' | '—' | '‑' => out.push('-'),
            '…' => out.push_str("..."),
            '\u{a0}' | '\u{202f}' | '\t' => out.push(' '),
            '\u{300}'..='\u{36f}' => {}
            'à' | 'á' | 'â' | 'ã' | 'ā' | 'ǎ' | 'ạ' => out.push('a'),
            'À' | 'Á' | 'Â' | 'Ã' | 'Ā' | 'Ǎ' | 'Ạ' => out.push('A'),
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ě' | 'ẹ' => out.push('e'),
            'È' | 'É' | 'Ê' | 'Ë' | 'Ē' | 'Ě' | 'Ẹ' => out.push('E'),
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ǐ' | 'ị' => out.push('i'),
            'Ì' | 'Í' | 'Î' | 'Ï' | 'Ī' | 'Ǐ' | 'Ị' => out.push('I'),
            'ò' | 'ó' | 'ô' | 'õ' | 'ō' | 'ǒ' | 'ọ' => out.push('o'),
            'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ō' | 'Ǒ' | 'Ọ' => out.push('O'),
            'ù' | 'ú' | 'û' | 'ū' | 'ǔ' | 'ụ' => out.push('u'),
            'Ù' | 'Ú' | 'Û' | 'Ū' | 'Ǔ' | 'Ụ' => out.push('U'),
            'ṣ' | 'ş' | 'š' => out.push('s'),
            'Ṣ' | 'Ş' | 'Š' => out.push('S'),
            'ń' | 'ǹ' | 'ṅ' | 'ņ' => out.push('n'),
            'Ń' | 'Ǹ' | 'Ṅ' | 'Ņ' => out.push('N'),
            'ḿ' => out.push('m'),
            'Ḿ' => out.push('M'),
            'ḥ' => out.push('h'),
            'Ḥ' => out.push('H'),
            'ɓ' => out.push('b'),
            'Ɓ' => out.push('B'),
            'ɗ' => out.push('d'),
            'Ɗ' => out.push('D'),
            'ƙ' => out.push('k'),
            'Ƙ' => out.push('K'),
            'ƴ' => out.push('y'),
            'Ƴ' => out.push('Y'),
            'ç' => out.push('c'),
            _ => out.push(c),
        }
    }
    out
}

/// The room each character takes in the GSM alphabet, or `None` when one is
/// outside it.
fn gsm(text: &str) -> Option<Vec<usize>> {
    text.chars()
        .map(|c| match c {
            _ if c.is_ascii_alphanumeric() || GSM_MARKS.contains(c) => Some(1),
            _ if GSM_DOUBLE.contains(c) => Some(2),
            _ => None,
        })
        .collect()
}

/// Whether one character makes the whole `text` Unicode, with 70 to a part.
#[must_use]
pub fn is_unicode(text: &str) -> bool {
    gsm(text).is_none()
}

/// How many parts a provider charges `text` as; an empty text is one.
#[must_use]
pub fn parts(text: &str) -> u16 {
    let (sizes, alone, joined) = match gsm(text) {
        Some(sizes) => (sizes, 160, 153),
        None => (text.chars().map(char::len_utf16).collect(), 70, 67),
    };
    if sizes.iter().sum::<usize>() <= alone {
        return 1;
    }
    // A character is never split between two parts, so a part can end short.
    let (mut parts, mut used) = (1_u16, 0);
    for size in sizes {
        if used + size > joined {
            parts = parts.saturating_add(1);
            used = 0;
        }
        used += size;
    }
    parts
}

/// A Nigerian mobile number as `234XXXXXXXXXX`, however it was typed, or
/// `None` for anything else, a landline and a foreign number included.
#[must_use]
pub fn mobile(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed
        .chars()
        .any(|c| !(c.is_ascii_digit() || " +-().\u{a0}".contains(c)))
    {
        return None;
    }
    let digits: String = typed.chars().filter(char::is_ascii_digit).collect();
    let digits = digits.strip_prefix("00").unwrap_or(&digits);
    let local = match digits.strip_prefix("234") {
        Some(rest) if rest.len() >= 10 => rest.strip_prefix('0').unwrap_or(rest),
        _ if typed.starts_with('+') => return None,
        _ => digits.strip_prefix('0').unwrap_or(digits),
    };
    let bytes = local.as_bytes();
    (bytes.len() == 10 && matches!(bytes[0], b'7'..=b'9') && matches!(bytes[1], b'0' | b'1'))
        .then(|| format!("234{local}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_counted_as_a_provider_charges_it() {
        assert_eq!(parts(""), 1);
        assert_eq!(parts(&"a".repeat(160)), 1);
        assert_eq!(parts(&"a".repeat(161)), 2);
        assert_eq!(parts(&"a".repeat(306)), 2);
        assert_eq!(parts(&"a".repeat(307)), 3);
        // One bracket takes the room of two letters.
        assert_eq!(parts(&format!("[{}", "a".repeat(159))), 2);
        // And is never split between two parts.
        let a = "a".repeat(152);
        assert_eq!(parts(&format!("{a}b{a}b")), 2);
        assert_eq!(parts(&format!("{a}[{a}")), 3);
        let o = "ọ".repeat(66);
        assert_eq!(parts(&format!("{o}😀{o}")), 3);
    }

    #[test]
    fn one_naira_sign_shortens_every_part() {
        let text = format!("₦{}", "a".repeat(69));
        assert!(is_unicode(&text) && !is_unicode("£5 for Zoé [today]"));
        assert_eq!(parts(&text), 1);
        assert_eq!(parts(&format!("{text}a")), 2);
        assert_eq!(parts(&plain(&format!("₦{}", "a".repeat(156)))), 1);
    }

    #[test]
    fn names_and_money_are_written_plainly() {
        assert_eq!(
            plain("Ọláṣùbọ̀mí owes ₦45,000 – today’s"),
            "Olasubomi owes NGN 45,000 - today's"
        );
        assert_eq!(plain("Ɗanladi Ƙasim, Nkechị"), "Danladi Kasim, Nkechi");
    }

    #[test]
    fn a_mobile_number_reads_the_same_however_it_was_typed() {
        for typed in [
            "08031234567",
            "0803 123 4567",
            "+234 803 123 4567",
            "2348031234567",
            "+234 (0)803-123-4567",
            "002348031234567",
            "8031234567",
        ] {
            assert_eq!(mobile(typed).as_deref(), Some("2348031234567"), "{typed}");
        }
    }

    #[test]
    fn what_is_not_a_nigerian_mobile_number_is_refused() {
        for typed in [
            "",
            "none",
            "01 234 5678",
            "0803123456",
            "080312345678",
            "+447911123456",
            "+18031234567",
            "08031234567 / 08055555555",
            "0803123456x",
        ] {
            assert_eq!(mobile(typed), None, "{typed}");
        }
    }
}
