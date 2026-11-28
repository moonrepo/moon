use crate::parser::{AstNode, ComparisonOperator, LogicalOperator, parse_query};
use crate::query_error::QueryError;
use moon_config::{LanguageType, LayerType, StackType, TaskType};
use starbase_utils::glob::GlobSet;
use std::borrow::Cow;
use std::cmp::PartialEq;
use std::str::FromStr;
use tracing::instrument;

pub type FieldValue<'l> = Cow<'l, str>;
pub type FieldValues<'l> = Vec<FieldValue<'l>>;

#[derive(Debug, PartialEq)]
pub enum Field<'l> {
    Language(Vec<LanguageType>),
    Project(FieldValues<'l>),
    ProjectAlias(FieldValues<'l>),
    ProjectId(FieldValues<'l>),
    ProjectLayer(Vec<LayerType>),
    ProjectSource(FieldValues<'l>),
    ProjectStack(Vec<StackType>),
    ProjectTag(FieldValues<'l>),
    Task(FieldValues<'l>),
    TaskTag(FieldValues<'l>),
    TaskToolchain(FieldValues<'l>),
    TaskType(Vec<TaskType>),
}

#[derive(Debug, PartialEq)]
pub enum Condition<'l> {
    Field {
        field: Field<'l>,
        op: ComparisonOperator,
    },
    Criteria {
        criteria: Criteria<'l>,
    },
}

impl Condition<'_> {
    /// Match an identifier, like a project ID or alias, a tag, or a task ID.
    /// In like patterns, `*` also matches `/`, as identifiers are often scoped
    /// package names, like `@scope/name`.
    pub fn matches<T: AsRef<str>>(
        &self,
        haystack: &FieldValues,
        needle: T,
    ) -> miette::Result<bool> {
        let needle = needle.as_ref();

        Ok(match self {
            Condition::Field { op, .. } => match op {
                ComparisonOperator::Equal => haystack.contains(&Cow::Borrowed(needle)),
                ComparisonOperator::NotEqual => !haystack.contains(&Cow::Borrowed(needle)),
                ComparisonOperator::Like => matches_id_patterns(haystack, needle)?,
                ComparisonOperator::NotLike => !matches_id_patterns(haystack, needle)?,
            },
            Condition::Criteria { .. } => false,
        })
    }

    /// Match a path, like a project source. In like patterns, `*` doesn't match
    /// `/`, as with file globs.
    pub fn matches_path<T: AsRef<str>>(
        &self,
        haystack: &FieldValues,
        needle: T,
    ) -> miette::Result<bool> {
        let needle = needle.as_ref();

        Ok(match self {
            Condition::Field { op, .. } => match op {
                ComparisonOperator::Equal => haystack.contains(&Cow::Borrowed(needle)),
                ComparisonOperator::NotEqual => !haystack.contains(&Cow::Borrowed(needle)),
                ComparisonOperator::Like => GlobSet::new(haystack)?.is_included(needle),
                ComparisonOperator::NotLike => !GlobSet::new(haystack)?.is_included(needle),
            },
            Condition::Criteria { .. } => false,
        })
    }

    pub fn matches_list<T: AsRef<str>>(
        &self,
        haystack: &FieldValues,
        needles: &[T],
    ) -> miette::Result<bool> {
        // Negated operators (`!=`, `!~`) match only when none of the needles
        // match the positive form, so an empty list always matches
        let negated = matches!(
            self,
            Condition::Field {
                op: ComparisonOperator::NotEqual | ComparisonOperator::NotLike,
                ..
            }
        );

        for needle in needles {
            if self.matches(haystack, needle)? != negated {
                return Ok(!negated);
            }
        }

        Ok(negated)
    }

    pub fn matches_enum<T: PartialEq>(&self, haystack: &[T], needle: &T) -> miette::Result<bool> {
        Ok(match self {
            Condition::Field { op, .. } => match op {
                ComparisonOperator::Equal => haystack.contains(needle),
                ComparisonOperator::NotEqual => !haystack.contains(needle),
                // Like and NotLike are not supported for enums
                _ => false,
            },
            Condition::Criteria { .. } => false,
        })
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Criteria<'l> {
    pub op: LogicalOperator,
    pub conditions: Vec<Condition<'l>>,
    pub input: Option<Cow<'l, str>>,
}

impl<'l> AsRef<Criteria<'l>> for Criteria<'l> {
    fn as_ref(&self) -> &Criteria<'l> {
        self
    }
}

/// Stands in for `/` when matching an identifier, as it isn't a path separator
/// in a glob, and can't be in an identifier.
const ID_SEPARATOR: char = '\u{1F}';

/// Return true if the identifier matches any of the like patterns, where `*`
/// (and `?`) also match `/`, unlike in a path glob.
fn matches_id_patterns(patterns: &FieldValues, id: &str) -> miette::Result<bool> {
    // A bare wildcard matches every identifier
    if patterns
        .iter()
        .any(|pattern| !pattern.is_empty() && pattern.chars().all(|ch| ch == '*'))
    {
        return Ok(true);
    }

    // Everything a path glob matches still matches, like `**/core` matching
    // `core`, as a `**` can match zero components
    if GlobSet::new(patterns)?.is_included(id) {
        return Ok(true);
    }

    // And without separators, nothing stops a `*` from matching `/` too
    let patterns = patterns
        .iter()
        .map(|pattern| create_id_glob(pattern))
        .collect::<Vec<_>>();

    Ok(GlobSet::new(&patterns)?.is_included(id.replace('/', &ID_SEPARATOR.to_string())))
}

/// Create a glob for matching an identifier: each `/` is swapped for
/// [`ID_SEPARATOR`], and each `**` becomes a `*`, as without separators, it
/// isn't a whole component, but means the same. A `/` within a character
/// class, like `[/-0]`, or after an escape, is kept, so the class matches the
/// same characters.
fn create_id_glob(pattern: &str) -> String {
    let mut glob = String::with_capacity(pattern.len());
    let mut after_star = false;
    let mut in_class = false;
    let mut escaped = false;

    for ch in pattern.chars() {
        if escaped {
            glob.push(ch);
            escaped = false;
            after_star = false;
            continue;
        }

        match ch {
            '\\' => {
                escaped = true;
                glob.push(ch);
            }
            '[' if !in_class => {
                in_class = true;
                glob.push(ch);
            }
            ']' if in_class => {
                in_class = false;
                glob.push(ch);
            }
            '/' if !in_class => glob.push(ID_SEPARATOR),
            '*' if after_star && !in_class => {}
            _ => glob.push(ch),
        };

        after_star = ch == '*' && !in_class;
    }

    glob
}

fn build_criteria_enum<T: FromStr>(
    field: &str,
    op: &ComparisonOperator,
    values: FieldValues<'_>,
) -> miette::Result<Vec<T>> {
    if matches!(op, ComparisonOperator::Like | ComparisonOperator::NotLike) {
        return Err(QueryError::UnsupportedLikeOperator(field.to_owned()).into());
    }

    let mut result = vec![];

    for value in values {
        result.push(
            value
                .parse()
                .map_err(|_| QueryError::UnknownFieldValue(field.to_owned(), value.to_string()))?,
        );
    }

    Ok(result)
}

fn build_criteria(ast: Vec<AstNode<'_>>) -> miette::Result<Criteria<'_>> {
    let mut op = None;
    let mut conditions = vec![];

    for node in ast {
        match node {
            AstNode::Comparison { field, op, value } => {
                let field = match field.as_ref() {
                    "language" => {
                        Field::Language(build_criteria_enum::<LanguageType>(&field, &op, value)?)
                    }
                    "project" => Field::Project(value),
                    "projectAlias" | "projectAliases" => Field::ProjectAlias(value),
                    "projectLayer" => {
                        Field::ProjectLayer(build_criteria_enum::<LayerType>(&field, &op, value)?)
                    }
                    "projectId" => Field::ProjectId(value),
                    "projectSource" => Field::ProjectSource(value),
                    "projectStack" => {
                        Field::ProjectStack(build_criteria_enum::<StackType>(&field, &op, value)?)
                    }
                    "projectTag" | "projectTags" | "tag" => Field::ProjectTag(value),
                    "task" => Field::Task(value),
                    "taskTag" | "taskTags" => Field::TaskTag(value),
                    "taskToolchain" | "taskToolchains" => Field::TaskToolchain(value),
                    "taskType" => {
                        Field::TaskType(build_criteria_enum::<TaskType>(&field, &op, value)?)
                    }
                    _ => {
                        return Err(QueryError::UnknownField(field.to_string()).into());
                    }
                };

                conditions.push(Condition::Field { field, op });
            }
            AstNode::Op { op: next_op } => {
                if let Some(current_op) = &op {
                    if &next_op != current_op {
                        return Err(QueryError::LogicalOperatorMismatch.into());
                    }
                } else {
                    op = Some(next_op);
                }
            }
            AstNode::Group { nodes } => {
                conditions.push(Condition::Criteria {
                    criteria: build_criteria(nodes)?,
                });
            }
        }
    }

    Ok(Criteria {
        op: op.unwrap_or_default(),
        conditions,
        input: None,
    })
}

#[instrument]
pub fn build_query(input: &str) -> miette::Result<Criteria<'_>> {
    if input.is_empty() {
        return Err(QueryError::EmptyInput.into());
    }

    let mut criteria =
        build_criteria(parse_query(input).map_err(|e| QueryError::ParseFailure(e.to_string()))?)?;

    criteria.input = Some(Cow::Borrowed(input));

    Ok(criteria)
}
