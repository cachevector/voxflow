use voxflow_config::DictionaryEntry;

pub use voxflow_config::{
    DEFAULT_REWRITE_PROMPT as DEFAULT_CLEANUP_PROMPT,
    LEGACY_REWRITE_PROMPT as LEGACY_CLEANUP_PROMPT,
};

pub fn default_cleanup_prompt() -> &'static str {
    DEFAULT_CLEANUP_PROMPT
}

/// Spellings Whisper should prefer. Fed as `initial_prompt` so the decoder
/// is biased toward these tokens instead of common-English lookalikes.
const BUILTIN_TERMS: &[&str] = &[
    "handoff",
    "LeetCode",
    "Zellij",
    "Ghostty",
    "iTerm2",
    "Svelte",
    "Remotion",
    "Flutter",
    "Xcode",
    "TypeScript",
    "JavaScript",
    "GitHub",
    "GitLab",
    "VS Code",
    "Cursor",
    "Groq",
    "Whisper",
    "VoxFlow",
    "Tailwind",
    "React",
    "Next.js",
    "Tauri",
    "Rust",
    "SwiftUI",
    "TestFlight",
    "App Store",
    "pnpm",
    "Homebrew",
    "Neovim",
    "tmux",
    "Docker",
    "Postgres",
    "SQLite",
    "Kubernetes",
    "GraphQL",
    "WebSocket",
    "OAuth",
    "JSON",
    "YAML",
    "TOML",
];

/// Decoder prefix for whisper.cpp. Kept short — the prompt window is ~224 tokens.
pub fn whisper_initial_prompt(dictionary: &[DictionaryEntry]) -> String {
    let mut terms: Vec<String> = BUILTIN_TERMS.iter().map(|s| (*s).to_string()).collect();
    for entry in dictionary {
        let preferred = entry.replacement.as_deref().unwrap_or(&entry.term);
        let preferred = preferred.trim();
        if preferred.is_empty() {
            continue;
        }
        if !terms.iter().any(|t| t.eq_ignore_ascii_case(preferred)) {
            terms.push(preferred.to_string());
        }
    }
    format!(
        "Software engineering dictation. Vocabulary: {}.",
        terms.join(", ")
    )
}

/// Extra system-prompt block so the rewrite model sees both preferred spellings
/// and the Whisper mistakes it should undo.
pub fn rewrite_vocab_suffix(dictionary: &[DictionaryEntry]) -> String {
    let mut lines = vec![
        "You are cleaning speech from a software engineer. Whisper often splits or misspells technical terms. Repair those when the intended term is clear from context.".to_string(),
        "Examples: \"hand of\"/\"hand off\" → handoff (transferring work, not a literal hand); \"lead code\"/\"leet code\" → LeetCode; \"zelich\" → Zellij; \"ghosty\" → Ghostty; \"swelt\" → Svelte; \"emotion video\" (when about code) → Remotion.".to_string(),
        format!("Prefer these spellings when they fit: {}.", BUILTIN_TERMS.join(", ")),
    ];

    let user_terms: Vec<&str> = dictionary
        .iter()
        .map(|e| e.replacement.as_deref().unwrap_or(&e.term))
        .filter(|t| !t.trim().is_empty())
        .collect();
    if !user_terms.is_empty() {
        lines.push(format!(
            "Also prefer these user vocabulary terms: {}.",
            user_terms.join(", ")
        ));
    }

    lines.join(" ")
}

/// Applies built-in high-confidence phrase fixes, then the user's dictionary
/// replacements. Terms without a replacement are vocab-only (Whisper/rewrite).
pub fn apply_vocabulary(text: &str, dictionary: &[DictionaryEntry]) -> String {
    let pairs = dictionary
        .iter()
        .flat_map(|entry| {
            let canonical = entry.replacement.as_deref().unwrap_or(&entry.term);
            [
                (entry.term.clone(), canonical.to_string()),
                (canonical.to_string(), canonical.to_string()),
            ]
        })
        .collect::<Vec<_>>();
    apply_phrase_replacements(text, &pairs)
}

/// Choose the longest valid whole-word rule at each input position. Output is
/// never scanned again, so user rules cannot cascade or corrupt each other.
pub fn apply_phrase_replacements(text: &str, pairs: &[(String, String)]) -> String {
    use regex::{escape, RegexBuilder};
    let mut ordered = pairs
        .iter()
        .filter(|(from, to)| !from.trim().is_empty() && !to.trim().is_empty())
        .collect::<Vec<_>>();
    ordered.sort_by_key(|p| std::cmp::Reverse(p.0.chars().count()));
    let rules = ordered
        .into_iter()
        .filter_map(|(from, to)| {
            let pattern = format!(
                "^(?:{})",
                from.split_whitespace()
                    .map(escape)
                    .collect::<Vec<_>>()
                    .join(r"\s+")
            );
            RegexBuilder::new(&pattern)
                .case_insensitive(true)
                .build()
                .ok()
                .map(|regex| (regex, to))
        })
        .collect::<Vec<_>>();
    let word = |c: char| {
        c.is_alphanumeric() || c == '_' || unicode_normalization::char::is_combining_mark(c)
    };
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    while cursor < text.len() {
        if !text[..cursor].chars().next_back().is_some_and(word) {
            if let Some((end, replacement)) = rules.iter().find_map(|(regex, replacement)| {
                let found = regex.find(&text[cursor..])?;
                let end = cursor + found.end();
                (!text[end..].chars().next().is_some_and(word)).then_some((end, replacement))
            }) {
                out.push_str(replacement);
                cursor = end;
                continue;
            }
        }
        let character = text[cursor..].chars().next().unwrap();
        out.push(character);
        cursor += character.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whisper_prompt_includes_builtin_and_user_terms() {
        let dict = vec![DictionaryEntry {
            term: "mass syntax".into(),
            replacement: Some("Masked Syntax".into()),
        }];
        let prompt = whisper_initial_prompt(&dict);
        assert!(prompt.contains("handoff"));
        assert!(prompt.contains("LeetCode"));
        assert!(prompt.contains("Masked Syntax"));
    }

    #[test]
    fn unconfirmed_corrections_preserve_wording() {
        let out = apply_vocabulary("practice these from lead code only", &[]);
        assert_eq!(out, "practice these from lead code only");

        let out = apply_vocabulary("I use leet code daily", &[]);
        assert_eq!(out, "I use leet code daily");
    }

    #[test]
    fn does_not_touch_hand_of() {
        // Ambiguous English — must not become "handoff" via hard replace.
        let out = apply_vocabulary("the hand of the king", &[]);
        assert_eq!(out, "the hand of the king");
    }

    #[test]
    fn user_dictionary_replaces_phrase() {
        let dict = vec![DictionaryEntry {
            term: "mass syntax".into(),
            replacement: Some("Masked Syntax".into()),
        }];
        let out = apply_vocabulary("repo of mass syntax is private", &dict);
        assert_eq!(out, "repo of Masked Syntax is private");
    }

    #[test]
    fn dictionary_term_canonicalizes_case() {
        let dict = vec![DictionaryEntry {
            term: "handoff".into(),
            replacement: None,
        }];
        let out = apply_vocabulary("do the HANDOFF now", &dict);
        assert_eq!(out, "do the handoff now");
    }

    #[test]
    fn replacement_is_case_insensitive_and_bounded() {
        let dict = vec![DictionaryEntry {
            term: "swelt".into(),
            replacement: Some("Svelte".into()),
        }];
        let out = apply_vocabulary("SWELT and swelter", &dict);
        assert_eq!(out, "Svelte and swelter");
    }

    #[test]
    fn replacements_never_cascade_and_respect_unicode_boundaries() {
        let pairs = vec![
            ("alpha".into(), "beta".into()),
            ("beta".into(), "gamma".into()),
        ];
        assert_eq!(
            apply_phrase_replacements("alpha beta", &pairs),
            "beta gamma"
        );
        assert_eq!(
            apply_phrase_replacements("éalpha alpha", &pairs),
            "éalpha beta"
        );
    }

    #[test]
    fn rewrite_suffix_mentions_user_vocab() {
        let dict = vec![DictionaryEntry {
            term: "gentle loop".into(),
            replacement: Some("Gentle Loop".into()),
        }];
        let suffix = rewrite_vocab_suffix(&dict);
        assert!(suffix.contains("Gentle Loop"));
        assert!(suffix.contains("handoff"));
    }
}
