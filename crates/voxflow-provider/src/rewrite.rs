use crate::vocab::{self, DEFAULT_CLEANUP_PROMPT, LEGACY_CLEANUP_PROMPT};
use voxflow_config::{DictionaryEntry, OutputMode, RewritePolicy};

pub fn should_cloud_rewrite(policy: RewritePolicy, mode: OutputMode, text: &str) -> bool {
    match policy {
        RewritePolicy::Off => false,
        RewritePolicy::Always => true,
        RewritePolicy::Adaptive => {
            if matches!(mode, OutputMode::TerminalSafe | OutputMode::CodePreserve) {
                return false;
            }
            matches!(mode, OutputMode::Email | OutputMode::Markdown)
                || contains_spoken_disfluency(text)
                || contains_repeated_short_span(text)
        }
    }
}

pub fn rewritten_output_is_safe(
    original: &str,
    rewritten: &str,
    mode: OutputMode,
    dictionary: &[DictionaryEntry],
) -> bool {
    let original = original.trim();
    let rewritten = rewritten.trim();
    if rewritten.is_empty() || original.is_empty() {
        return false;
    }
    let ratio = rewritten.chars().count() as f32 / original.chars().count() as f32;
    let (minimum, maximum) = if matches!(mode, OutputMode::Email | OutputMode::Markdown) {
        (0.5, 1.8)
    } else {
        (0.6, 1.4)
    };
    if !(minimum..=maximum).contains(&ratio) {
        return false;
    }
    let original_numbers = numeric_values(original);
    let rewritten_numbers = numeric_values(rewritten);
    if original_numbers != rewritten_numbers {
        return false;
    }
    dictionary.iter().all(|entry| {
        let canonical = entry.replacement.as_deref().unwrap_or(&entry.term);
        !contains_case_insensitive(original, canonical)
            || contains_case_insensitive(rewritten, canonical)
    })
}

fn contains_spoken_disfluency(text: &str) -> bool {
    let normalized = format!(
        " {} ",
        text.to_lowercase()
            .replace(|c: char| !c.is_alphanumeric() && c != '\'', " ")
    );
    [
        " um ",
        " uh ",
        " hmm ",
        " er ",
        " i mean ",
        " actually no ",
        " scratch that ",
        " sorry ",
        " rather ",
        " let me rephrase ",
    ]
    .iter()
    .any(|needle| normalized.contains(needle))
}

fn contains_repeated_short_span(text: &str) -> bool {
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric())
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect();
    for width in 1..=3 {
        if words.len() < width * 2 {
            continue;
        }
        for start in 0..=words.len() - width * 2 {
            if words[start..start + width] == words[start + width..start + width * 2] {
                return true;
            }
        }
    }
    false
}

fn numeric_values(text: &str) -> Vec<String> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == ','))
        .filter(|value| value.chars().any(|c| c.is_ascii_digit()))
        .map(|value| value.to_string())
        .collect()
}

fn contains_case_insensitive(haystack: &str, needle: &str) -> bool {
    haystack.to_lowercase().contains(&needle.to_lowercase())
}

/// Default system prompt for the Groq cleanup pass.
pub fn default_cleanup_prompt() -> &'static str {
    vocab::default_cleanup_prompt()
}

/// Cheap, local, rule-based normalization applied before the AI rewrite pass
/// (and as the only cleanup when the rewrite pass is disabled or fails).
pub fn apply_rules(text: &str, mode: OutputMode) -> String {
    match mode {
        OutputMode::PlainText | OutputMode::TerminalSafe => text
            .replace(['\u{201c}', '\u{201d}'], "\"")
            .replace(['\u{2018}', '\u{2019}'], "'"),
        OutputMode::Casual => text.trim().to_string(),
        OutputMode::CodePreserve => text.to_string(),
        _ => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                return String::new();
            }
            trimmed.to_string()
        }
    }
}

/// Sentence-level cleanup applied to every dictation, even when the AI rewrite
/// pass is disabled or unavailable. This is what makes raw Whisper output read
/// like written text: it capitalizes the first letter, ends the utterance with
/// the right terminal punctuation (`?` when it looks like a question, `.`
/// otherwise), and appends a single trailing space so two consecutive
/// dictations don't collide into one run-on word.
///
/// Modes that carry literal payloads — code and terminal commands — are left
/// untouched, since a stray period or capital would corrupt them.
pub fn finalize_text(text: &str, mode: OutputMode) -> String {
    if matches!(mode, OutputMode::CodePreserve | OutputMode::TerminalSafe) {
        return text.to_string();
    }

    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // The recognizer owns punctuation and casing. Preserve wording and literal payloads.
    format!("{trimmed} ")
}

/// Builds the system prompt sent to the AI rewrite call, layering per-app
/// output-mode guidance and technical-vocabulary repair on top of the user's
/// base rewrite prompt.
pub fn system_prompt_for_mode(
    mode: OutputMode,
    base_prompt: &str,
    dictionary: &[DictionaryEntry],
) -> String {
    // Old installs still have the grammar-only default saved. Swap it for the
    // vocab-aware prompt so "Do NOT change meaning" does not block LeetCode.
    let base = if base_prompt.trim() == LEGACY_CLEANUP_PROMPT {
        DEFAULT_CLEANUP_PROMPT
    } else {
        base_prompt
    };

    let suffix = match mode {
        OutputMode::CodePreserve => {
            "Preserve variable names, identifiers, and code as dictated. Still repair well-known product and platform names that speech-to-text split or misspelled. Do not over-capitalize ordinary words."
        }
        OutputMode::TerminalSafe => {
            "Output plain text only. No smart quotes, no markdown, no formatting. Never add a trailing command or instruction to execute anything."
        }
        OutputMode::Casual => "Keep a casual, short tone suitable for chat.",
        OutputMode::Email => "Use a professional tone with clean punctuation.",
        OutputMode::Markdown => "Format using markdown: headings, bullets, or todo items where natural.",
        OutputMode::PlainText | OutputMode::Balanced => "",
    };

    let vocab = vocab::rewrite_vocab_suffix(dictionary);

    let mut parts = vec![base.to_string()];
    if !suffix.is_empty() {
        parts.push(suffix.to_string());
    }
    parts.push(vocab);
    parts.join("\n\n")
}

pub fn apply_snippets(text: &str, snippets: &[voxflow_config::Snippet]) -> String {
    snippets
        .iter()
        .find(|s| s.trigger.trim().eq_ignore_ascii_case(text.trim()))
        .map(|s| s.expansion.clone())
        .unwrap_or_else(|| text.to_string())
}

pub fn apply_dictionary(text: &str, dictionary: &[voxflow_config::DictionaryEntry]) -> String {
    vocab::apply_vocabulary(text, dictionary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_safe_quotes() {
        let out = apply_rules("\u{201c}hello\u{201d}", OutputMode::TerminalSafe);
        assert!(out.contains('"'));
    }

    #[test]
    fn code_preserve_is_untouched() {
        let out = apply_rules("let x = foo();", OutputMode::CodePreserve);
        assert_eq!(out, "let x = foo();");
    }

    #[test]
    fn faithful_output_preserves_case_numbers_and_negations() {
        assert_eq!(
            finalize_text("do not deploy build 42", OutputMode::Balanced),
            "do not deploy build 42 "
        );
        assert_eq!(
            finalize_text("what I meant was", OutputMode::Balanced),
            "what I meant was "
        );
        assert_eq!(finalize_text("ls -la", OutputMode::TerminalSafe), "ls -la");
        assert_eq!(
            finalize_text("let x = 1", OutputMode::CodePreserve),
            "let x = 1"
        );
    }

    #[test]
    fn system_prompt_upgrades_legacy_and_adds_vocab() {
        let prompt = system_prompt_for_mode(OutputMode::Balanced, LEGACY_CLEANUP_PROMPT, &[]);
        assert!(prompt.contains("Repair technical terms"));
        assert!(prompt.contains("LeetCode"));
        assert!(!prompt.contains("Do NOT change meaning"));
    }

    #[test]
    fn system_prompt_code_preserve_still_repairs_products() {
        let prompt = system_prompt_for_mode(OutputMode::CodePreserve, DEFAULT_CLEANUP_PROMPT, &[]);
        assert!(prompt.contains("Still repair well-known product"));
    }

    #[test]
    fn dictionary_does_not_guess_unconfirmed_names() {
        assert_eq!(
            apply_dictionary("topics from lead code only", &[]),
            "topics from lead code only"
        );
    }

    #[test]
    fn adaptive_rewrite_is_selective_and_never_touches_literal_modes() {
        assert!(!should_cloud_rewrite(
            RewritePolicy::Adaptive,
            OutputMode::Balanced,
            "ship this today"
        ));
        assert!(should_cloud_rewrite(
            RewritePolicy::Adaptive,
            OutputMode::Email,
            "ship this today"
        ));
        assert!(should_cloud_rewrite(
            RewritePolicy::Adaptive,
            OutputMode::Balanced,
            "um ship this"
        ));
        assert!(!should_cloud_rewrite(
            RewritePolicy::Adaptive,
            OutputMode::CodePreserve,
            "um let let x"
        ));
    }

    #[test]
    fn unsafe_rewrites_are_rejected() {
        let dictionary = vec![DictionaryEntry {
            term: "lead code".into(),
            replacement: Some("LeetCode".into()),
        }];
        assert!(!rewritten_output_is_safe(
            "LeetCode problem 42",
            "Problem 43",
            OutputMode::Balanced,
            &dictionary
        ));
        assert!(rewritten_output_is_safe(
            "LeetCode problem 42",
            "The LeetCode problem 42",
            OutputMode::Balanced,
            &dictionary
        ));
    }
}
