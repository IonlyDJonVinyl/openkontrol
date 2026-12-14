use std::{future::Future, time::Duration};

use semver::Version;
use serde::{Deserialize, Serialize};
use tokio::{runtime::Handle, sync::watch};

const REPOSITORY: &str = "IonlyDJonVinyl/openkontrol";
const WINDOWS: &[(&str, &str)] = &[
    ("OpenKontrol-Windows-x64.msi", "Windows MSI"),
    ("OpenKontrol-Windows-x64-Setup.exe", "Windows Setup EXE"),
];
const MACOS: &[(&str, &str)] = &[("OpenKontrol-macOS-Universal.dmg", "macOS Universal DMG")];

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    state: String,
    size: u64,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Download {
    pub(crate) name: &'static str,
    label: &'static str,
    #[serde(skip)]
    pub(crate) url: String,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct AvailableUpdate {
    version: String,
    pub(crate) downloads: Vec<Download>,
}

#[derive(Clone)]
enum Check {
    Pending,
    Complete(Option<AvailableUpdate>),
}

#[derive(Clone)]
pub(crate) struct StartupUpdate(watch::Receiver<Check>);

impl StartupUpdate {
    pub(crate) fn start(runtime: &Handle) -> Self {
        Self::spawn(runtime, async {
            match check_github().await {
                Ok(update) => update,
                Err(error) => {
                    tracing::debug!(%error, "Startup update check unavailable");
                    None
                }
            }
        })
    }

    fn spawn(
        runtime: &Handle,
        check: impl Future<Output = Option<AvailableUpdate>> + Send + 'static,
    ) -> Self {
        let (sender, receiver) = watch::channel(Check::Pending);
        runtime.spawn(async move {
            sender.send_replace(Check::Complete(check.await));
        });
        Self(receiver)
    }

    pub(crate) async fn available(mut self) -> Option<AvailableUpdate> {
        let result = self
            .0
            .wait_for(|state| matches!(state, Check::Complete(_)))
            .await
            .ok()?;
        match &*result {
            Check::Complete(update) => update.clone(),
            Check::Pending => None,
        }
    }
}

async fn check_github() -> anyhow::Result<Option<AvailableUpdate>> {
    let installers = match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => WINDOWS,
        ("macos", "aarch64" | "x86_64") => MACOS,
        _ => return Ok(None),
    };
    let installed = Version::parse(env!("CARGO_PKG_VERSION"))?;
    let client = reqwest::Client::builder()
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(5))
        .user_agent("OpenKontrol")
        .build()?;
    let releases = client
        .get(format!(
            "https://api.github.com/repos/{REPOSITORY}/releases?per_page=30"
        ))
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?
        .json::<Vec<Release>>()
        .await?;
    Ok(select_release(releases, &installed, installers))
}

fn select_release(
    releases: Vec<Release>,
    installed: &Version,
    installers: &[(&'static str, &'static str)],
) -> Option<AvailableUpdate> {
    releases
        .into_iter()
        .filter_map(|release| {
            let tag = release
                .tag_name
                .strip_prefix('v')
                .unwrap_or(&release.tag_name);
            let version = Version::parse(tag).ok()?;
            if release.draft
                || !version.cmp_precedence(installed).is_gt()
                || (installed.pre.is_empty() && (release.prerelease || !version.pre.is_empty()))
            {
                return None;
            }
            let downloads: Vec<_> = installers
                .iter()
                .filter(|(name, _)| {
                    release.assets.iter().any(|asset| {
                        asset.name == *name && asset.size > 0 && asset.state == "uploaded"
                    })
                })
                .map(|&(name, label)| Download {
                    name,
                    label,
                    url: format!(
                        "https://github.com/{REPOSITORY}/releases/download/{}/{name}",
                        release.tag_name
                    ),
                })
                .collect();
            if downloads.is_empty() {
                return None;
            }
            Some((version, downloads))
        })
        .max_by(|(left, _), (right, _)| left.cmp_precedence(right))
        .map(|(version, downloads)| AvailableUpdate {
            version: version.to_string(),
            downloads,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    fn release(tag: &str, prerelease: bool, assets: &[&str]) -> Release {
        Release {
            tag_name: tag.into(),
            draft: false,
            prerelease,
            assets: assets
                .iter()
                .map(|name| Asset {
                    name: (*name).into(),
                    state: "uploaded".into(),
                    size: 100,
                })
                .collect(),
        }
    }

    #[test]
    fn preview_selects_highest_compatible_version_and_offers_both_windows_installers() {
        let releases = vec![
            release("v0.1.10-preview.2", true, &[WINDOWS[0].0, WINDOWS[1].0]),
            release("v0.1.9", false, &[WINDOWS[0].0]),
            release("v0.2.0", false, &[MACOS[0].0]),
            release("nightly", true, &[WINDOWS[0].0]),
        ];
        let update = select_release(
            releases,
            &Version::parse("0.1.1-preview.1").unwrap(),
            WINDOWS,
        )
        .unwrap();
        assert_eq!(update.version, "0.1.10-preview.2");
        assert_eq!(update.downloads.len(), 2);
        assert_eq!(
            update.downloads[0].url,
            "https://github.com/IonlyDJonVinyl/openkontrol/releases/download/v0.1.10-preview.2/OpenKontrol-Windows-x64.msi"
        );
    }

    #[test]
    fn stable_skips_previews_drafts_incomplete_assets_and_the_same_version() {
        let mut draft = release("v0.3.0", false, &[MACOS[0].0]);
        draft.draft = true;
        let mut partial = release("v0.2.0", false, &[MACOS[0].0]);
        partial.assets[0].size = 0;
        let releases = vec![
            draft,
            partial,
            release("v0.2.0-preview.1", true, &[MACOS[0].0]),
            release("v0.1.1+rebuild", false, &[MACOS[0].0]),
            release("v0.1.0", false, &[MACOS[0].0]),
        ];
        assert!(select_release(releases, &Version::parse("0.1.1").unwrap(), MACOS).is_none());
    }

    #[test]
    fn installed_preview_accepts_later_preview_and_the_stable_release() {
        let installed = Version::parse("0.1.1-preview.1").unwrap();
        let own_release = release("v0.1.1-preview.1", true, &[MACOS[0].0]);
        assert!(select_release(vec![own_release], &installed, MACOS).is_none());
        let next = release("v0.1.1-preview.2", true, &[MACOS[0].0]);
        let stable = release("v0.1.1", false, &[MACOS[0].0]);
        let update = select_release(vec![stable, next], &installed, MACOS).unwrap();
        assert_eq!(update.version, "0.1.1");
    }

    #[tokio::test]
    async fn concurrent_and_later_ui_reads_share_the_single_startup_check() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_in_check = calls.clone();
        let startup = StartupUpdate::spawn(&Handle::current(), async move {
            calls_in_check.fetch_add(1, Ordering::SeqCst);
            tokio::task::yield_now().await;
            None
        });
        let (first, second) =
            tokio::join!(startup.clone().available(), startup.clone().available());
        assert!(first.is_none() && second.is_none());
        assert!(startup.available().await.is_none());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
    }
}
