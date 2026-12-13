//! The network of the tool: the same [`Net`] as the launcher, with the same host lists.
//!
//! The tool fetches `latest.json` and the installers of the apps (from GitHub) and, for
//! `--previous`, the published catalog (from `hedgerow.tools`). It uses the policies of the
//! launcher unchanged, so a host that the launcher would refuse is refused here too.
//!
//! Tests run the tool against a local server. That is only possible in a build with the feature
//! `test-support`, and then only when `HEDGEROW_TOOL_TEST_ROOT` (a DER file with the root
//! certificate of the test server) and `HEDGEROW_TOOL_TEST_PORT` are set. The tool then sends
//! every request to `https://localhost:<port>/<original host>/<original path>`; the addresses
//! are still checked against the real host lists first. A tool built for use has none of this.

use std::path::Path;

use hedgerow_core::{Net, NetError, NetPolicy, MAX_ARTIFACT_BYTES, MAX_LATEST_BYTES};
use url::Url;

pub struct Fetcher {
    releases: Net,
    catalog: Net,
    /// The port of the test server; `None` outside the tests.
    map_port: Option<u16>,
}

impl Fetcher {
    pub fn new() -> Result<Fetcher, String> {
        #[cfg(feature = "test-support")]
        if let Some(fetcher) = Fetcher::from_test_env()? {
            return Ok(fetcher);
        }
        let build = |policy| Net::new(policy).map_err(|e| e.to_string());
        Ok(Fetcher {
            releases: build(NetPolicy::releases())?,
            catalog: build(NetPolicy::catalog())?,
            map_port: None,
        })
    }

    #[cfg(feature = "test-support")]
    fn from_test_env() -> Result<Option<Fetcher>, String> {
        let Some(root) = std::env::var_os("HEDGEROW_TOOL_TEST_ROOT") else {
            return Ok(None);
        };
        let port: u16 = std::env::var("HEDGEROW_TOOL_TEST_PORT")
            .map_err(|_| "HEDGEROW_TOOL_TEST_PORT is not set".to_string())?
            .parse()
            .map_err(|_| "HEDGEROW_TOOL_TEST_PORT is not a port".to_string())?;
        let root = std::fs::read(&root).map_err(|e| format!("the test root: {e}"))?;
        let net = Net::with_test_root(NetPolicy::for_test_server(&["localhost"], 5), &root)
            .map_err(|e| e.to_string())?;
        Ok(Some(Fetcher {
            releases: net.clone(),
            catalog: net,
            map_port: Some(port),
        }))
    }

    /// The address to ask. The address as the catalog or `latest.json` gives it is checked
    /// against the real host list; only then is it sent to the test server, if there is one.
    fn target(&self, url: &Url, policy: &NetPolicy) -> Result<Url, NetError> {
        policy.check_url(url)?;
        let Some(port) = self.map_port else {
            return Ok(url.clone());
        };
        let mut mapped = format!(
            "https://localhost:{port}/{}{}",
            url.host_str().unwrap_or_default(),
            url.path()
        );
        if let Some(query) = url.query() {
            mapped.push('?');
            mapped.push_str(query);
        }
        Url::parse(&mapped).map_err(|e| NetError::BadUrl(e.to_string()))
    }

    /// A `latest.json`.
    pub async fn latest_json(&self, url: &Url) -> Result<Vec<u8>, NetError> {
        let target = self.target(url, &NetPolicy::releases())?;
        self.releases.get_small(&target, MAX_LATEST_BYTES).await
    }

    /// The published catalog (`--previous`).
    pub async fn published_catalog(&self, url: &Url) -> Result<Vec<u8>, NetError> {
        let target = self.target(url, &NetPolicy::catalog())?;
        self.catalog
            .get_small(&target, hedgerow_catalog::MAX_CATALOG_BYTES)
            .await
    }

    /// An installer, into `dest`.
    pub async fn download(&self, url: &Url, dest: &Path) -> Result<(), NetError> {
        let target = self.target(url, &NetPolicy::releases())?;
        self.releases
            .download_to(&target, dest, MAX_ARTIFACT_BYTES, &mut |_, _| {})
            .await
            .map(|_| ())
    }
}
