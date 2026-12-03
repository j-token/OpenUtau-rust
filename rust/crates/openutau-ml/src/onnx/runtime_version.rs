/// C# `OnnxRuntimeVersion.IsAtLeast`: whether `version` is at least `major.minor`. Pre-release and
/// build suffixes are ignored; a string that is not 2 to 4 numeric components never passes.
pub fn is_at_least(version: &str, major: u32, minor: u32) -> bool {
    let numeric: String = version.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let components: Option<Vec<u32>> = numeric.split('.').map(|part| part.parse::<i32>().ok().map(|v| v as u32)).collect();
    let Some(components) = components.filter(|c| (2..=4).contains(&c.len())) else {
        return false;
    };
    components[0] > major || (components[0] == major && components[1] >= minor)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_follows_the_plugin_abi() {
        let cases = [
            ("1.30.0", true),
            ("1.31.0", true),
            ("1.30", true),
            ("1.30.0-rc.1", true),
            ("1.31.0.5", true),
            ("2.0.0", true),
            ("1.29.1", false),
            ("1.27.1", false),
            ("1.25.1", false),
            ("1.24.4", false),
            ("1.23.0", false),
            ("", false),
            ("   ", false),
            ("unknown", false),
            ("1", false),
        ];

        for (version, expected) in cases {
            assert_eq!(is_at_least(version, 1, 30), expected, "{version:?}");
        }
    }

    #[test]
    fn gate_is_inclusive_of_the_target_version() {
        assert!(is_at_least("1.30.0", 1, 30));
        assert!(!is_at_least("1.30.0", 1, 31));
    }
}
