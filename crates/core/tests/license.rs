//! Licences are not supported in version 1: the store is empty and nothing verifies.

use hedgerow_core::{verify_license, LicenseError, LicenseStore};

#[test]
fn the_store_is_always_empty() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("license.json"), b"{}").unwrap();
    assert!(LicenseStore::load(dir.path()).licenses().is_empty());
    assert!(LicenseStore::load(&dir.path().join("missing"))
        .licenses()
        .is_empty());
}

#[test]
fn no_licence_verifies() {
    assert_eq!(
        verify_license(b"anything", "c2ln").unwrap_err(),
        LicenseError::NotSupported
    );
}
