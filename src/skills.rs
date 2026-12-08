//! Skill versions: which text a skill put into context, identified by a hash of that text.
//!
//! Claude Code writes a digest per skill in the `skill_listing` attachment, but it covers the
//! listing entry (name and description), not the body: editing only a SKILL.md body leaves it
//! unchanged. So ccstats hashes the body the model actually received, from the `isMeta` user
//! message that follows a Skill call. See docs/skill-versions.md.

use sha2::{Digest, Sha256};

/// Hex characters of the SHA-256 kept as the version id. 12 is enough to tell versions apart
/// on one machine and short enough to show in a status line.
pub const HASH_LEN: usize = 12;

/// One skill load: what was loaded, when, and how big it was.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SkillLoad {
    /// The skill name as the Skill call gave it, e.g. `dataviz` or `anthropic-skills:docx`.
    pub name: String,
    /// The version id: the first HASH_LEN hex characters of the SHA-256 of the normalised body.
    pub hash: String,
    /// The number of model calls before the load: the load rides along on calls from here on.
    pub call: usize,
    /// Estimated tokens of the body.
    pub tokens: i64,
    /// Epoch seconds of the load.
    pub ts: f64,
    /// The normalised body, kept so the report can store it by hash and diff versions.
    pub body: String,
}

/// The body without what changes between runs of the same skill text.
///
/// - The first line, `Base directory for this skill: <path>`, holds a temporary directory and,
///   for bundled skills, the Claude Code version. The same text would hash differently per run.
/// - A trailing `ARGUMENTS: <args>` block is the call's input, not the skill.
/// - Trailing whitespace.
pub fn normalise(text: &str, args: Option<&str>) -> String {
    let mut body = text;
    if let Some(rest) = body.strip_prefix("Base directory for this skill:") {
        body = rest.split_once('\n').map_or("", |(_, r)| r);
    }
    let mut body = body.trim_start_matches('\n').trim_end();
    if let Some(a) = args.map(str::trim).filter(|a| !a.is_empty()) {
        let tail = format!("ARGUMENTS: {a}");
        if let Some(head) = body.strip_suffix(tail.as_str()) {
            body = head.trim_end();
        }
    }
    body.to_string()
}

/// The version id of a normalised body.
pub fn hash(body: &str) -> String {
    let digest = Sha256::digest(body.as_bytes());
    let mut hex = String::with_capacity(64);
    for b in digest {
        hex.push_str(&format!("{b:02x}"));
    }
    hex.truncate(HASH_LEN);
    hex
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_directory_line_does_not_change_the_version() {
        let a = "Base directory for this skill: /tmp/bundled-skills/2.1.335/aaa/dataviz\n\n# Data\n\nBody.\n";
        let b = "Base directory for this skill: /tmp/bundled-skills/2.1.336/bbb/dataviz\n\n# Data\n\nBody.";
        assert_eq!(normalise(a, None), "# Data\n\nBody.");
        assert_eq!(hash(&normalise(a, None)), hash(&normalise(b, None)));
    }

    #[test]
    fn a_body_edit_changes_the_version() {
        let a = normalise("# Skill\n\nBody version one.", None);
        let b = normalise("# Skill\n\nBody version two.", None);
        assert_ne!(hash(&a), hash(&b));
        assert_eq!(hash(&a).len(), HASH_LEN);
    }

    #[test]
    fn arguments_are_not_part_of_the_version() {
        let with = "# Skill\n\nBody.\n\nARGUMENTS: fix the footer";
        assert_eq!(normalise(with, Some("fix the footer")), "# Skill\n\nBody.");
        // Without matching args the text is kept as it is.
        assert_eq!(normalise(with, Some("other")), with);
    }

    #[test]
    fn hash_is_sha256() {
        // sha256("") = e3b0c44298fc1c149afbf4c8996fb924...
        assert_eq!(hash(""), "e3b0c44298fc");
    }
}
