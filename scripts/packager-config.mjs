// The configuration with which the release signs and notarizes the macOS app.
//
// cargo-packager reads its settings from `[package.metadata.packager]` in crates/launcher/Cargo.toml.
// The identity to sign with (`macos.signingIdentity`) is not read from the environment, only from
// the configuration, and a configuration that is given with --config replaces the one in
// Cargo.toml instead of adding to it. So the release makes a full configuration out of the one
// in Cargo.toml, with the identity added, and gives that file to cargo-packager.
//
//   node scripts/packager-config.mjs --identity "Developer ID Application: ..." --out <file.json>
//   cargo packager --release --formats app,dmg --config <file.json>
//
// The certificate itself and the notarization credentials are not in the file: cargo-packager reads
// them from APPLE_CERTIFICATE, APPLE_CERTIFICATE_PASSWORD and APPLE_API_KEY, APPLE_API_ISSUER,
// APPLE_API_KEY_PATH (or APPLE_ID, APPLE_PASSWORD, APPLE_TEAM_ID) in the environment. The identity is
// written to the file, which the workflow keeps in the temporary folder of the job.
//
// Every path in the file is absolute, so the file can be anywhere.

import { execFileSync } from "node:child_process";
import { writeFileSync } from "node:fs";
import { dirname, isAbsolute, resolve } from "node:path";
import { parseArgs } from "node:util";
import { isMain } from "./is-main.mjs";

const PACKAGE = "hedgerow";

const absolute = (base, path) => (isAbsolute(path) ? path : resolve(base, path));

/**
 * The configuration for the package `pkg` (an entry of `cargo metadata`): its `metadata.packager`
 * with absolute paths, the binary to pack, and the signing identity when there is one.
 */
export function buildConfig({ pkg, targetDirectory, identity }) {
  const base = pkg.metadata?.packager;
  if (!base) throw new Error(`the package ${pkg.name} has no [package.metadata.packager]`);
  const crateDir = dirname(pkg.manifest_path);
  const config = structuredClone(base);
  config.version = pkg.version;
  config.name = pkg.name;
  if (config.licenseFile) config.licenseFile = absolute(crateDir, config.licenseFile);
  config.outDir = absolute(crateDir, config.outDir ?? "out");
  if (config.icons) config.icons = config.icons.map((icon) => absolute(crateDir, icon));
  if (config.resources) {
    config.resources = config.resources.map((r) => (typeof r === "string" ? absolute(crateDir, r) : { ...r, src: absolute(crateDir, r.src) }));
  }
  // The binary is where cargo (or scripts/universal-macos.sh) left it.
  config.binariesDir = resolve(targetDirectory, "release");
  config.binaries = [{ path: pkg.targets.find((t) => t.kind.includes("bin"))?.name ?? pkg.name, main: true }];
  if (identity) {
    config.macos = { ...(config.macos ?? {}), signingIdentity: identity };
  }
  return config;
}

if (isMain(import.meta.url)) {
  const { values } = parseArgs({
    options: { identity: { type: "string" }, out: { type: "string" } },
  });
  if (!values.out) {
    console.error('usage: packager-config.mjs --out FILE.json [--identity "Developer ID Application: ..."]');
    process.exit(2);
  }
  const metadata = JSON.parse(execFileSync("cargo", ["metadata", "--no-deps", "--format-version", "1", "--locked"], { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 }));
  const pkg = metadata.packages.find((p) => p.name === PACKAGE);
  if (!pkg) throw new Error(`no package called ${PACKAGE}`);
  const config = buildConfig({ pkg, targetDirectory: metadata.target_directory, identity: values.identity || undefined });
  writeFileSync(values.out, JSON.stringify(config, null, 2) + "\n", { mode: 0o600 });
  console.log(`wrote ${values.out}${values.identity ? " (with a signing identity)" : ""}`);
}
