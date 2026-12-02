use super::{field, provider, Result};
use serde_json::{json, Value};
use std::path::Path;

// Each profile has its own Keychain service. Backups and SQLite never contain credentials.
fn service(profile: &Path) -> String {
    format!("Takt AI ({})", profile.display())
}
#[cfg(target_os = "macos")]
const ITEM_NOT_FOUND: i32 = -25300;
#[cfg(target_os = "macos")]
fn has(profile: &Path, name: &str) -> Result<bool> {
    // Settings only needs the item's existence, so never decrypt its secret here.
    use security_framework::item::{ItemClass, ItemSearchOptions};
    let found = ItemSearchOptions::new()
        .class(ItemClass::generic_password())
        .service(&service(profile))
        .account(name)
        .load_attributes(true)
        .search();
    match found {
        Ok(items) => Ok(!items.is_empty()),
        Err(e) if e.code() == ITEM_NOT_FOUND => Ok(false),
        Err(e) => Err(format!("Keychain lookup failed ({})", e.code()).into()),
    }
}
#[cfg(not(target_os = "macos"))]
fn has(_: &Path, _: &str) -> Result<bool> {
    Err("macOS Keychain is unavailable.".into())
}
#[cfg(target_os = "macos")]
fn stored(profile: &Path, name: &str) -> Result<Option<String>> {
    use security_framework::passwords::get_generic_password;
    match get_generic_password(&service(profile), name) {
        Ok(bytes) => Ok(Some(String::from_utf8(bytes)?)),
        Err(e) if e.code() == ITEM_NOT_FOUND => Ok(None),
        Err(e) => Err(format!("Keychain read failed ({})", e.code()).into()),
    }
}
#[cfg(not(target_os = "macos"))]
fn stored(_: &Path, _: &str) -> Result<Option<String>> {
    Err("macOS Keychain is unavailable.".into())
}
fn endpoint_account(base: &str) -> String {
    format!("compatible:{base}")
}
#[cfg(target_os = "macos")]
pub(super) fn endpoint_has(profile: &Path, base: &str) -> Result<bool> {
    has(profile, &endpoint_account(base))
}
#[cfg(not(target_os = "macos"))]
pub(super) fn endpoint_has(_: &Path, _: &str) -> Result<bool> {
    Ok(false)
}
pub(super) fn set_endpoint_key(profile: &Path, base: &str, key: &str) -> Result<()> {
    let account = endpoint_account(base);
    if key.is_empty() {
        return remove_key(profile, &account);
    }
    write_key(profile, &account, key)
}
fn remove_key(profile: &Path, name: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        if let Err(e) =
            security_framework::passwords::delete_generic_password(&service(profile), name)
        {
            if e.code() != ITEM_NOT_FOUND {
                return Err(format!("Keychain delete failed ({})", e.code()).into());
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        stored(profile, name)?;
    }
    Ok(())
}
fn write_key(profile: &Path, name: &str, key: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        security_framework::passwords::set_generic_password(
            &service(profile),
            name,
            key.as_bytes(),
        )
        .map_err(|e| format!("Keychain write failed ({})", e.code()))?;
    }
    #[cfg(not(target_os = "macos"))]
    {
        stored(profile, name)?;
    }
    Ok(())
}
pub(super) fn for_endpoint(profile: &Path, name: &str, base: &str) -> Result<String> {
    if name == "compatible" {
        // Only a credential saved for this exact API root may leave the profile.
        #[cfg(target_os = "macos")]
        return Ok(stored(profile, &endpoint_account(base))?.unwrap_or_default());
        #[cfg(not(target_os = "macos"))]
        return Ok(String::new());
    }
    if matches!(name, "ollama" | "bonsai") {
        return Ok(String::new());
    }
    if name == "openrouter" {
        if let Ok(key) = std::env::var("OPENROUTER_API_KEY") {
            if !key.trim().is_empty() {
                return Ok(key.trim().to_owned());
            }
        }
    }
    stored(profile, name)?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("{name} API key is missing. Save a key in Settings.").into())
}
pub(super) async fn route(profile: &Path, channel: &str, r: &Value) -> Result<Value> {
    let name = field(r, "provider")?;
    if name == "compatible"
        || name.len() > 64
        || !name
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
    {
        return Err("Invalid API key provider.".into());
    }
    match channel {
        "api-keys:has" => Ok(json!({"hasKey":has(profile,name)?})),
        "api-keys:delete" => {
            remove_key(profile, name)?;
            Ok(Value::Null)
        }
        "api-keys:set" | "api-keys:validate" => {
            let key = field(r, "key")?;
            if key.len() > 512 {
                return Err("API key exceeds 512 bytes.".into());
            }
            if channel == "api-keys:set" {
                write_key(profile, name, key)?;
                return Ok(Value::Null);
            }
            let Ok(base) = provider::remote_url(name) else {
                return Ok(json!({"valid":true}));
            };
            let client = provider::client()?;
            let req=match name{
                "anthropic"=>client.post(format!("{base}/messages")).header("x-api-key",key).header("anthropic-version","2023-06-01").json(&json!({"model":"claude-haiku-4-5-20251001","max_tokens":1,"messages":[{"role":"user","content":"hi"}]})),
                "openrouter"=>client.get(format!("{base}/auth/key")).bearer_auth(key),
                _=>client.get(format!("{base}/models")).bearer_auth(key),
            };
            let status = req.send().await?.status();
            if status.is_success() {
                Ok(json!({"valid":true}))
            } else {
                Ok(
                    json!({"valid":false,"error":format!("API key validation failed (HTTP {})",status.as_u16())}),
                )
            }
        }
        _ => Err("Unknown API key channel.".into()),
    }
}
