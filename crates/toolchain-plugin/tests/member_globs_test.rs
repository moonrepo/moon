use moon_common::Id;
use moon_toolchain_plugin::normalize_member_globs;
use starbase_utils::glob::GlobSet;

fn normalize(members: &[&str]) -> Vec<String> {
    normalize_member_globs(
        &Id::raw("tc"),
        members.iter().map(|member| member.to_string()).collect(),
    )
    .unwrap()
}

mod member_globs {
    use super::*;

    #[test]
    fn keeps_globs_and_plain_paths() {
        assert_eq!(
            normalize(&["packages/*", "apps/**", "libs/{a,b}", "tools/a?", "docs"]),
            ["packages/*", "apps/**", "libs/{a,b}", "tools/a?", "docs"]
        );
    }

    #[test]
    fn escapes_literal_paths_with_glob_syntax() {
        assert_eq!(
            normalize(&["apps/my app (1)", "apps/$x", "apps/a,b"]),
            ["apps/my app \\(1\\)", "apps/\\$x", "apps/a\\,b"]
        );
    }

    #[test]
    fn escapes_negated_literal_paths() {
        assert_eq!(
            normalize(&["!apps/legacy (old)", "!packages/*"]),
            ["!apps/legacy \\(old\\)", "!packages/*"]
        );
    }

    #[test]
    fn escaped_members_match_their_path() {
        let members = normalize(&["apps/my app (1)"]);
        let globs = GlobSet::new(&members).unwrap();

        assert!(globs.matches("apps/my app (1)"));
        assert!(!globs.matches("apps/my app 1"));
    }

    #[test]
    fn errors_for_a_glob_that_doesnt_compile() {
        let error = normalize_member_globs(&Id::raw("tc"), vec!["apps/(legacy)/*".into()])
            .unwrap_err()
            .to_string();

        assert!(error.contains("tc toolchain"), "{error}");
        assert!(error.contains("apps/(legacy)/*"), "{error}");
    }
}
