use moon_app_context::AppContext;
use moon_vcs_hooks::HooksGenerator;
use tracing::instrument;

#[instrument(skip_all)]
pub async fn sync_vcs_hooks(app_context: &AppContext, force: bool) -> miette::Result<bool> {
    let generator = HooksGenerator::new(app_context, &app_context.workspace_config.vcs);

    // Force run the generator
    if force || !generator.verify_hooks_exist().await? {
        generator.generate().await?;

        return Ok(true);
    }

    // Only generate if different from the last generated hooks, and not from any
    // hooks generated before, as those have since been overwritten or removed
    if generator.has_hooks_changed().await? {
        return generator.generate().await;
    }

    Ok(false)
}

#[instrument(skip_all)]
pub async fn unsync_vcs_hooks(app_context: &AppContext) -> miette::Result<()> {
    HooksGenerator::new(app_context, &app_context.workspace_config.vcs)
        .cleanup()
        .await?;

    Ok(())
}
