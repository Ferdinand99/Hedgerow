//! `hedgerow-tool`: one definition of the catalog format and of the signatures, used by the
//! pipelines that publish the catalog and the releases of the launcher.
//!
//! - `keygen` makes a key pair.
//! - `catalog build` makes the catalog from the source file and the releases of the apps,
//!   `catalog sign` signs it, `catalog verify` checks signature and rules.
//! - `sign-file` and `verify-file` sign and check the release files of the launcher itself.
//!
//! The work is done by `hedgerow-catalog` (format, rules, signatures) and `hedgerow-core`
//! (network with the host lists, check of downloaded files): what this tool accepts is exactly
//! what the launcher accepts. See docs/catalog.md.

mod catalog_build;
mod fetch;
mod files;
mod keygen;
mod news;
mod secrets;
mod source;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{ArgGroup, Parser, Subcommand, ValueEnum};
use hedgerow_core::ArtifactKind;

#[derive(Parser)]
#[command(name = "hedgerow-tool", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Makes a key pair: <PREFIX>.key (secret, password protected) and <PREFIX>.pub
    Keygen {
        /// Path prefix of the two files
        #[arg(long)]
        out: PathBuf,
        /// Read the password from this environment variable instead of asking for it
        #[arg(long)]
        password_env: Option<String>,
    },
    /// Builds, signs and verifies the catalog
    Catalog {
        #[command(subcommand)]
        command: CatalogCommand,
    },
    /// Signs a release file of the launcher; writes <FILE>.sig
    SignFile {
        #[arg(long = "in")]
        input: PathBuf,
        /// The version of the release; it is signed into the file's trusted comment
        #[arg(long)]
        version: String,
        /// The environment variable with the secret key; the password is in <VAR>_PASSWORD
        #[arg(long)]
        key_env: String,
    },
    /// Checks a release file against its signature, version and kind
    #[command(group(ArgGroup::new("key").required(true).args(["pubkey_file", "launcher_embedded"])))]
    VerifyFile {
        #[arg(long = "in")]
        input: PathBuf,
        #[arg(long)]
        sig: PathBuf,
        #[arg(long)]
        version: String,
        #[arg(long, value_enum)]
        kind: Kind,
        /// A public key file (the .pub file of keygen, or the key as in tauri.conf.json)
        #[arg(long)]
        pubkey_file: Option<PathBuf>,
        /// The update key that is built into the launcher
        #[arg(long)]
        launcher_embedded: bool,
    },
}

#[derive(Subcommand)]
enum CatalogCommand {
    /// Builds catalog.json from the source file and the releases of the apps
    Build {
        #[arg(long)]
        source: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// The time of the build (RFC 3339); the clock if left out
        #[arg(long)]
        now: Option<String>,
        /// The previous catalog (file or address), so that seq goes up
        #[arg(long)]
        previous: Option<String>,
        /// Do not download and check the installers (only latest.json is read)
        #[arg(long)]
        no_artifacts: bool,
    },
    /// Signs catalog.json with the key in CATALOG_SIGNING_KEY (password: CATALOG_SIGNING_KEY_PASSWORD),
    /// or with the secret key file given by --key-file
    Sign {
        #[arg(long = "in")]
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Read the secret key from this file (the .key of keygen) instead of the environment;
        /// the password is then read from --password-env, or asked for
        #[arg(long)]
        key_file: Option<PathBuf>,
        /// The environment variable with the password of the key
        #[arg(long)]
        password_env: Option<String>,
    },
    /// Checks the signature and the rules of a catalog
    #[command(group(ArgGroup::new("key").required(true).args(["embedded", "pubkey_file"])))]
    Verify {
        #[arg(long = "in")]
        input: PathBuf,
        #[arg(long)]
        sig: PathBuf,
        /// Verify against the catalog keys that are built into the launcher
        #[arg(long)]
        embedded: bool,
        /// Verify against this public key file
        #[arg(long)]
        pubkey_file: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Kind {
    /// The NSIS installer of an app (-setup.exe)
    Nsis,
    /// The packed macOS app (.app.tar.gz)
    App,
    /// The Windows zip of a launcher release
    LauncherZip,
}

impl From<Kind> for ArtifactKind {
    fn from(kind: Kind) -> ArtifactKind {
        match kind {
            Kind::Nsis => ArtifactKind::NsisSetup,
            Kind::App => ArtifactKind::AppTarGz,
            Kind::LauncherZip => ArtifactKind::LauncherZip,
        }
    }
}

async fn dispatch(command: Command) -> Result<(), String> {
    match command {
        Command::Keygen { out, password_env } => keygen::keygen(&out, password_env.as_deref()),
        Command::Catalog { command } => match command {
            CatalogCommand::Build {
                source,
                out,
                now,
                previous,
                no_artifacts,
            } => {
                catalog_build::build(catalog_build::BuildOptions {
                    source,
                    out,
                    now,
                    previous,
                    artifacts: !no_artifacts,
                })
                .await
            }
            CatalogCommand::Sign {
                input,
                out,
                key_file,
                password_env,
            } => files::catalog_sign(
                &input,
                &out,
                &files::SignKey {
                    key_file,
                    password_env,
                },
            ),
            CatalogCommand::Verify {
                input,
                sig,
                embedded,
                pubkey_file,
            } => {
                let keys = match (embedded, pubkey_file) {
                    (_, Some(path)) => files::KeySource::File(path),
                    _ => files::KeySource::Embedded,
                };
                files::catalog_verify(&input, &sig, keys)
            }
        },
        Command::SignFile {
            input,
            version,
            key_env,
        } => files::sign_file(&input, &version, &key_env),
        Command::VerifyFile {
            input,
            sig,
            version,
            kind,
            pubkey_file,
            launcher_embedded: _,
        } => {
            let key = match pubkey_file {
                Some(path) => files::FileKey::File(path),
                None => files::FileKey::LauncherEmbedded,
            };
            files::verify_file(&input, &sig, &version, kind.into(), key)
        }
    }
}

/// Runs the command line. Exit code 0 on success, 1 when the work failed, 2 for a command line
/// that is not understood.
pub fn run() -> ExitCode {
    let cli = Cli::parse();
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("hedgerow-tool: error: {e}");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(dispatch(cli.command)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("hedgerow-tool: error: {message}");
            ExitCode::from(1)
        }
    }
}
