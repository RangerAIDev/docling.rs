//! ENG-5148: the Word paragraph id type.

use std::fmt;

/// A `w14:paraId`, held as its 4-byte number so a document keeps no `String`
/// per paragraph. Written (`Display`) as Word writes it: 8 upper-case hex
/// digits, leading zeros kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ParaId(u32);

impl ParaId {
    /// Word's exclusive upper bound for a paraId.
    const LIMIT: u32 = 0x8000_0000;

    /// Parse the canonical form only: 8 upper-case hex digits with
    /// `0 < id < 0x80000000`. Anything else is `None`, so an id that parses
    /// always prints back as the text it came from.
    pub fn parse(text: &str) -> Option<Self> {
        let canonical =
            text.len() == 8 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'));
        if !canonical {
            return None;
        }
        u32::from_str_radix(text, 16)
            .ok()
            .filter(|id| (1..Self::LIMIT).contains(id))
            .map(Self)
    }
}

impl fmt::Display for ParaId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:08X}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::ParaId;

    /// The text is the contract: what reads the map looks paragraphs up by
    /// the 8 characters in the Word file.
    #[test]
    fn prints_back_the_text_it_was_parsed_from() {
        for text in ["00000001", "0A2B3C4D", "7FFFFFFF"] {
            assert_eq!(ParaId::parse(text).unwrap().to_string(), text);
        }
    }

    #[test]
    fn refuses_any_other_form() {
        for text in [
            "",
            "00000000",
            "80000000",
            "FFFFFFFF",
            "0a2b3c4d",
            "A2B3C4D",
            "00A2B3C4D",
            "+A2B3C4D",
            "0x2B3C4D",
        ] {
            assert_eq!(ParaId::parse(text), None, "{text}");
        }
    }
}
