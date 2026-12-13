//! Licences, as far as version 1 of the launcher goes: none.
//!
//! The catalog has the fields (`license: free | required`, `features`), so that the format does
//! not have to change when paid apps come. This module is the place where licences will be read
//! and checked; for now the store is always empty and nothing can be verified, so an app that
//! requires a licence is shown as not available yet.

use std::fmt;
use std::path::Path;

/// A licence that has been checked. It can not be made in version 1 (there is no way to verify
/// one), so none exists.
#[derive(Debug)]
pub struct VerifiedLicense {
    _private: (),
}

/// Why a licence was not accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LicenseError {
    /// This version of the launcher does not support licences.
    NotSupported,
}

impl fmt::Display for LicenseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LicenseError::NotSupported => write!(f, "this version does not support licences"),
        }
    }
}

impl std::error::Error for LicenseError {}

/// The licences of the user. Always empty in version 1.
#[derive(Debug, Default)]
pub struct LicenseStore {
    licenses: Vec<VerifiedLicense>,
}

impl LicenseStore {
    /// Reads the licences kept in `dir`. Nothing is read in version 1.
    pub fn load(_dir: &Path) -> LicenseStore {
        LicenseStore::default()
    }

    pub fn licenses(&self) -> &[VerifiedLicense] {
        &self.licenses
    }
}

/// Checks a licence file against its signature. Always [`LicenseError::NotSupported`] in version
/// 1.
pub fn verify_license(_bytes: &[u8], _sig_b64: &str) -> Result<VerifiedLicense, LicenseError> {
    Err(LicenseError::NotSupported)
}
