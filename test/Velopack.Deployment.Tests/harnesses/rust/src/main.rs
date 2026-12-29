//! Rust source-test harness for Velopack.Deployment.Tests.
//!
//! Invocation contract (shared by every language harness):
//!   deployment-test-harness <config.json>
//! The result JSON is written to stdout as the LAST line; all log noise goes to stderr.
//! Exit 0 on success, exit 1 on failure (still emitting {"ok":false,"error":...} as the last stdout line).
//!
//! Config schema:
//!   { "source":  { "kind": "file|http|gitea|gitlab|github", "url": "...", "token": null, "prerelease": false },
//!     "locator": { PascalCase VelopackLocatorConfig fields },
//!     "channel": "stable",
//!     "action":  "check" | "download" }
//! After a download the result has the version of the update that waits to be applied.

use serde::{Deserialize, Serialize};
use velopack::locator::VelopackLocatorConfig;
use velopack::sources::{FileSource, GiteaSource, GithubSource, GitlabSource, HttpSource, UpdateSource};
use velopack::{UpdateCheck, UpdateManager, UpdateOptions};

#[derive(Deserialize)]
struct SourceConfig {
    kind: String,
    url: String,
    #[serde(default)]
    token: Option<String>,
    #[serde(default)]
    prerelease: bool,
}

#[derive(Deserialize)]
struct Config {
    source: SourceConfig,
    // VelopackLocatorConfig fields are already PascalCase, so the PascalCase JSON produced by
    // LocatorSpec.ToJson deserializes directly with no rename.
    locator: VelopackLocatorConfig,
    channel: String,
    action: String,
}

#[allow(non_snake_case)]
#[derive(Serialize, Default)]
struct HarnessResult {
    ok: bool,
    updateAvailable: bool,
    targetVersion: Option<String>,
    pendingVersion: Option<String>,
    error: Option<String>,
}

fn build_source(cfg: &SourceConfig) -> Result<Box<dyn UpdateSource>, String> {
    let token = cfg.token.clone();
    match cfg.kind.as_str() {
        "file" => Ok(Box::new(FileSource::new(&cfg.url))),
        "http" => Ok(Box::new(HttpSource::new(&cfg.url))),
        "gitea" => Ok(Box::new(GiteaSource::new(&cfg.url, token, cfg.prerelease))),
        "gitlab" => Ok(Box::new(GitlabSource::new(&cfg.url, token, cfg.prerelease))),
        "github" => Ok(Box::new(GithubSource::new(&cfg.url, token, cfg.prerelease))),
        other => Err(format!("unknown source kind: {}", other)),
    }
}

fn run() -> Result<HarnessResult, String> {
    let config_path = std::env::args()
        .nth(1)
        .ok_or_else(|| "usage: deployment-test-harness <config.json>".to_string())?;

    let json = std::fs::read_to_string(&config_path).map_err(|e| format!("failed to read config '{}': {}", config_path, e))?;
    let config: Config = serde_json::from_str(&json).map_err(|e| format!("failed to parse config: {}", e))?;

    let source = build_source(&config.source)?;
    let options = UpdateOptions {
        AllowVersionDowngrade: false,
        ExplicitChannel: Some(config.channel.clone()),
        MaximumDeltasBeforeFallback: 10,
    };

    let um = UpdateManager::new_boxed(source, Some(options), Some(config.locator)).map_err(|e| format!("failed to create UpdateManager: {}", e))?;

    let mut result = HarnessResult::default();
    result.ok = true;

    let update = match um.check_for_updates().map_err(|e| format!("check_for_updates failed: {}", e))? {
        UpdateCheck::UpdateAvailable(info) => Some(*info),
        UpdateCheck::NoUpdateAvailable | UpdateCheck::RemoteIsEmpty => None,
    };

    result.updateAvailable = update.is_some();
    result.targetVersion = update.as_ref().map(|u| u.TargetFullRelease.Version.clone());

    if config.action == "download" {
        let update = update.ok_or_else(|| "no update available to download".to_string())?;
        um.download_updates(&update, None)
            .map_err(|e| format!("download_updates failed: {}", e))?;
        result.pendingVersion = um.get_update_pending_restart().map(|asset| asset.Version);
    }

    Ok(result)
}

fn main() {
    match run() {
        Ok(result) => {
            println!("{}", serde_json::to_string(&result).expect("serialize result"));
        }
        Err(err) => {
            eprintln!("{}", err);
            let result = HarnessResult {
                ok: false,
                error: Some(err),
                ..Default::default()
            };
            println!("{}", serde_json::to_string(&result).expect("serialize result"));
            std::process::exit(1);
        }
    }
}
