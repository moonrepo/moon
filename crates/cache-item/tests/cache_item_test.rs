use moon_cache_item::*;
use moon_env_var::GlobalEnvBag;
use serial_test::serial;
use starbase_sandbox::{create_empty_sandbox, create_sandbox};
use std::path::Path;

fn run_with_mode<T, F>(mode: CacheMode, callback: F) -> T
where
    F: FnOnce() -> T,
{
    let bag = GlobalEnvBag::instance();

    bag.set(
        "MOON_CACHE",
        match mode {
            CacheMode::Off => "off",
            CacheMode::Read => "read",
            CacheMode::ReadWrite => "read-write",
            CacheMode::Write => "write",
        },
    );

    let result = callback();

    bag.remove("MOON_CACHE");

    result
}

fn load_item(sandbox: &Path) -> CacheItem<CommonCacheState> {
    CacheItem::<CommonCacheState>::load(sandbox.join("data.json")).unwrap()
}

fn load_item_with_mode(mode: CacheMode, sandbox: &Path) -> CacheItem<CommonCacheState> {
    run_with_mode(mode, || load_item(sandbox))
}

mod cache_item {
    use super::*;

    #[serial]
    fn can_omit_file_extension() {
        let sandbox = create_sandbox("item");
        let item = CacheItem::<CommonCacheState>::load(sandbox.path().join("data")).unwrap();

        assert_eq!(item.data.last_hash, "abc123");
        assert!(!sandbox.path().join("data").exists());
    }

    #[serial]
    fn will_change_file_extension() {
        let sandbox = create_sandbox("item");
        let item = CacheItem::<CommonCacheState>::load(sandbox.path().join("data.yml")).unwrap();

        assert_eq!(item.data.last_hash, "abc123");
        assert!(!sandbox.path().join("data.yml").exists());
    }

    #[test]
    fn loads_defaults_when_missing() {
        let sandbox = create_empty_sandbox();
        let item = load_item(sandbox.path());

        assert_eq!(item.data.last_hash, "");
    }

    #[test]
    #[serial]
    fn loads_defaults_when_invalid() {
        for content in [
            b"".as_slice(),
            b"{\"lastHash\":\"abc",
            b"{\"lastHash\":123}",
            b"\xff\xfe",
        ] {
            let sandbox = create_empty_sandbox();
            let path = sandbox.path().join("data.json");

            std::fs::write(&path, content).unwrap();

            let mut item = load_item(sandbox.path());

            assert_eq!(item.data.last_hash, "");

            // And can be saved over
            item.data.last_hash = "xyz789".into();
            item.save().unwrap();

            assert_eq!(load_item(sandbox.path()).data.last_hash, "xyz789");
        }
    }

    #[test]
    #[serial]
    fn creates_parent_dir_and_leaves_no_temp_files() {
        let sandbox = create_empty_sandbox();
        let dir = sandbox.path().join("a/b");

        let mut item = CacheItem::<CommonCacheState>::load(dir.join("data.json")).unwrap();
        item.data.last_hash = "xyz789".into();
        item.save().unwrap();
        item.save().unwrap();

        let files = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>();

        assert_eq!(files, ["data.json"]);
        assert_eq!(load_item(&dir).data.last_hash, "xyz789");
    }

    #[test]
    #[serial]
    fn removes_temp_file_when_saving_fails() {
        let sandbox = create_empty_sandbox();
        let path = sandbox.path().join("data.json");
        let mut item = load_item(sandbox.path());

        // A file can't replace a directory
        std::fs::create_dir(&path).unwrap();
        item.data.last_hash = "xyz789".into();

        assert!(item.save().is_err());
        assert_eq!(std::fs::read_dir(sandbox.path()).unwrap().count(), 1);
    }

    mod off {
        use super::*;

        #[test]
        #[serial]
        fn loads_defaults() {
            let sandbox = create_sandbox("item");
            let item = load_item_with_mode(CacheMode::Off, sandbox.path());

            assert_eq!(item.data.last_hash, "");
        }

        #[test]
        #[serial]
        fn doesnt_save() {
            let sandbox = create_sandbox("item");

            run_with_mode(CacheMode::Off, || {
                let mut item = load_item(sandbox.path());
                item.data.last_hash = "xyz789".into();
                item.save().unwrap();
            });

            assert_eq!(load_item(sandbox.path()).data.last_hash, "abc123");
        }
    }

    mod read {
        use super::*;

        #[test]
        #[serial]
        fn loads_file_contents() {
            let sandbox = create_sandbox("item");
            let item = load_item_with_mode(CacheMode::Read, sandbox.path());

            assert_eq!(item.data.last_hash, "abc123");
        }

        #[test]
        #[serial]
        fn doesnt_save() {
            let sandbox = create_sandbox("item");

            run_with_mode(CacheMode::Read, || {
                let mut item = load_item(sandbox.path());
                item.data.last_hash = "xyz789".into();
                item.save().unwrap();
            });

            assert_eq!(load_item(sandbox.path()).data.last_hash, "abc123");
        }
    }

    mod read_write {
        use super::*;

        #[test]
        #[serial]
        fn loads_file_contents() {
            let sandbox = create_sandbox("item");
            let item = load_item_with_mode(CacheMode::ReadWrite, sandbox.path());

            assert_eq!(item.data.last_hash, "abc123");
        }

        #[test]
        #[serial]
        fn saves_file_contents() {
            let sandbox = create_sandbox("item");

            run_with_mode(CacheMode::ReadWrite, || {
                let mut item = load_item(sandbox.path());
                item.data.last_hash = "xyz789".into();
                item.save().unwrap();
            });

            assert_eq!(load_item(sandbox.path()).data.last_hash, "xyz789");
        }
    }

    mod write {
        use super::*;

        #[test]
        #[serial]
        fn loads_defaults_and_doesnt_read() {
            let sandbox = create_sandbox("item");
            let item = load_item_with_mode(CacheMode::Write, sandbox.path());

            assert_eq!(item.data.last_hash, "");
        }

        #[test]
        #[serial]
        fn saves_file_contents() {
            let sandbox = create_sandbox("item");

            run_with_mode(CacheMode::Write, || {
                let mut item = load_item(sandbox.path());
                item.data.last_hash = "xyz789".into();
                item.save().unwrap();
            });

            assert_eq!(load_item(sandbox.path()).data.last_hash, "xyz789");
        }
    }
}
