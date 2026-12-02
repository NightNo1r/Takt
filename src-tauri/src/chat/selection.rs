use super::{bonsai, keys, ollama, provider, runtime, store, with_db, Result};
use rusqlite::Connection;
use tauri::{AppHandle, Manager};
use tokio::sync::OwnedRwLockReadGuard;

pub(super) struct Selection<'a> {
    pub kind: &'a str,
    pub model: &'a str,
    pub base: &'a str,
    pub bonsai_settings: Option<bonsai::Settings>,
    pub diffusion: bool,
}

impl Selection<'_> {
    // A settings change must never restart the retired local model.
    pub fn check_local(&self, db: &Connection) -> Result<()> {
        if store::setting(db, "ai.enabled", "true")? == "false"
            || store::provider(db)? != self.kind
            || store::model(db, None)? != self.model
            || (self.kind == "bonsai" && self.bonsai_settings != Some(bonsai::Settings::load(db)?))
            || (self.kind == "ollama" && self.base != ollama::base_url(db)?)
        {
            return Err("The selected model changed. Retry with the current settings.".into());
        }
        Ok(())
    }

    // Chat and capture hold the same model lease during inference.
    pub async fn connect(
        &self,
        app: &AppHandle,
    ) -> Result<(provider::Provider, Option<OwnedRwLockReadGuard<()>>)> {
        let profile = app.state::<crate::Profile>();
        let mut lease = None;
        let (client, key) = if matches!(self.kind, "bonsai" | "ollama") {
            let state = runtime(app);
            let _changing = state.model_change.lock().await;
            with_db(app, |db| self.check_local(db))?;
            if self.kind == "bonsai" {
                let depth = self.bonsai_settings.map_or(0, bonsai::Settings::depth);
                let (client, guard) = state
                    .bonsai
                    .connect(&bonsai::directory(app)?, self.model, depth)
                    .await?;
                lease = Some(guard);
                (client, String::new())
            } else {
                if ollama::is_local(self.base) {
                    lease = Some(state.ollama_turns.clone().read_owned().await);
                }
                (provider::client()?, String::new())
            }
        } else {
            (
                provider::client()?,
                keys::for_endpoint(&profile.dir, self.kind, self.base)?,
            )
        };
        Ok((
            provider::Provider {
                kind: self.kind.into(),
                base: self.base.into(),
                model: self.model.into(),
                diffusion: self.diffusion,
                bonsai_settings: self.bonsai_settings,
                key,
                client,
            },
            lease,
        ))
    }
}
