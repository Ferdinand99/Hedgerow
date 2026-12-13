#!/usr/bin/env node
// Builds icon.ico and icon.icns from the icon-<size>.png files in a folder. Both container
// formats can hold PNG images as they are, so no image library is needed.
//
// Usage: node scripts/make-app-icons.mjs <folder>
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const folder = process.argv[2];
if (!folder) {
  console.error("Usage: node scripts/make-app-icons.mjs <folder with icon-<size>.png>");
  process.exit(2);
}
const png = (size) => readFileSync(join(folder, `icon-${size}.png`));

/** Windows icon: a directory of PNG images. 256 is written as 0, as the format wants. */
export function makeIco(sizes) {
  const images = sizes.map((size) => ({ size, data: png(size) }));
  const header = Buffer.alloc(6);
  header.writeUInt16LE(0, 0); // reserved
  header.writeUInt16LE(1, 2); // type: icon
  header.writeUInt16LE(images.length, 4);
  let offset = 6 + 16 * images.length;
  const entries = images.map(({ size, data }) => {
    const entry = Buffer.alloc(16);
    entry.writeUInt8(size === 256 ? 0 : size, 0);
    entry.writeUInt8(size === 256 ? 0 : size, 1);
    entry.writeUInt16LE(1, 4); // colour planes
    entry.writeUInt16LE(32, 6); // bits per pixel
    entry.writeUInt32LE(data.length, 8);
    entry.writeUInt32LE(offset, 12);
    offset += data.length;
    return entry;
  });
  return Buffer.concat([header, ...entries, ...images.map((i) => i.data)]);
}

/** macOS icon: 'icns' + length, then typed chunks with PNG data. */
export function makeIcns(chunks) {
  const parts = chunks.map(({ type, size }) => {
    const data = png(size);
    const head = Buffer.alloc(8);
    head.write(type, 0, "ascii");
    head.writeUInt32BE(8 + data.length, 4);
    return Buffer.concat([head, data]);
  });
  const total = 8 + parts.reduce((n, p) => n + p.length, 0);
  const head = Buffer.alloc(8);
  head.write("icns", 0, "ascii");
  head.writeUInt32BE(total, 4);
  return Buffer.concat([head, ...parts]);
}

writeFileSync(join(folder, "icon.ico"), makeIco([16, 32, 48, 64, 128, 256]));
writeFileSync(
  join(folder, "icon.icns"),
  makeIcns([
    { type: "icp4", size: 16 },
    { type: "icp5", size: 32 },
    { type: "icp6", size: 64 },
    { type: "ic07", size: 128 },
    { type: "ic08", size: 256 },
    { type: "ic09", size: 512 },
    { type: "ic10", size: 1024 },
  ]),
);
console.log("Wrote icon.ico and icon.icns");
