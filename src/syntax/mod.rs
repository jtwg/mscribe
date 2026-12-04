//! Highlighting rules GPUI Kit leaves out.
//!
//! GPUI Kit 0.12 registers the Swift, C#, CMake and Protocol Buffers grammars
//! with empty highlighting rules, so those files parse but aren't coloured.
//! Their grammar packages ship the rules; this registers them. (GraphQL's
//! package has none, so GraphQL stays uncoloured.)

use gpui_kit::component::highlighter::{LanguageConfig, LanguageRegistry};

/// Rules carried in mscribe because tree-sitter-proto doesn't export them.
const PROTO_HIGHLIGHTS: &str = include_str!("proto-highlights.scm");

/// The grammars to fix: (name, grammar, highlighting rules).
fn missing() -> Vec<(&'static str, tree_sitter::Language, &'static str)> {
    vec![
        ("swift", tree_sitter_swift::LANGUAGE.into(), tree_sitter_swift::HIGHLIGHTS_QUERY),
        ("csharp", tree_sitter_c_sharp::LANGUAGE.into(), tree_sitter_c_sharp::HIGHLIGHTS_QUERY),
        ("cmake", tree_sitter_cmake::LANGUAGE.into(), tree_sitter_cmake::HIGHLIGHTS_QUERY),
        ("proto", tree_sitter_proto::LANGUAGE.into(), PROTO_HIGHLIGHTS),
    ]
}

/// Register the missing rules. Call once at startup, after GPUI Kit's init.
pub fn register_missing_highlights() {
    let registry = LanguageRegistry::singleton();
    for (name, language, highlights) in missing() {
        registry.register(name, &LanguageConfig::new(name, language, vec![], highlights, "", ""));
    }
}

#[cfg(test)]
mod tests {
    use super::missing;

    /// Every rule set must be valid for its grammar version: invalid rules
    /// would quietly leave the language uncoloured.
    #[test]
    fn rules_compile_against_their_grammars() {
        for (name, language, highlights) in missing() {
            let query = tree_sitter::Query::new(&language, highlights)
                .unwrap_or_else(|e| panic!("{name} highlighting rules don't compile: {e}"));
            assert!(query.capture_names().len() > 5, "{name} has hardly any rules");
            assert!(
                query.capture_names().iter().any(|c| c.starts_with("keyword") || c.starts_with("string")),
                "{name} rules don't cover keywords or strings"
            );
        }
    }
}
