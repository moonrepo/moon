use extism_pdk::*;
use moon_pdk::VirtualPathExt;
use moon_pdk_api::*;
use proto_pdk_api::{
    ActivateEnvironmentInput, ActivateEnvironmentOutput, ExecutableConfig, LoadVersionsInput,
    LoadVersionsOutput, LocateExecutablesInput, LocateExecutablesOutput, RegisterToolInput,
    RegisterToolOutput, VersionSpec,
};
use rustc_hash::FxHashMap;
use std::path::PathBuf;

// Unlike the other `tc-tier3*` test plugins, this one registers a real proto
// tool, so that the install/locate flows (and the failures they produce when
// a toolchain was never setup) can be exercised in tests.

#[plugin_fn]
pub fn register_toolchain(
    Json(input): Json<RegisterToolchainInput>,
) -> FnResult<Json<RegisterToolchainOutput>> {
    Ok(Json(RegisterToolchainOutput {
        name: input.id.to_string(),
        exe_names: vec!["tc-tool".into()],
        ..Default::default()
    }))
}

// Only called by `moon toolchain add`, so that it adds the toolchains this
// one needs: the one it inherits the root of, and those it requires
#[plugin_fn]
pub fn initialize_toolchain(
    Json(_): Json<InitializeToolchainInput>,
) -> FnResult<Json<InitializeToolchainOutput>> {
    Ok(Json(InitializeToolchainOutput {
        default_settings: FxHashMap::from_iter([
            (
                "testInheritsRootFrom".into(),
                json::Value::String("tc-tier2".into()),
            ),
            (
                "testRequires".into(),
                json::json!([{ "id": "tc-tier2-reqs" }]),
            ),
        ]),
        ..Default::default()
    }))
}

// Only require other toolchains, or inherit the root of one (as this plugin
// doesn't locate one itself), when a test opts in via toolchain config
#[plugin_fn]
pub fn define_requirements(
    Json(input): Json<DefineRequirementsInput>,
) -> FnResult<Json<DefineRequirementsOutput>> {
    let mut output = DefineRequirementsOutput::default();

    if let Some(requires) = input.toolchain_config.get("testRequires") {
        output.requires = json::from_value(requires.to_owned())?;
    }

    if let Some(id) = input
        .toolchain_config
        .get("testInheritsRootFrom")
        .and_then(|value| value.as_str())
    {
        output.inherits_root_from = Some(Id::new(id)?);
    }

    Ok(Json(output))
}

#[plugin_fn]
pub fn register_tool(Json(input): Json<RegisterToolInput>) -> FnResult<Json<RegisterToolOutput>> {
    Ok(Json(RegisterToolOutput {
        name: input.id.to_string(),
        ..Default::default()
    }))
}

#[plugin_fn]
pub fn load_versions(Json(_): Json<LoadVersionsInput>) -> FnResult<Json<LoadVersionsOutput>> {
    Ok(Json(LoadVersionsOutput {
        versions: vec![VersionSpec::parse("1.2.3").unwrap()],
        ..Default::default()
    }))
}

#[plugin_fn]
pub fn locate_executables(
    Json(_): Json<LocateExecutablesInput>,
) -> FnResult<Json<LocateExecutablesOutput>> {
    Ok(Json(LocateExecutablesOutput {
        exes: FxHashMap::from_iter([(
            "tc-tool".into(),
            ExecutableConfig {
                exe_path: Some(PathBuf::from("bin").join("tc-tool")),
                primary: true,
                ..Default::default()
            },
        )]),
        globals_lookup_dirs: vec!["$HOME/.tc-tool/bin".into()],
        ..Default::default()
    }))
}

#[plugin_fn]
pub fn activate_environment(
    Json(input): Json<ActivateEnvironmentInput>,
) -> FnResult<Json<ActivateEnvironmentOutput>> {
    let mut output = ActivateEnvironmentOutput::default();

    // Like `JAVA_HOME` for Java, point to the tool's install directory
    if let Some(dir) = input.context.tool_dir.to_real_path()? {
        output.env.insert("TC_TOOL_HOME".into(), dir.to_string());
    }

    output.env.insert(
        "TC_TOOL_ACTIVATED_VERSION".into(),
        input.context.version.to_string(),
    );

    // Virtual paths must be converted to real paths by the host
    output
        .paths
        .push(input.context.tool_dir.join("activated").into_inner());

    Ok(Json(output))
}
