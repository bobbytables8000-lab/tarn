import { test } from "node:test";
import assert from "node:assert/strict";
import { aur, cask, loadApp, pickAsset, winget } from "../package-manifests.mjs";

const app = loadApp(new URL("../package-manifests.json", import.meta.url));
const names = [
  "x64-setup.exe",
  "x64-setup.exe.sig",
  "x64_en-US.msi",
  "arm64-setup.exe",
  "aarch64.dmg",
  "x86_64.dmg",
  "amd64.deb",
  "amd64.deb.sig",
  "arm64.deb",
];
const assets = names.map((name, i) => ({
  name: `${app.name}_1.2.3+4_${name}`,
  digest: `sha256:${String(i).repeat(64)}`,
  browser_download_url: `https://example.com/${name}`,
}));

test("every package file points at the right asset and its checksum", () => {
  const installer = winget(app, "1.2.3+4", "2026-01-02", assets)[`${app.wingetId}.installer.yaml`];
  assert.match(installer, /InstallerUrl: https:\/\/example\.com\/x64-setup\.exe\n/);
  assert.match(installer, /InstallerSha256: 0{64}\n/);
  assert.match(installer, /InstallerUrl: https:\/\/example\.com\/arm64-setup\.exe\n\s+InstallerSha256: 3{64}\n/);
  const brew = cask(app, "1.2.3+4", assets);
  assert.match(brew, /on_arm do\n\s+url "https:\/\/example\.com\/aarch64\.dmg"\n\s+sha256 "4{64}"/);
  assert.match(brew, /on_intel do\n\s+url "https:\/\/example\.com\/x86_64\.dmg"\n\s+sha256 "5{64}"/);
  const arch = aur(app, "1.2.3+4", assets);
  assert.match(arch.PKGBUILD, /sha256sums_x86_64=\('6{64}'\)/);
  assert.match(arch.PKGBUILD, /! -name tarn -delete/);
  assert.match(arch[".SRCINFO"], /sha256sums_aarch64 = 8{64}\n/);
});

test("a release without the ARM64 Windows installer still gets an x64 manifest", () => {
  const x64Only = assets.filter((asset) => !asset.name.includes("arm64-setup"));
  const installer = winget(app, "1.2.3+4", "2026-01-02", x64Only)[`${app.wingetId}.installer.yaml`];
  assert.match(installer, /Architecture: x64/);
  assert.doesNotMatch(installer, /Architecture: arm64/);
  assert.throws(() => winget(app, "1.2.3+4", "2026-01-02", []), /0 assets match/);
});

test("a missing asset stops the run", () => {
  assert.throws(() => pickAsset(assets, /\.AppImage$/), /0 assets match/);
});
