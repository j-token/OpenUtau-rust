#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UstFlag {
    pub key: String,
    pub value: i32,
}

impl std::fmt::Display for UstFlag {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}{}", self.key, self.value)
    }
}

/// Flags that take no value: they are complete as soon as they appear at the start of a key.
fn is_single_character_flag(c: char) -> bool {
    matches!(c, 'N' | 'e' | 'u')
}

/// Splits a UTAU flag string like `g-10Ny20Mt+40` into keyed values. `/` starts a plugin selector key.
pub fn parse_flags(text: &str) -> Vec<UstFlag> {
    let mut flags = Vec::new();
    let mut key = String::new();
    let mut value = String::new();
    let mut was_digit = false;
    let chars: Vec<char> = text.chars().collect();
    for i in 0..=chars.len() {
        let at_end = i == chars.len();
        if at_end || ((chars[i].is_alphabetic() || chars[i] == '/') && was_digit) {
            if !key.is_empty() {
                flags.push(UstFlag { key: std::mem::take(&mut key), value: value.parse().unwrap_or(0) });
            }
            key.clear();
            value.clear();
        }
        if at_end {
            break;
        }
        let c = chars[i];
        if c == '-' || c == '+' || c.is_ascii_digit() {
            value.push(c);
            was_digit = true;
        } else if c.is_alphabetic() || c == '/' {
            if key.is_empty() && is_single_character_flag(c) {
                flags.push(UstFlag { key: c.to_string(), value: 0 });
                continue;
            }
            key.push(c);
            was_digit = false;
        }
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flag(key: &str, value: i32) -> UstFlag {
        UstFlag { key: key.into(), value }
    }

    #[test]
    fn parses_values_and_valueless_n() {
        assert_eq!(parse_flags("g-10Ny20Y30Mt+40"), vec![flag("g", -10), flag("N", 0), flag("y", 20), flag("Y", 30), flag("Mt", 40)]);
    }

    #[test]
    fn plugin_selector_at_start() {
        assert_eq!(parse_flags("/1g10Mt-20"), vec![flag("/", 1), flag("g", 10), flag("Mt", -20)]);
    }

    #[test]
    fn plugin_selector_in_middle() {
        assert_eq!(parse_flags("g5/11t-10"), vec![flag("g", 5), flag("/", 11), flag("t", -10)]);
    }

    #[test]
    fn invalid_characters_are_skipped() {
        let flags = parse_flags(" ?=Mt5 uu!");

        assert_eq!(flags.len(), 3);
        assert_eq!(flags[0], flag("Mt", 5));
        assert_eq!(flags[1].key, "u");
        assert_eq!(flags[2].key, "u");
    }
}
