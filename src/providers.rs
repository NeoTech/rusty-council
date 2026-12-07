//! Which CLIs are installed, which servers answer, and what models they offer.

use crate::config::{Provider, Room};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;
use std::time::Duration;

pub fn which(bin: &str) -> Option<PathBuf> {
    if bin.contains('/') {
        return Some(PathBuf::from(bin)).filter(|p| p.is_file());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|d| d.join(bin))
        .find(|p| p.is_file())
}

/// Ask a local server what it can run.
pub fn discover(p: &Provider) -> Result<Vec<String>> {
    let base = p.base_url.as_deref().context("provider has no base_url")?;
    let url = format!("{}/v1/models", base.trim_end_matches('/'));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(3)))
        .build()
        .into();
    let mut request = agent.get(&url);
    if let Some(token) = p.token_env.as_ref().and_then(|v| std::env::var(v).ok()) {
        request = request.header("authorization", &format!("Bearer {token}"));
    }
    let body = request
        .call()
        .and_then(|mut r| r.body_mut().read_to_string())
        .map_err(|e| anyhow::anyhow!("no server at {url}: {e}"))?;
    let json: serde_json::Value = serde_json::from_str(&body)?;
    let models: Vec<String> = json["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["id"].as_str().map(String::from))
        .collect();
    if models.is_empty() {
        bail!("{url} lists no models");
    }
    Ok(models)
}

/// The models a connection can offer right now, or why it cannot be used.
pub fn check(p: &Provider) -> std::result::Result<Vec<String>, String> {
    if which(p.binary()).is_none() {
        return Err(format!("{} not installed", p.binary()));
    }
    if let Some(var) = p.token_env.as_ref().filter(|v| std::env::var_os(v).is_none()) {
        return Err(format!("${var} not set"));
    }
    if p.local {
        return discover(p).map_err(|_| "no server answering".to_string());
    }
    if p.models.is_empty() && p.base_url.is_some() {
        return Ok(discover(p).unwrap_or_default());
    }
    Ok(p.models.clone())
}

pub fn status(p: &Provider) -> String {
    match check(p) {
        Err(why) => why,
        Ok(models) if p.local => format!("ready: {}", models.join(", ")),
        Ok(_) if p.base_url.is_some() => "key set (not tested)".to_string(),
        Ok(_) => format!("{} found (login not checked)", p.binary()),
    }
}

pub fn report(room: &Room) -> String {
    let lines: Vec<String> = room.providers.iter().map(|(name, p)| format!("{name:<12} {}", status(p))).collect();
    lines.join("\n")
}
