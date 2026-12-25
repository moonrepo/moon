use crate::dotenv_error::DotEnvError;
use crate::env_substitutor::EnvSubstitutor;
use crate::global_bag::GlobalEnvBag;
use indexmap::IndexMap;
use rustc_hash::{FxHashMap, FxHashSet};
use starbase_utils::fs;
use std::path::Path;

pub type DotEnvVars = IndexMap<String, Option<String>>;

#[derive(Debug, PartialEq)]
pub enum QuoteStyle {
    Single,
    Double,
    Unquoted,
}

#[derive(Default)]
pub struct DotEnv<'a> {
    global_vars: Option<&'a GlobalEnvBag>,
    local_vars: FxHashMap<&'a String, &'a Option<String>>,
}

impl<'a> DotEnv<'a> {
    pub fn with_global_vars(mut self, vars: &'a GlobalEnvBag) -> Self {
        self.global_vars = Some(vars);
        self
    }

    pub fn with_local_vars<I>(mut self, vars: I) -> Self
    where
        I: IntoIterator<Item = (&'a String, &'a Option<String>)>,
    {
        self.local_vars.extend(vars);
        self
    }

    pub fn load(
        &self,
        content: impl AsRef<str>,
        path: impl AsRef<Path>,
    ) -> miette::Result<IndexMap<String, Option<String>>> {
        self.load_with_external_vars(content, path)
            .map(|(vars, _)| vars)
    }

    /// Parse a `.env` file and also return the names of variables referenced
    /// via substitution that were not satisfied by a prior assignment in the
    /// same file (and therefore resolve from the environment).
    pub fn load_with_external_vars(
        &self,
        content: impl AsRef<str>,
        path: impl AsRef<Path>,
    ) -> miette::Result<(DotEnvVars, FxHashSet<String>)> {
        let mut vars = IndexMap::default();
        let mut external_vars = FxHashSet::default();

        // Some editors, mostly on Windows, start UTF-8 files with a byte order mark
        let content = content.as_ref().trim_start_matches('\u{feff}');

        for (i, line) in content.lines().enumerate() {
            let line_no = i + 1;

            let Some((key, value, quote)) =
                self.parse_line(line)
                    .map_err(|error| DotEnvError::ParseFailure {
                        line: line_no,
                        message: error.to_string(),
                        path: path.as_ref().to_path_buf(),
                    })?
            else {
                continue;
            };

            let value = if value == "null" || value == "nil" {
                None
            } else if quote == QuoteStyle::Single {
                Some(value)
            } else {
                let (substituted, replaced) =
                    self.substitute_value_with_replaced(&key, &value, &vars);

                for var in replaced {
                    // Self-references bypass local vars in EnvSubstitutor, and
                    // `null` assignments fall through to global vars.
                    if var == key || !matches!(vars.get(&var), Some(Some(_))) {
                        external_vars.insert(var);
                    }
                }

                Some(substituted)
            };

            vars.insert(key, value);
        }

        Ok((vars, external_vars))
    }

    pub fn load_file(
        &self,
        path: impl AsRef<Path>,
    ) -> miette::Result<IndexMap<String, Option<String>>> {
        self.load(fs::read_file(path.as_ref())?, path.as_ref())
    }

    pub fn load_file_with_external_vars(
        &self,
        path: impl AsRef<Path>,
    ) -> miette::Result<(DotEnvVars, FxHashSet<String>)> {
        self.load_with_external_vars(fs::read_file(path.as_ref())?, path.as_ref())
    }

    pub fn parse_line(&self, line: &str) -> miette::Result<Option<(String, String, QuoteStyle)>> {
        let trimmed = line.trim();

        // Skip empty lines and comments
        if trimmed.is_empty() || trimmed.starts_with('#') {
            return Ok(None);
        }

        // Handle export prefix
        let mut line_content = trimmed.trim_prefix("export ");

        // Handle trailing comment
        if let Some(index) = find_trailing_comment(line_content) {
            line_content = &line_content[0..index];
        }

        // Find the = separator
        let Some(eq_pos) = line_content.find('=') else {
            return Err(DotEnvError::MissingAssignment.into());
        };

        let key = line_content[..eq_pos].trim();
        let value_part = line_content[eq_pos + 1..].trim();

        let key = self.parse_key(key)?;
        let (value, quote) = self.parse_value(value_part)?;

        Ok(Some((key, value, quote)))
    }

    pub fn parse_key(&self, key: &str) -> miette::Result<String> {
        if key.is_empty() {
            return Err(DotEnvError::EmptyKey.into());
        }

        let chars = key.chars();

        for (i, ch) in chars.enumerate() {
            if i == 0 && !ch.is_alphabetic() && ch != '_' {
                return Err(DotEnvError::InvalidKeyPrefix {
                    key: key.to_owned(),
                }
                .into());
            }

            if !ch.is_alphanumeric() && ch != '_' {
                return Err(DotEnvError::InvalidKey {
                    key: key.to_owned(),
                }
                .into());
            }
        }

        Ok(key.to_owned())
    }

    pub fn parse_value(&self, value: &str) -> miette::Result<(String, QuoteStyle)> {
        let value = value.trim();

        // Handle single quotes (no expansion)
        if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
            return Ok((value[1..value.len() - 1].to_string(), QuoteStyle::Single));
        }

        // Handle double quotes (with expansion)
        if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
            return Ok((
                self.unescape(&value[1..value.len() - 1]),
                QuoteStyle::Double,
            ));
        }

        Ok((value.to_string(), QuoteStyle::Unquoted))
    }

    pub fn substitute_value(
        &self,
        key: &str,
        value: &str,
        env: &IndexMap<String, Option<String>>,
    ) -> String {
        self.substitute_value_with_replaced(key, value, env).0
    }

    fn substitute_value_with_replaced(
        &self,
        key: &str,
        value: &str,
        env: &IndexMap<String, Option<String>>,
    ) -> (String, FxHashSet<String>) {
        let mut substitutor = EnvSubstitutor::default().with_local_vars(env);

        if let Some(vars) = &self.global_vars {
            substitutor = substitutor.with_global_vars(vars);
        }

        let value = substitutor.substitute_with_key(key, value);

        (value, substitutor.replaced)
    }

    fn unescape(&self, value: &str) -> String {
        let mut result = String::new();
        let mut chars = value.chars();

        while let Some(ch) = chars.next() {
            if ch == '\\' {
                if let Some(next_ch) = chars.next() {
                    match next_ch {
                        'n' => result.push('\n'),
                        'r' => result.push('\r'),
                        't' => result.push('\t'),
                        '\\' => result.push('\\'),
                        '"' => result.push('"'),
                        '\'' => result.push('\''),
                        _ => {
                            result.push('\\');
                            result.push(next_ch);
                        }
                    }
                } else {
                    result.push('\\');
                }
            } else {
                result.push(ch);
            }
        }

        result
    }
}

fn find_trailing_comment(line: &str) -> Option<usize> {
    let value_start = line.find('=')? + 1;
    let value = &line[value_start..];
    let first_char = value.len() - value.trim_start().len();

    let mut quote: Option<char> = None;
    let mut escaped = false;

    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }

        match quote {
            Some(open) => {
                if ch == '\\' && open == '"' {
                    escaped = true;
                } else if ch == open {
                    quote = None;
                }
            }
            None => {
                // Only a quote at the start of the value opens a string; an
                // apostrophe in an unquoted value ("don't") is not a quote.
                if index == first_char && (ch == '"' || ch == '\'') {
                    quote = Some(ch);
                } else if ch == '#' && value[..index].ends_with([' ', '\t']) {
                    return Some(value_start + index - 1);
                }
            }
        }
    }

    None
}
