#[cfg(feature = "api-docs")]
use moon_config_schema::api_docs::generate_api_docs;
use moon_config_schema::json_schemas::generate_json_schemas;
use moon_config_schema::pkl_schemas::generate_pkl_schemas;
#[cfg(feature = "typescript")]
use moon_config_schema::typescript_types::generate_typescript_types;
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn find_website_root(cwd: &Path) -> (PathBuf, bool) {
    for lookup in [
        "../moonrepo/website/web",
        "../titon/website/web",
        "../website/web",
    ] {
        let dir = cwd.join(lookup);

        if dir.exists() {
            return (dir, true);
        }
    }

    (cwd.join("website"), false)
}

fn main() {
    let cwd = env::current_dir().unwrap();
    let (root, new_site) = find_website_root(&cwd);
    let static_root = if new_site {
        root.join("public")
    } else {
        root.join("static")
    };

    generate_json_schemas(static_root.join("schemas/v3"), Default::default()).unwrap();

    generate_pkl_schemas(static_root.join("pkl/v3")).unwrap();

    #[cfg(feature = "api-docs")]
    if new_site {
        generate_api_docs(root.join("content/moon/api")).unwrap();
    }

    #[cfg(feature = "typescript")]
    generate_typescript_types(cwd.join("packages/types/src")).unwrap();

    // Run formatter
    let mut cmd = Command::new("vp");
    cmd.args(["fmt"]);
    cmd.current_dir(cwd);
    let _ = cmd.output();
}
