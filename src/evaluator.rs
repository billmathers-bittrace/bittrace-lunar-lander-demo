//! Loader for a verified, locally compiled public Forge graph export.
mod pins;
pub use pins::{VerifiedBundle, verified_bundle, verify_policy_bundle};
#[cfg(not(all(windows, target_arch = "x86_64")))]
use std::path::Path;

#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;
#[cfg(all(windows, target_arch = "x86_64"))]
pub use windows::{Evaluator, build_package, freeze_policy};

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub struct Evaluator(std::convert::Infallible);

#[cfg(not(all(windows, target_arch = "x86_64")))]
impl Evaluator {
    pub fn load(_: &Path) -> Result<Self, String> {
        Err("This frozen evaluator requires Windows x64. Use the Human or Rule player on this platform.".into())
    }
    pub fn load_pinned(descriptor: &Path, _: Option<&str>) -> Result<Self, String> {
        Self::load(descriptor)
    }
    pub fn decide(&self, _: &[u8]) -> Result<bool, String> {
        match self.0 {}
    }
    pub fn request_sha256(&self) -> &str {
        match self.0 {}
    }
    pub fn input_bytes(&self) -> usize {
        match self.0 {}
    }
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn build_package(_: &Path) -> Result<std::path::PathBuf, String> {
    Err("Build the local evaluator from a Windows x64 MSVC Developer PowerShell.".into())
}

#[cfg(not(all(windows, target_arch = "x86_64")))]
pub fn freeze_policy(_: &Path, _: &Path) -> Result<std::path::PathBuf, String> {
    Err("Freeze this verified executable policy on Windows x64.".into())
}
