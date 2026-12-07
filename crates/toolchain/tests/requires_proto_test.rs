use moon_common::Id;
use moon_config::{ToolchainPluginConfig, ToolchainsConfig};
use moon_env_var::GlobalEnvBag;
use moon_toolchain::{UnresolvedVersionSpec, requires_proto};

fn create_config(toolchains: &[(&str, Option<&str>)]) -> ToolchainsConfig {
    let mut config = ToolchainsConfig::default();

    for (id, version) in toolchains {
        config.plugins.insert(
            Id::raw(id),
            ToolchainPluginConfig {
                version: version.map(|version| UnresolvedVersionSpec::parse(version).unwrap()),
                ..Default::default()
            },
        );
    }

    config
}

fn create_bag(force_globals: Option<&str>) -> GlobalEnvBag {
    let bag = GlobalEnvBag::default();

    match force_globals {
        Some(value) => bag.set("MOON_TOOLCHAIN_FORCE_GLOBALS", value),
        // Otherwise the bag falls back to the process, which may have it
        None => bag.remove("MOON_TOOLCHAIN_FORCE_GLOBALS"),
    };

    bag
}

mod requires_proto {
    use super::*;

    #[test]
    fn true_if_a_toolchain_has_a_version() {
        let config = create_config(&[("node", Some("20.0.0")), ("typescript", None)]);

        assert!(requires_proto(&create_bag(None), &config));
        assert!(requires_proto(&create_bag(Some("")), &config));
    }

    #[test]
    fn false_if_no_toolchain_has_a_version() {
        let config = create_config(&[("node", None), ("typescript", None)]);

        assert!(!requires_proto(&create_bag(None), &config));
    }

    #[test]
    fn false_if_all_forced_to_globals() {
        let config = create_config(&[("node", Some("20.0.0")), ("rust", Some("1.90.0"))]);

        assert!(!requires_proto(&create_bag(Some("true")), &config));
        assert!(!requires_proto(&create_bag(Some("1")), &config));
        assert!(!requires_proto(&create_bag(Some("*")), &config));
    }

    #[test]
    fn false_if_the_others_have_no_version() {
        let config = create_config(&[("node", Some("20.0.0")), ("typescript", None)]);

        assert!(!requires_proto(&create_bag(Some("node")), &config));
    }

    #[test]
    fn false_if_every_versioned_toolchain_is_listed() {
        let config = create_config(&[
            ("node", Some("20.0.0")),
            ("rust", Some("1.90.0")),
            ("typescript", None),
        ]);

        assert!(!requires_proto(&create_bag(Some("node,rust")), &config));
    }

    #[test]
    fn true_if_a_versioned_toolchain_is_not_listed() {
        let config = create_config(&[
            ("node", Some("20.0.0")),
            ("rust", Some("1.90.0")),
            ("typescript", None),
        ]);

        assert!(requires_proto(&create_bag(Some("node")), &config));
    }

    #[test]
    fn matches_stable_and_unstable_ids() {
        let config = create_config(&[("unstable_node", Some("20.0.0"))]);

        assert!(!requires_proto(&create_bag(Some("node")), &config));
        assert!(!requires_proto(&create_bag(Some("unstable_node")), &config));
    }
}
