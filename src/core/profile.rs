//! Native `config preferences` profile-declaration bridge between `core::syntax` and `data`.

use crate::core::syntax::{self, Dialect, ProfileDeclaration, ProfileProbe, SyntaxError};
use crate::data;

pub(crate) fn scan_dictionary(bytes: &[u8]) -> Result<usize, String> {
    data::native_dictionary_prefix(bytes).map(|(_, length)| length)
}

pub fn profile_declaration(
    source: &[u8],
    dialect: Dialect,
    structured_data: bool,
) -> Result<Option<ProfileDeclaration>, SyntaxError> {
    syntax::profile_declaration_with(source, dialect, structured_data, &scan_dictionary)
}

/// For a copy migration only, recognize the previous native literal grammar
/// outside the passive preferences declaration. Prefer the grammar matching
/// the profile version when both parse, and never fall back after a valid
/// syntax tree establishes that the declaration is compound or nested.
pub fn migration_profile_declaration(
    source: &[u8],
    dialect: Dialect,
) -> Result<Option<ProfileDeclaration>, SyntaxError> {
    let current = syntax::probe_profile_declaration(source, dialect, true, false, &scan_dictionary);
    match current {
        ProfileProbe::Parsed {
            first_dictionary,
            result,
        } => {
            let legacy_preferences = first_dictionary.is_some_and(|dictionary| {
                data::native_dictionary_prefix_versioned(&source[dictionary])
                    .is_ok_and(|(_, _, legacy)| legacy)
            });
            if !legacy_preferences {
                return result;
            }
            if let ProfileProbe::Parsed {
                result: legacy_result,
                ..
            } = syntax::probe_profile_declaration(source, dialect, true, true, &scan_dictionary)
            {
                return legacy_result;
            }
            result
        }
        ProfileProbe::SyntaxError(current_error) => {
            if let ProfileProbe::Parsed { result, .. } =
                syntax::probe_profile_declaration(source, dialect, true, true, &scan_dictionary)
            {
                return result;
            }
            if let ProfileProbe::Parsed { result, .. } =
                syntax::probe_profile_declaration(source, dialect, false, false, &scan_dictionary)
            {
                return result;
            }
            Err(current_error)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_profile_declaration_does_not_fall_back_after_valid_compound_ast() {
        for source in [
            b"config preferences {{version: 2}} && echo ok\n".as_slice(),
            b"config preferences {{version: 2}} >out\n",
        ] {
            let error = migration_profile_declaration(source, Dialect::Plan9Port).unwrap_err();
            assert!(
                error.message.contains(
                    "config preferences must be a standalone top-level profile declaration"
                ),
                "source={:?}, unexpected error: {error}",
                String::from_utf8_lossy(source)
            );
        }

        let duplicate = b"config preferences {{version: 2}}\nconfig preferences {{version: 2}}\n";
        let error = migration_profile_declaration(duplicate, Dialect::Plan9Port).unwrap_err();
        assert!(
            error
                .message
                .contains("duplicate config preferences declaration"),
            "unexpected error: {error}"
        );
    }
}
