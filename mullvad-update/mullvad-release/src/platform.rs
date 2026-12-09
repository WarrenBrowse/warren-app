//! Types for handling per-platform metadata

use anyhow::{Context, anyhow, bail};
use mullvad_update::api::{HttpVersionInfoProvider, MetaRepositoryPlatform};
use mullvad_update::format::Architecture;
use mullvad_update::format::installer::Installer;
use mullvad_update::format::key;
use mullvad_update::format::release::Release;
use mullvad_update::format::response::{Response, SignedResponse};
use mullvad_update::format::serializer::SigningKey;
use mullvad_update::version::rollout::Rollout;
use mullvad_update::version::{MIN_VERIFY_METADATA_VERSION, VersionInfo, VersionParameters};
use std::{cmp::Ordering, collections::BTreeMap, fmt, path::PathBuf, str::FromStr};
use strum::IntoEnumIterator;
use tokio::{fs, io};

use crate::{
    artifacts, get_data_dir,
    io_util::{create_dir_and_write, wait_for_confirm},
};

#[derive(Clone, Copy, PartialEq)]
pub enum Platform {
    Windows,
    Linux,
    Macos,
}

/// Output used by `Platform::query_latest`
#[derive(serde::Serialize)]
pub struct VersionQueryOutput {
    /// Stable version info
    pub stable: mullvad_version::Version,
    /// Beta version info (if available and newer than `stable`).
    /// If latest stable version is newer, this will be `None`.
    pub beta: Option<mullvad_version::Version>,
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Platform::Windows => f.write_str("Windows"),
            Platform::Linux => f.write_str("Linux"),
            Platform::Macos => f.write_str("macOS"),
        }
    }
}

impl FromStr for Platform {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "windows" => Ok(Platform::Windows),
            "linux" => Ok(Platform::Linux),
            "macos" => Ok(Platform::Macos),
            other => Err(anyhow!("Invalid platform: {other}")),
        }
    }
}

/// Artifacts paths
pub struct Artifacts {
    pub x86_artifacts: Vec<PathBuf>,
    pub arm64_artifacts: Vec<PathBuf>,
}

impl Platform {
    /// Return array of all platforms
    pub fn all() -> [Self; 3] {
        [Platform::Windows, Platform::Linux, Platform::Macos]
    }

    /// Path to WIP file in `work/` for this platform
    pub fn work_path(&self) -> PathBuf {
        get_data_dir().join("work").join(self.local_filename())
    }

    /// Path to signed file in `signed/` for this platform
    pub fn signed_path(&self) -> PathBuf {
        get_data_dir().join("signed").join(self.local_filename())
    }

    /// Expected artifacts in `artifacts/` directory
    pub fn artifact_filenames(&self, version: &mullvad_version::Version) -> Artifacts {
        let artifacts_dir = get_data_dir().join("artifacts");
        match self {
            Platform::Windows => Artifacts {
                x86_artifacts: vec![artifacts_dir.join(format!("WarrenVPN-{version}_x64.exe"))],
                arm64_artifacts: vec![artifacts_dir.join(format!("WarrenVPN-{version}_arm64.exe"))],
            },
            Platform::Linux => Artifacts {
                x86_artifacts: vec![],
                arm64_artifacts: vec![],
            },
            Platform::Macos => Artifacts {
                x86_artifacts: vec![artifacts_dir.join(format!("WarrenVPN-{version}.pkg"))],
                arm64_artifacts: vec![artifacts_dir.join(format!("WarrenVPN-{version}.pkg"))],
            },
        }
    }

    fn local_filename(&self) -> &str {
        match self {
            Platform::Windows => "windows.json",
            Platform::Linux => "linux.json",
            Platform::Macos => "macos.json",
        }
    }

    /// Pull latest metadata from repository and store it in `signed/`
    pub async fn pull(&self, assume_yes: bool) -> anyhow::Result<()> {
        let platform = MetaRepositoryPlatform::from(*self);

        println!("Pulling {self} metadata from {}...", platform.url());

        let response = HttpVersionInfoProvider::get_versions_for_platform(
            platform,
            mullvad_update::version::MIN_VERIFY_METADATA_VERSION,
        )
        .await
        .context("Failed to retrieve versions")?;

        let json = serde_json::to_string_pretty(&response)
            .context("Failed to serialize updated metadata")?;

        let signed_path = self.signed_path();

        // Require confirmation if a signed file exists
        if !assume_yes && signed_path.exists() {
            let msg = format!(
                "This will replace the existing file at {}. Continue?",
                signed_path.display()
            );
            if !wait_for_confirm(&msg).await {
                bail!("Aborted signing");
            }
        }

        println!("Writing metadata to {}", signed_path.display());

        create_dir_and_write(&signed_path, &json).await?;

        println!("Updated {}", signed_path.display());
        Ok(())
    }

    /// Sign version metadata for `platform`.
    /// This will replace the file at `self.signed_path()` with a signed version of
    /// `self.work_path()`.
    pub async fn sign(
        &self,
        secret: key::SecretKey,
        composite: Option<&SigningKey>,
        expires_months: usize,
        assume_yes: bool,
    ) -> anyhow::Result<()> {
        let work_path = self.work_path();
        let signed_path = self.signed_path();

        println!(
            "Signing {} and writing it to {}...",
            work_path.display(),
            signed_path.display()
        );

        // Confirm if file exists
        if !assume_yes && signed_path.exists() {
            let msg = format!(
                "This will replace the existing file at {}. Continue?",
                signed_path.display()
            );
            if !wait_for_confirm(&msg).await {
                bail!("Aborted signing");
            }
        }

        // Read unsigned JSON data
        let data = fs::read(work_path).await?;
        let mut response = SignedResponse::deserialize_insecure(&data)?;

        // Update the expiration date
        response.signed.metadata_expiry = chrono::Utc::now()
            .checked_add_months(chrono::Months::new(
                expires_months.try_into().context("Invalid months")?,
            ))
            .context("Invalid expiry")?;

        println!(
            "Setting metadata expiry to {}",
            response.signed.metadata_expiry
        );

        // Increment metadata version
        let new_version = response.signed.metadata_version + 1;
        println!("Incrementing metadata version to {new_version}");
        response.signed.metadata_version = new_version;

        // Sign it
        let signed_response = sign_response(secret, composite, response.signed)?;

        // Update signed data
        let signed_bytes = serde_json::to_string_pretty(&signed_response)
            .context("Failed to serialize signed version")?;
        create_dir_and_write(&signed_path, signed_bytes)
            .await
            .context("Failed to write signed data")?;
        println!("Wrote signed response to {}", signed_path.display());

        Ok(())
    }

    /// Verify the integrity of the platform in `signed/`
    pub async fn verify(&self) -> anyhow::Result<()> {
        let signed_path = self.signed_path();
        println!("Verifying signature of {}...", signed_path.display());
        self.read_signed().await?;
        Ok(())
    }

    /// Add release to platform in `work/`
    pub async fn add_release(
        &self,
        version: &mullvad_version::Version,
        changes: &str,
        base_urls: &[String],
        rollout: Rollout,
    ) -> anyhow::Result<()> {
        let installers = self.installers(version, base_urls).await?;

        // Fetch WIP versions and verify that release does not exist
        let work_path = self.work_path();
        println!("Adding {version} from {}", work_path.display());

        let mut work_response = self.read_work().await?;
        if work_response
            .signed
            .releases
            .iter()
            .any(|release| &release.version == version)
        {
            // If it doesn't exist, treat as success
            bail!("Version {version} already exists");
        }

        let new_release = new_release(version, changes, installers, rollout);

        print_release_info(&new_release);

        work_response.signed.releases.push(new_release);

        let json = serde_json::to_string_pretty(&work_response)
            .context("Failed to serialize updated metadata")?;
        create_dir_and_write(&work_path, &json).await?;

        println!("Added {version} to {}", work_path.display());

        Ok(())
    }

    /// Obtain artifacts checksums and lengths for a given version of this platform in `artifacts/`
    async fn installers(
        &self,
        version: &mullvad_version::Version,
        base_urls: &[String],
    ) -> anyhow::Result<Vec<Installer>> {
        let mut installers = vec![];
        let artifacts = self.artifact_filenames(version);
        for artifact in artifacts.arm64_artifacts {
            installers.push(
                artifacts::generate_installer_details(
                    Architecture::Arm64,
                    version,
                    base_urls,
                    &artifact,
                )
                .await?,
            );
        }
        for artifact in artifacts.x86_artifacts {
            installers.push(
                artifacts::generate_installer_details(
                    Architecture::X86,
                    version,
                    base_urls,
                    &artifact,
                )
                .await?,
            );
        }
        Ok(installers)
    }

    /// List releases for platforms in `work/`
    pub async fn list_releases(&self) -> anyhow::Result<()> {
        let work_path = self.work_path();
        println!("Releases for file {}", work_path.display());

        let mut response = self.read_work().await?;

        if response.signed.releases.is_empty() {
            println!("No releases");
            return Ok(());
        }

        response
            .signed
            .releases
            .sort_by(|a, b| b.version.partial_cmp(&a.version).unwrap_or(Ordering::Equal));

        for release in response.signed.releases {
            print_release_info(&release);
        }
        Ok(())
    }

    /// Remove version/release in `work/`
    pub async fn remove_release(&self, version: &mullvad_version::Version) -> anyhow::Result<()> {
        let work_path = self.work_path();
        println!("Removing {version} from {}", work_path.display());

        let mut work_response = self.read_work().await?;

        let Some(found_release_ind) = work_response
            .signed
            .releases
            .iter()
            .position(|release| &release.version == version)
        else {
            // If it doesn't exist, treat as success
            return Ok(());
        };

        let removed_release = work_response.signed.releases.swap_remove(found_release_ind);

        print_release_info(&removed_release);

        let json = serde_json::to_string_pretty(&work_response)
            .context("Failed to serialize updated metadata")?;
        create_dir_and_write(&work_path, &json).await?;

        println!("Removed {version} in {}", work_path.display());

        Ok(())
    }

    /// Modify version/release in `work/`
    pub async fn modify_release(
        &self,
        version: &mullvad_version::Version,
        rollout: Option<Rollout>,
    ) -> anyhow::Result<()> {
        let work_path = self.work_path();
        println!("Modifying {version} in {}", work_path.display());

        let mut work_response = self.read_work().await?;

        let Some(release) = work_response
            .signed
            .releases
            .iter_mut()
            .find(|release| &release.version == version)
        else {
            bail!("{version} not found in {}", work_path.display());
        };

        if let Some(new_rollout) = rollout {
            release.rollout = new_rollout;
        }

        print_release_info(release);

        let json = serde_json::to_string_pretty(&work_response)
            .context("Failed to serialize updated metadata")?;
        create_dir_and_write(&work_path, &json).await?;

        println!("Updated {version} in {}", work_path.display());

        Ok(())
    }

    /// Return the latest release for platforms in `signed/`
    pub async fn query_latest(&self, rollout: Rollout) -> anyhow::Result<VersionQueryOutput> {
        let response = self.read_signed().await?;

        // Grab version info for all architectures
        let mut version_info = vec![];

        for architecture in Architecture::iter() {
            let params = VersionParameters {
                architecture,
                rollout,
                // NOTE: Empty versions are allowed on Linux
                allow_empty: self == &Platform::Linux,
                lowest_metadata_version: MIN_VERIFY_METADATA_VERSION,
                package_format: None,
            };
            version_info.push(VersionInfo::try_from_response(
                &params,
                response.signed.clone(),
            )?);
        }

        // Verify that all architectures have the same version
        assert_same_architecture_versions(version_info.iter())?;

        let version_info = version_info
            .into_iter()
            .next()
            .expect("at least one version exists");

        Ok(VersionQueryOutput {
            stable: version_info.stable.version,
            beta: version_info.beta.map(|v| v.version),
        })
    }

    /// Reads the metadata for `platform` in the work directory.
    /// If the file doesn't exist, this returns a new, empty response.
    async fn read_work(&self) -> anyhow::Result<SignedResponse> {
        let work_path = self.work_path();
        let bytes = match fs::read(&work_path).await {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // Return empty response
                return Ok(SignedResponse {
                    signatures: vec![],
                    signed: Response::default(),
                });
            }
            Err(error) => bail!("Failed to read {}: {error}", work_path.display()),
        };
        // Note: We don't need to verify the signature here
        SignedResponse::deserialize_insecure(&bytes)
    }

    /// Read and verify the metadata for `platform` in the signed directory.
    async fn read_signed(&self) -> anyhow::Result<SignedResponse> {
        let signed_path = self.signed_path();
        let bytes = fs::read(signed_path).await.context("Failed to read file")?;

        SignedResponse::deserialize_and_verify(
            &bytes,
            mullvad_update::version::MIN_VERIFY_METADATA_VERSION,
        )
        .context(format!("Failed to verify metadata for {self}"))
    }
}

/// Signs `response` with the legacy key every installed client checks, and adds the composite
/// key's signature set entry where the channel pins one.
fn sign_response(
    secret: key::SecretKey,
    composite: Option<&SigningKey>,
    response: Response,
) -> anyhow::Result<SignedResponse> {
    match composite {
        Some(composite) => SignedResponse::sign_hybrid(secret, composite, response),
        None => SignedResponse::sign(secret, response),
    }
}

impl From<Platform> for MetaRepositoryPlatform {
    fn from(platform: Platform) -> Self {
        match platform {
            Platform::Windows => MetaRepositoryPlatform::Windows,
            Platform::Linux => MetaRepositoryPlatform::Linux,
            Platform::Macos => MetaRepositoryPlatform::Macos,
        }
    }
}

/// Build the release that `add_release` appends to a work manifest.
///
/// `changelog_translations` is empty because this tool has no translated notes
/// to attach: it takes the release notes from the `changes.txt` of the GitHub
/// tag, which is written in English only. An empty map is omitted on
/// serialization, so the manifest bytes stay what they were before the field
/// existed and a client reads `changelog`. Warren's localized notes come from
/// the `CHANGELOG.<lang>.md` files and enter the manifest through
/// `ci/build-version-metadata.py` instead.
fn new_release(
    version: &mullvad_version::Version,
    changes: &str,
    installers: Vec<Installer>,
    rollout: Rollout,
) -> Release {
    Release {
        changelog: changes.to_owned(),
        version: version.clone(),
        changelog_translations: BTreeMap::new(),
        installers,
        rollout,
    }
}

/// Print release info:
/// ```text
/// Version: 2025.3 (arm, x86) (50%)
/// <Changelog>
/// ```
fn print_release_info(release: &Release) {
    let mut architectures: Vec<_> = release
        .installers
        .iter()
        .map(|installer| installer.architecture.to_string())
        .collect();
    architectures.dedup();
    let architectures = architectures.join(", ");

    println!(
        "- {} ({}) ({})",
        release.version, architectures, release.rollout,
    );
}

fn assert_same_architecture_versions<'a>(
    mut version_infos: impl Iterator<Item = &'a VersionInfo> + 'a,
) -> anyhow::Result<()> {
    let Some(first_version_info) = version_infos.next() else {
        bail!("No version was found");
    };

    fn versions_are_equal(a: &VersionInfo, b: &VersionInfo) -> bool {
        a.stable.version == b.stable.version
            && a.beta.as_ref().map(|version| &version.version)
                == b.beta.as_ref().map(|version| &version.version)
    }

    let all_are_equal = version_infos.all(|info| versions_are_equal(first_version_info, info));
    if !all_are_equal {
        bail!("Versions differ for different architectures. This is currently unsupported");
    }

    Ok(())
}

#[cfg(test)]
mod test {
    use super::*;
    use clap::Parser;
    use mullvad_update::format::response::ResponseSignature;
    use mullvad_update::format::serializer::{HolderSeed, composite_signer};
    use mullvad_update::format::trust::{MetadataTrust, UpdatePolicy};

    fn translated_release() -> Release {
        serde_json::from_value(serde_json::json!({
            "version": "2025.1",
            "changelog": "english notes",
            "changelog_translations": { "fr": "notes en francais" },
            "installers": [],
        }))
        .expect("a manifest release carrying translations must parse")
    }

    #[test]
    fn added_release_omits_the_translations_field() {
        let release = new_release(
            &"2025.2".parse().unwrap(),
            "english notes",
            vec![],
            Rollout::complete(),
        );

        let serialized = serde_json::to_value(&release).unwrap();
        assert!(
            serialized.get("changelog_translations").is_none(),
            "the tool has only the English changes.txt, and an emitted empty map \
             would change the signed bytes of every untranslated manifest"
        );
    }

    #[test]
    fn rewriting_a_work_manifest_preserves_existing_translations() {
        // `add_release` reads the whole work manifest, appends to it and writes
        // it back, so every release already in it is re-serialized from the
        // parsed type. A release whose notes were translated by
        // `ci/build-version-metadata.py` must come out of that rewrite intact.
        let mut work = SignedResponse {
            signatures: vec![ResponseSignature::Other {
                keytype: None,
                keyid: "unsigned work file".to_owned(),
                sig: String::new(),
            }],
            signed: Response {
                metadata_version: 1,
                metadata_expiry: chrono::Utc::now(),
                minimum_supported_version: None,
                releases: vec![translated_release()],
            },
        };

        work.signed.releases.push(new_release(
            &"2025.2".parse().unwrap(),
            "english notes",
            vec![],
            Rollout::complete(),
        ));

        let rewritten = serde_json::to_value(&work).unwrap();
        let releases = rewritten["signed"]["releases"].as_array().unwrap();
        assert_eq!(
            releases[0]["changelog_translations"]["fr"], "notes en francais",
            "the rewrite dropped the translated notes of a release it did not touch"
        );
        assert_eq!(releases[1]["version"], "2025.2");
    }

    /// The published test key of update-testdata.sh, whose public half `test-trust` pins.
    const TEST_LEGACY_SECRET: &str =
        "a459c1ee4f128780592b61454786cb289b38034a3ac1c7860e6e62187ac6e9a9";

    fn test_trust(policy: UpdatePolicy) -> MetadataTrust {
        MetadataTrust::parse(include_str!("../../test-trust"), policy).unwrap()
    }

    fn unsigned_response() -> Response {
        Response {
            metadata_version: 1,
            metadata_expiry: chrono::Utc::now() + chrono::Duration::days(30),
            minimum_supported_version: None,
            releases: vec![translated_release()],
        }
    }

    #[test]
    fn a_release_signed_with_the_seed_carries_the_composite_entry_its_channel_requires() {
        let required = test_trust(UpdatePolicy::CompositeRequired);
        let seed = HolderSeed::from_hex(include_str!("../../test-composite-seed")).unwrap();
        let composite = composite_signer(Some(&seed), &required, "--seed-file")
            .unwrap()
            .expect("the test trust pins the test seed's key");
        let secret = key::SecretKey::from_str(TEST_LEGACY_SECRET).unwrap();

        let hybrid = sign_response(secret.clone(), Some(&composite), unsigned_response()).unwrap();
        SignedResponse::verify_signature_with_trust(
            &required,
            &serde_json::to_vec(&hybrid).unwrap(),
        )
        .expect("a channel that requires the composite signature accepts the release");

        let legacy = sign_response(secret, None, unsigned_response()).unwrap();
        SignedResponse::verify_signature_with_trust(
            &required,
            &serde_json::to_vec(&legacy).unwrap(),
        )
        .expect_err("the legacy signature alone is what the composite requirement refuses");
    }

    #[test]
    fn sign_reads_the_seed_from_a_file_named_on_the_command_line() {
        let parsed = crate::Opt::try_parse_from([
            "mullvad-release",
            "sign",
            "--seed-file",
            "/keys/update-signer.seed",
            "linux",
        ]);

        assert!(matches!(
            parsed,
            Ok(crate::Opt::Sign { seed_file: Some(path), .. })
                if path == std::path::Path::new("/keys/update-signer.seed")
        ));
    }
}
