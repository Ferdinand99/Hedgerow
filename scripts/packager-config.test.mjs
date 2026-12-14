import assert from "node:assert/strict";
import { resolve } from "node:path";
import { describe, it } from "node:test";
import { buildConfig } from "./packager-config.mjs";

const pkg = {
  name: "hedgerow",
  version: "0.1.0",
  manifest_path: resolve("/repo/crates/launcher/Cargo.toml"),
  targets: [{ name: "hedgerow", kind: ["bin"] }],
  metadata: {
    packager: {
      productName: "Hedgerow",
      identifier: "net.opland.hedgerow.desktop",
      licenseFile: "../../LICENSE",
      outDir: "../../out",
      formats: ["nsis", "app", "dmg"],
      icons: ["../../assets/icons/app/icon.icns"],
      resources: [{ src: "../../LICENSE", target: "LICENSE" }],
      macos: { minimumSystemVersion: "11.0" },
      nsis: { installMode: "currentUser" },
    },
  },
};
const target = resolve("/repo/target");

describe("buildConfig", () => {
  it("adds the signing identity and keeps the rest of the macOS settings", () => {
    const config = buildConfig({ pkg, targetDirectory: target, identity: "Developer ID Application: Test (ABC123)" });
    assert.equal(config.macos.signingIdentity, "Developer ID Application: Test (ABC123)");
    assert.equal(config.macos.minimumSystemVersion, "11.0");
    assert.equal(config.productName, "Hedgerow");
    assert.equal(config.identifier, "net.opland.hedgerow.desktop");
    assert.deepEqual(config.nsis, { installMode: "currentUser" });
  });

  it("has no identity when none is given", () => {
    assert.equal(buildConfig({ pkg, targetDirectory: target }).macos.signingIdentity, undefined);
  });

  it("makes every path absolute, so the file can be anywhere", () => {
    const config = buildConfig({ pkg, targetDirectory: target });
    assert.equal(config.licenseFile, resolve("/repo/LICENSE"));
    assert.equal(config.outDir, resolve("/repo/out"));
    assert.deepEqual(config.icons, [resolve("/repo/assets/icons/app/icon.icns")]);
    assert.deepEqual(config.resources, [{ src: resolve("/repo/LICENSE"), target: "LICENSE" }]);
    assert.equal(config.binariesDir, resolve("/repo/target/release"));
  });

  it("names the binary, the version and the package", () => {
    const config = buildConfig({ pkg, targetDirectory: target });
    assert.deepEqual(config.binaries, [{ path: "hedgerow", main: true }]);
    assert.equal(config.version, "0.1.0");
    assert.equal(config.name, "hedgerow");
  });

  it("does not change the metadata it was given", () => {
    const before = JSON.stringify(pkg);
    buildConfig({ pkg, targetDirectory: target, identity: "x" });
    assert.equal(JSON.stringify(pkg), before);
  });

  it("refuses a package without packager metadata", () => {
    assert.throws(() => buildConfig({ pkg: { ...pkg, metadata: null }, targetDirectory: target }), /no \[package.metadata.packager\]/);
  });
});
