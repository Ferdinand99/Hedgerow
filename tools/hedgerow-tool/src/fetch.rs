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
//!
//! `GITHUB_TOKEN`: GitHub answers requests without a token from a shared address (the runner of a
//! pipeline) with 403 or 429 once the common limit is used up. When the variable is set and not
//! empty, requests to `api.github.com` (the address of the installers) carry it as a bearer
//! token. No other host gets it, and a redirect to another host does not carry it along. The
//! launcher has no such thing. The token is never printed.

use std::path::Path;

use hedgerow_core::{Net, NetError, NetPolicy, MAX_ARTIFACT_BYTES, MAX_LATEST_BYTES};
use url::Url;

/// The most that the list of the releases of one repository may be.
const RELEASES_LIST_MAX_BYTES: usize = 4 << 20;

/// The only host that gets the token.
const TOKEN_HOST: &str = "api.github.com";

pub struct Fetcher {
    releases: Net,
    /// The same as `releases`, with the token for [`TOKEN_HOST`]; `None` without a token.
    releases_with_token: Option<Net>,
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
        let releases = build(NetPolicy::releases())?;
        let releases_with_token = with_token(&releases, TOKEN_HOST)?;
        Ok(Fetcher {
            releases,
            releases_with_token,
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
        // 127.0.0.1 is the other host of the server, for a redirect that leaves `localhost`.
        let net = Net::with_test_root(
            NetPolicy::for_test_server(&["localhost", "127.0.0.1"], 5),
            &root,
        )
        .map_err(|e| e.to_string())?;
        // Every request goes to `localhost`, so that is the host that gets the token here; which
        // requests may have it is still decided by the address as the tool was given it.
        let releases_with_token = with_token(&net, "localhost")?;
        Ok(Some(Fetcher {
            releases: net.clone(),
            releases_with_token,
            catalog: net,
            map_port: Some(port),
        }))
    }

    /// The client for this address: with the token for `api.github.com`, without it for
    /// everything else.
    fn releases_for(&self, url: &Url) -> &Net {
        let is_token_host = url.scheme() == "https" && url.host_str() == Some(TOKEN_HOST);
        match &self.releases_with_token {
            Some(net) if is_token_host => net,
            _ => &self.releases,
        }
    }

    /// What to tell the user about this failure. GitHub refusing a request (403, or 429 for too
    /// many) from a shared address is the rate limit. The way out is a token, but only for
    /// `api.github.com`, which is the only host that gets it.
    pub fn explain(&self, url: &Url, error: &NetError) -> String {
        let token_set = self.releases_with_token.is_some();
        match (url.host_str(), error) {
            (Some(TOKEN_HOST), NetError::Status(code @ (403 | 429))) => {
                if token_set {
                    format!(
                        "GitHub refused the request (status {code}). GITHUB_TOKEN is set, so \
                         check that the token is valid and that its own limit is not used up"
                    )
                } else {
                    format!(
                        "GitHub refused the request (status {code}), probably the limit for \
                         requests without a token, which is shared by all users of this address. \
                         Set GITHUB_TOKEN"
                    )
                }
            }
            (Some(TOKEN_HOST), NetError::Status(401)) if token_set => {
                "GitHub did not accept GITHUB_TOKEN (status 401): the token is wrong or has \
                 expired"
                    .to_string()
            }
            (Some("github.com"), NetError::Status(code @ (403 | 429))) => format!(
                "GitHub refused the request (status {code}), probably its rate limit. GITHUB_TOKEN \
                 is only sent to {TOKEN_HOST}, so it does not help for this address; try again \
                 later"
            ),
            _ => error.to_string(),
        }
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
        self.releases_for(url)
            .get_small(&target, MAX_LATEST_BYTES)
            .await
    }

    /// The newest releases of a repository, as the GitHub API lists them (for the news). `repo`
    /// must already be one of the account of the apps (see `source::is_news_source_repo`).
    pub async fn releases_list(&self, repo: &str) -> Result<Vec<u8>, String> {
        // The source file was checked when it was read; the address is never made from anything
        // else.
        if !crate::source::is_news_source_repo(repo) {
            return Err(format!(
                "{repo:?} is not a repository of the account of the apps"
            ));
        }
        let url = Url::parse(&format!(
            "https://{TOKEN_HOST}/repos/{repo}/releases?per_page=30"
        ))
        .map_err(|e| e.to_string())?;
        let result = async {
            let target = self.target(&url, &NetPolicy::releases())?;
            // Thirty releases with their file lists are well over 100 KB; the limit is far above
            // that and far below anything that could hurt.
            // A list of releases is a JSON document: the API refuses the media type that a file is
            // asked for with (status 415).
            self.releases_for(&url)
                .get_small_accepting(
                    &target,
                    RELEASES_LIST_MAX_BYTES,
                    "application/vnd.github+json",
                )
                .await
        }
        .await;
        result.map_err(|e| self.explain(&url, &e))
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
        self.releases_for(url)
            .download_to(&target, dest, MAX_ARTIFACT_BYTES, &mut |_, _| {})
            .await
            .map(|_| ())
    }
}

/// `net` with `GITHUB_TOKEN` for `host`, or `None` when the variable is not set or is empty.
fn with_token(net: &Net, host: &str) -> Result<Option<Net>, String> {
    let token = match std::env::var("GITHUB_TOKEN") {
        Ok(token) => token,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err("GITHUB_TOKEN is set but is not valid text".to_string());
        }
    };
    let token = token.trim();
    if token.is_empty() {
        return Ok(None);
    }
    net.clone()
        .with_bearer_for_host(host, token)
        .map(Some)
        .map_err(|_| "GITHUB_TOKEN is set but cannot be used as an HTTP header value".to_string())
}
